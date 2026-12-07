//! The Markdown Preview tab: opened in a split beside its file, drawn again when the file
//! changes (typed, or on disk) or the split's width changes, and following the file's cursor.

use std::path::Path;

use ropey::Rope;

use super::Shown;
use crate::app::App;
use crate::editor::Editor;
use crate::file::File;

/// Whether a path is a Markdown file the preview can show.
fn previewable(path: &Path) -> bool {
    matches!(path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref(), Some("md" | "markdown" | "mdx" | "mmd" | "mermaid"))
}

impl App {
    /// Markdown: Open Preview to the Side. The preview goes in the split right of this one
    /// (a new split when there is room) and the focus stays in the text.
    pub fn open_preview(&mut self) {
        let Some(e) = self.current() else { return };
        if e.file.preview.is_some() {
            return;
        }
        let Some(path) = e.file.path.clone().filter(|p| previewable(p)) else {
            self.message = Some("Markdown Preview: open a Markdown file first".into());
            return;
        };
        if !self.markdown_viewer.is_empty() {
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
                let mut file = File::view(format!("Preview {name}"), Rope::new(), None);
                file.preview = Some(Box::new(Shown { source: path, from: None, revision: 0, doc: Default::default(), followed: None }));
                self.tabs.push(Editor::new(file));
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
    let key = (revision, disk, width);
    let own = app.tabs[tab].file.revision();
    if shown.from != Some(key) || own != shown.revision {
        let text = match open {
            Some(i) => app.tabs[i].file.text.to_string(),
            None => std::fs::read_to_string(&source).unwrap_or_else(|e| format!("> [!CAUTION]\n> {}: {e}", source.display())),
        };
        let mermaid = source.extension().is_some_and(|e| e == "mmd" || e == "mermaid");
        let text = if mermaid { format!("```mermaid\n{text}\n```") } else { text };
        let doc = super::render(&text, width.max(20));
        let old = &app.tabs[tab];
        let (line, scroll, followed) = (old.line_of(old.cursor), old.scroll_line, shown.followed);
        let title = old.file.title.clone().unwrap_or_default();
        let mut file = File::view(title, Rope::from_str(&doc.text()), None);
        let revision = file.revision();
        file.preview = Some(Box::new(Shown { source, from: Some(key), revision, doc, followed }));
        let mut e = Editor::new(file);
        e.go_to_line(line.min(e.line_count().saturating_sub(1)), 0);
        e.scroll_line = scroll.min(e.line_count().saturating_sub(1));
        app.tabs[tab] = e;
    }
    // Follow the text's cursor while the text has the focus.
    let Some(i) = open.filter(|&i| i == app.active) else { return };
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
