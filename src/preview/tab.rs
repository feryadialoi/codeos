//! The Markdown Preview tab: opened in a split beside its file, drawn again when the file
//! changes (typed, or on disk) or the split's width changes, and following the file's cursor.
//! An SVG is previewed the same way, and an image file opens as such a tab of its own.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use ropey::Rope;

use super::{Look, Shown};
use crate::app::App;
use crate::editor::Editor;
use crate::file::File;
use crate::pictures::{is_image, is_svg};

/// Whether a path is a Markdown or SVG file the preview can show.
fn previewable(path: &Path) -> bool {
    is_svg(path) || matches!(path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref(), Some("md" | "markdown" | "mdx" | "mmd" | "mermaid"))
}

/// A tab showing `source` drawn, its text still to come (`sync`).
fn preview_tab(title: String, source: PathBuf) -> Editor {
    let mut file = File::view(title, Rope::new(), None);
    file.preview = Some(Box::new(Shown { source, from: None, revision: 0, doc: Default::default(), followed: None }));
    Editor::new(file)
}

/// The image file a tab shows.
pub fn image_of(e: &Editor) -> Option<&Path> {
    e.file.preview.as_ref().map(|p| p.source.as_path()).filter(|p| is_image(p))
}

/// The files a preview is drawn from: its source and its images.
pub fn files_of(e: &Editor) -> impl Iterator<Item = &Path> {
    e.file.preview.iter().flat_map(|p| std::iter::once(p.source.as_path()).chain(p.doc.pictures.iter().filter_map(|p| p.file.as_deref())))
}

impl App {
    /// The tab of an image file: the open one, or a new one.
    pub fn image_tab(&mut self, path: &Path) -> usize {
        self.tabs.iter().position(|t| image_of(t) == Some(path)).unwrap_or_else(|| {
            let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            self.tabs.push(preview_tab(name, path.to_path_buf()));
            self.tabs.len() - 1
        })
    }

    /// Markdown: Open Preview to the Side. The preview goes in the split right of this one
    /// (a new split when there is room) and the focus stays in the text.
    pub fn open_preview(&mut self) {
        let Some(e) = self.current() else { return };
        if e.file.preview.is_some() {
            return;
        }
        let Some(path) = e.file.path.clone().filter(|p| previewable(p)) else {
            self.message = Some("Preview: open a Markdown or SVG file first".into());
            return;
        };
        if !self.markdown_viewer.is_empty() && !is_svg(&path) {
            let unsaved = e.file.is_dirty();
            let mut command = self.markdown_viewer.clone();
            command.push(path.display().to_string());
            self.run_outside = Some(command);
            if unsaved {
                self.message = Some(format!("{} shows the file as saved, not your unsaved changes", self.markdown_viewer[0]));
            }
            return;
        }
        self.sync_panes();
        let tab = match self.tabs.iter().position(|t| t.file.preview.as_ref().is_some_and(|p| p.source == path)) {
            Some(i) => i,
            None => {
                let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                self.tabs.push(preview_tab(format!("Preview {name}"), path));
                self.tabs.len() - 1
            }
        };
        if self.panes.contains(&tab) {
            return;
        }
        if self.panes.len() >= 4 {
            // No room for another split: the one to the right shows it.
            let k = (self.pane + 1).min(self.panes.len() - 1);
            if k == self.pane {
                self.active = tab;
                self.panes[k] = tab;
            } else {
                self.panes[k] = tab;
            }
            return;
        }
        self.panes.insert(self.pane + 1, tab);
    }
}

/// Before a preview tab is drawn `width` columns wide and `height` rows high: drawn again if
/// its file or the width changed, and scrolled to the file's cursor when that moved.
pub fn sync(app: &mut App, tab: usize, width: usize, height: usize) {
    let Some(shown) = app.tabs.get(tab).and_then(|e| e.file.preview.as_deref()) else { return };
    let source = shown.source.clone();
    let open = app.tabs.iter().position(|t| t.file.preview.is_none() && t.file.path.as_deref() == Some(source.as_path()));
    let (revision, disk) = match open {
        Some(i) => (Some(app.tabs[i].file.revision()), None),
        None => (None, crate::file::stamp(&source)),
    };
    // A picture alone in its tab fits the height too.
    let alone = is_image(&source) || is_svg(&source);
    let mut state = DefaultHasher::new();
    (app.pictures.revision(), crate::theme::light(), alone.then_some(height)).hash(&mut state);
    for file in shown.doc.pictures.iter().filter_map(|p| p.file.as_deref()) {
        crate::file::stamp(file).hash(&mut state);
    }
    let key = (revision, disk, width, state.finish());
    let own = app.tabs[tab].file.revision();
    if shown.from != Some(key) || own != shown.revision {
        let look = Look::new(&app.pictures, &source, shown.doc.pictures.clone());
        let doc = if alone {
            let svg = open.map(|i| app.tabs[i].file.text.to_string());
            super::picture(&source, svg, width, height, &look)
        } else {
            let text = match open {
                Some(i) => app.tabs[i].file.text.to_string(),
                None => std::fs::read_to_string(&source).unwrap_or_else(|e| format!("> [!CAUTION]\n> {}: {e}", source.display())),
            };
            let mermaid = source.extension().is_some_and(|e| e == "mmd" || e == "mermaid");
            let text = if mermaid { format!("```mermaid\n{text}\n```") } else { text };
            let doc = super::render_with(&text, width.max(20), &look);
            if doc.pictures.len() == shown.doc.pictures.len() {
                doc
            } else {
                // One came or went: the old pictures are not in the same places any more.
                super::render_with(&text, width.max(20), &Look::new(&app.pictures, &source, Vec::new()))
            }
        };
        let old = &app.tabs[tab];
        let (line, scroll, side, followed) = (old.line_of(old.cursor), old.scroll_line, old.scroll_col, shown.followed);
        let title = old.file.title.clone().unwrap_or_default();
        let mut file = File::view(title, Rope::from_str(&doc.text()), None);
        let revision = file.revision();
        file.preview = Some(Box::new(Shown { source, from: Some(key), revision, doc, followed }));
        let mut e = Editor::new(file);
        e.go_to_line(line.min(e.line_count().saturating_sub(1)), 0);
        e.scroll_line = scroll.min(e.line_count().saturating_sub(1));
        e.scroll_col = side;
        app.tabs[tab] = e;
    }
    // Follow the text's cursor while the text has the focus. A picture alone is in view whole.
    let Some(i) = open.filter(|_| !alone).filter(|&i| i == app.active) else { return };
    let line = app.tabs[i].line_of(app.tabs[i].cursor);
    let e = &mut app.tabs[tab];
    let Some(shown) = e.file.preview.as_deref_mut() else { return };
    if shown.followed == Some(line) {
        return;
    }
    shown.followed = Some(line);
    let at = shown.doc.line_of(line);
    // The line a third of the way down, unless it is already in view.
    if at < e.scroll_line || at >= e.scroll_line + height {
        e.scroll_line = at.saturating_sub(height / 3);
    }
    e.go_to_line(at, 0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphics::PLACEHOLDER;
    use crate::pictures::{Pictures, tests::{png, run}};

    const DIAGRAM: &str = "# Title\n\n```mermaid\nflowchart LR\n  A --> B\n```\n\n![Local](a.png)\n\n![Web](https://example.com/b.png)\n";

    /// An app on a new folder with an image and `text` as `name`, in a terminal with pictures.
    fn app(test: &str, name: &str, text: &str) -> (App, PathBuf) {
        let dir = std::env::temp_dir().join(format!("codeos-preview-{test}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        std::fs::write(dir.join("a.png"), png(40, 20)).unwrap();
        std::fs::write(dir.join(name), text).unwrap();
        let mut app = App::new(dir.clone(), Some(dir.join(name)), crate::keymap::Keymap::defaults(), Vec::new(), crate::config::Config::from_text("", ""));
        app.lsp.enabled = false;
        app.pictures = Pictures::new(Some((10, 20)));
        (app, dir)
    }

    fn shown(app: &App, tab: usize) -> &Shown {
        app.tabs[tab].file.preview.as_deref().unwrap()
    }

    fn cells(app: &App, tab: usize) -> usize {
        shown(app, tab).doc.lines.iter().filter(|l| l.spans.iter().any(crate::graphics::is_cell)).count()
    }

    fn set_text(app: &mut App, from: &str, to: &str) {
        let at = app.tabs[0].file.text.to_string().find(from).unwrap();
        app.tabs[0].replace_range(at, at + from.len(), to);
    }

    #[test]
    fn an_image_opens_once_and_says_what_it_is() {
        // spec: pictures.AC-001
        let (mut app, dir) = app("image", "x.md", "");
        app.open(&dir.join("a.png"));
        app.open(&dir.join("x.md"));
        app.open(&dir.join("a.png"));
        assert_eq!((app.tabs.len(), app.active), (2, 1));
        run(&mut app, |a| sync(a, 1, 60, 20));
        let e = &app.tabs[1];
        assert!(e.file.text.to_string().contains("40 x 20  PNG"), "{}", e.file.text);
        assert!(e.file.path.is_none() && image_of(e) == Some(&dir.join("a.png")));
        assert_eq!(cells(&app, 1), 1);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn an_svg_is_previewed_from_the_text_in_its_tab() {
        // spec: pictures.AC-003
        let (mut app, dir) = app("svg", "i.svg", "<svg xmlns='http://www.w3.org/2000/svg' width='20' height='20'/>");
        app.open_preview();
        run(&mut app, |a| sync(a, 1, 20, 12));
        assert_eq!((cells(&app, 1), shown(&app, 1).doc.pictures[0].file.clone()), (10, None));
        let before = shown(&app, 1).doc.pictures[0].key;
        set_text(&mut app, "height='20'", "height='10'");
        run(&mut app, |a| sync(a, 1, 20, 12));
        assert_ne!(shown(&app, 1).doc.pictures[0].key, before);
        assert_eq!(cells(&app, 1), 5);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_markdown_preview_draws_diagrams_and_local_images() {
        // spec: pictures.AC-004 pictures.AC-005 pictures.AC-008
        let (mut app, dir) = app("md", "n.md", DIAGRAM);
        app.open_preview();
        sync(&mut app, 1, 60, 30);
        let text = |a: &App| a.tabs[1].file.text.to_string();
        assert_eq!(shown(&app, 1).doc.pictures.len(), 2, "the web image is not asked for");
        assert!(cells(&app, 1) == 0 && text(&app).contains("│ A "), "text until they are ready: {}", text(&app));
        run(&mut app, |a| sync(a, 1, 60, 30));
        let drawn = cells(&app, 1);
        assert!(drawn > 2 && !text(&app).contains("│ A ") && text(&app).contains("▣ Web"), "{}", text(&app));
        assert!(!text(&app).contains(PLACEHOLDER));
        // A line half typed: the last good picture stays, with the reason under it.
        set_text(&mut app, "A --> B", "A --> B[");
        run(&mut app, |a| {
            sync(a, 1, 60, 30);
            assert_eq!(cells(a, 1), drawn, "the preview does not jump");
        });
        assert!(text(&app).contains("⚠ Not drawn yet: "), "{}", text(&app));
        // Another diagram before it that is broken from the start: never the old picture.
        set_text(&mut app, "# Title", "```mermaid\nnothing\n```");
        run(&mut app, |a| sync(a, 1, 60, 30));
        assert_eq!(cells(&app, 1), 1, "only the image is a picture");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn without_pictures_the_preview_is_text_as_before() {
        // spec: pictures.AC-006
        let (mut app, dir) = app("off", "n.md", DIAGRAM);
        app.pictures = Pictures::new(None);
        app.open_preview();
        sync(&mut app, 1, 60, 30);
        assert_eq!(format!("{}\n", app.tabs[1].file.text), super::super::draw_plain(DIAGRAM, 60));
        app.open(&dir.join("a.png"));
        sync(&mut app, 2, 60, 30);
        let text = app.tabs[2].file.text.to_string();
        assert!(text.contains("No picture: ") && text.contains("40 x 20  PNG"), "{text}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_picture_scrolled_sideways_is_cut_at_whole_cells() {
        // spec: pictures.AC-007
        let row = crate::graphics::row(7, 2, 10);
        let cut = super::super::cut(&ratatui::text::Line::from(row.clone()), 3, 4);
        assert_eq!(cut.spans, row[3..7]);
    }

    #[test]
    fn the_docs_name_pictures() {
        // spec: pictures.AC-013
        for (name, text) in [
            ("README.md", include_str!("../../README.md")),
            ("tutorial", include_str!("../../docs/tutorial/12-markdown-and-csv.md")),
            ("config", crate::config::DEFAULT),
            ("DESIGN.md", include_str!("../../DESIGN.md")),
        ] {
            assert!(text.contains("pictures = "), "{name}");
        }
    }
}
