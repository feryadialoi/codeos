//! More pickers, as telescope has them: workspace Diagnostics (with a severity filter),
//! Keymaps, Registers, Marks, the Jump List and Command History, and Resume Last Picker,
//! which opens the picker closed last with its query and selection.

use std::path::{Path, PathBuf};

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::App;
use crate::keymap::{Action, CMD, Chord, SHIFT};
use crate::palette::{Item, Mode, Palette, Target};

/// The first line of `text`, its runs of blanks squeezed, at most `max` characters.
fn one_line(text: &str, max: usize) -> String {
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    let squeezed = first.split_whitespace().collect::<Vec<_>>().join(" ");
    if squeezed.chars().count() > max { format!("{}…", squeezed.chars().take(max).collect::<String>()) } else { squeezed }
}

/// Whether a diagnostic of `severity` shows under the filter (0 all, 1 errors, 2 warnings,
/// 3 information and hints).
pub fn severity_shown(filter: u8, severity: u8) -> bool {
    match filter {
        0 => true,
        3 => severity >= 3,
        f => severity == f,
    }
}

/// Pickers that Resume Last Picker brings back. Settings and Color Theme act while open, and
/// the call tree and Replace in Project's second step depend on state kept elsewhere.
fn resumable(mode: Mode) -> bool {
    mode.has_list() && !matches!(mode, Mode::Settings | Mode::Themes | Mode::ProjectReplace | Mode::CallHierarchy { .. })
}

impl App {
    /// The line and the LSP position (UTF-8) of character `pos` in `path`, from its open
    /// editor or else the file on disk.
    fn place_of(&self, path: &Path, pos: usize) -> Option<(usize, String, serde_json::Value)> {
        let rope = match self.tabs.iter().find(|e| e.file.path.as_deref() == Some(path)) {
            Some(e) => e.file.text.clone(),
            None => ropey::Rope::from_str(&std::fs::read_to_string(path).ok()?),
        };
        let pos = pos.min(rope.len_chars());
        let line = rope.char_to_line(pos);
        let text = rope.line(line).to_string();
        Some((line, text, crate::lsp::to_position(&rope, pos, true)))
    }

    /// Every file's diagnostics of the severity asked for, a heading per file.
    pub(crate) fn diagnostic_items(&self, severity: u8) -> Vec<Item> {
        let mut paths: Vec<&PathBuf> = self.lsp.diagnostics.keys().collect();
        paths.sort();
        let mut items = Vec::new();
        for path in paths {
            let mut list: Vec<&crate::lsp::Diagnostic> = self.lsp.diagnostics[path].iter().filter(|d| severity_shown(severity, d.severity)).collect();
            if list.is_empty() {
                continue;
            }
            list.sort_by_key(|d| (d.start["line"].as_u64(), d.start["character"].as_u64()));
            let utf8 = self.lsp.servers.values().find(|s| s.versions.contains_key(path)).is_some_and(|s| s.utf8);
            let rel = self.relative(path);
            let (dir, name) = match rel.rfind('/') {
                Some(i) => (rel[..i].to_string(), rel[i + 1..].to_string()),
                None => (String::new(), rel.clone()),
            };
            items.push(Item { label: name, detail: format!("{dir}\u{0}{}", list.len()), target: Target::Group(path.clone()) });
            for d in list {
                let mark = match d.severity {
                    1 => "✖",
                    2 => "⚠",
                    3 => "ℹ",
                    _ => "·",
                };
                let line = d.start["line"].as_u64().unwrap_or(0) + 1;
                items.push(Item {
                    label: format!("{mark} {}", one_line(&d.message, 200)),
                    detail: format!("{line}"),
                    target: Target::Location(path.clone(), d.start.clone(), utf8),
                });
            }
        }
        items
    }

    /// Every key with its action: vim's Space keys first, then the keymap's.
    pub(crate) fn keymap_items(&self) -> Vec<Item> {
        let mut items = Vec::new();
        let item = |key: String, a: Action| Item { label: format!("{key:<12} {}", a.title()), detail: a.id().to_string(), target: Target::Action(a) };
        if self.vim.is_some() {
            for (k, a) in crate::vim::LEADER {
                let key = if *k == ' ' { "Space Space".to_string() } else { format!("Space {k}") };
                items.push(item(key, *a));
            }
        }
        let mut keys: Vec<(Chord, Action)> =
            self.keymap.bindings().filter(|(c, _)| self.keymap.cmd_works || c.mods & CMD == 0).collect();
        keys.sort_by_key(|(c, a)| (a.title(), c.to_string()));
        items.extend(keys.into_iter().map(|(c, a)| item(c.to_string(), a)));
        items
    }

    /// The named registers and the clipboard (`+`), each with its first line.
    pub(crate) fn register_items(&mut self) -> Vec<Item> {
        let saved = self.clipboard.register.take();
        let (clip, _) = self.clipboard.paste();
        self.clipboard.register = saved;
        let mut regs = vec![('+', clip, false)];
        regs.extend(self.clipboard.named());
        regs.into_iter()
            .filter(|(_, text, _)| !text.is_empty())
            .map(|(c, text, whole)| {
                let lines = text.trim_end_matches('\n').lines().count().max(1);
                let what = if c == '+' { "clipboard" } else if whole { "lines" } else { "text" };
                Item {
                    label: format!("\"{c}  {}", one_line(&text, 120)),
                    detail: format!("{what} · {lines} line{}", if lines == 1 { "" } else { "s" }),
                    target: Target::Register(c),
                }
            })
            .collect()
    }

    /// Vim marks (m a) in the open files, the current file's first.
    pub(crate) fn mark_items(&self) -> Vec<Item> {
        let mut tabs: Vec<usize> = (0..self.tabs.len()).collect();
        tabs.sort_by_key(|&i| i != self.active);
        let mut items = Vec::new();
        for i in tabs {
            let e = &self.tabs[i];
            let Some(path) = e.file.path.clone() else { continue };
            let mut marks: Vec<(char, usize)> = e.marks.iter().map(|(c, p)| (*c, *p)).collect();
            marks.sort();
            for (c, pos) in marks {
                let pos = pos.min(e.len());
                let line = e.line_of(pos);
                items.push(Item {
                    label: format!("{c}  {}", e.line_text(line).trim()),
                    detail: format!("{}:{}", self.relative(&path), line + 1),
                    target: Target::Location(path.clone(), crate::lsp::to_position(&e.file.text, pos, true), true),
                });
            }
        }
        items
    }

    /// Vim's jump list, the newest place first.
    pub(crate) fn jump_items(&self) -> Vec<Item> {
        let Some(v) = self.vim.as_ref() else { return Vec::new() };
        v.jump_list()
            .iter()
            .rev()
            .filter_map(|(path, pos)| {
                let path = path.clone()?;
                let (line, text, at) = self.place_of(&path, *pos)?;
                Some(Item {
                    label: text.trim().to_string(),
                    detail: format!("{}:{}", self.relative(&path), line + 1),
                    target: Target::Location(path, at, true),
                })
            })
            .collect()
    }

    /// The `:` commands run before, the newest first.
    pub(crate) fn history_items(&self) -> Vec<Item> {
        self.ex.history().iter().rev().map(|c| Item { label: c.clone(), detail: String::new(), target: Target::Ex(c.clone()) }).collect()
    }

    /// Closes the picker, kept for Resume Last Picker when it is one to bring back.
    pub(crate) fn remember_picker(&mut self) {
        if let Some(p) = self.palette.take()
            && resumable(p.mode)
        {
            self.last_picker = Some(p);
        }
    }

    /// Resume Last Picker (Space ;): the picker closed last, its query and selection kept.
    pub fn resume_picker(&mut self) {
        match self.last_picker.clone() {
            Some(mut p) => {
                // Back to typing, as telescope resumes.
                p.normal = false;
                self.palette_origin = self.current().map(|e| (e.cursor, e.anchor, e.scroll_line));
                self.palette = Some(p);
            }
            None => self.message = Some("No picker to resume yet".into()),
        }
    }

    /// Enter on a register: its text goes in after the cursor, as `"ap` would.
    pub(crate) fn paste_register(&mut self, c: char) {
        if self.tabs.is_empty() {
            self.message = Some("Open a file to paste into".into());
            return;
        }
        self.focus = crate::app::Focus::Editor;
        if self.vim_enabled() {
            let keys = if c == '+' { "p".to_string() } else { format!("\"{c}p") };
            self.vim_feed(&keys);
        } else {
            self.clipboard.register = (c != '+').then_some(c);
            self.run(Action::Paste);
            self.clipboard.register = None;
        }
    }

    /// Opens one of these pickers; Jump List says why it is empty without vim.
    pub fn open_picker(&mut self, mode: Mode) {
        if mode == Mode::Jumps && self.vim.is_none() {
            self.message = Some("The jump list is kept in vim mode".into());
            return;
        }
        self.open_palette(mode);
        let empty = self.palette.as_ref().is_some_and(|p| p.items.is_empty());
        if empty && !matches!(mode, Mode::Diagnostics { .. }) {
            self.palette = None;
            self.message = Some(match mode {
                Mode::Registers => "The registers and the clipboard are empty",
                Mode::Marks => "No marks yet (m a sets one)",
                Mode::Jumps => "No jumps yet (G, %, n, marks ... jump)",
                Mode::History => "No : commands yet",
                _ => "Nothing to show",
            }
            .into());
        }
    }

    /// Keys these pickers handle themselves: Tab and ⇧Tab step the diagnostics' severity.
    pub(crate) fn picker_key(&mut self, chord: Chord, _ev: &KeyEvent) -> bool {
        let Some(p) = self.palette.as_ref() else { return false };
        let Mode::Diagnostics { severity } = p.mode else { return false };
        if chord.key != KeyCode::Tab || chord.mods & !SHIFT != 0 {
            return false;
        }
        let next = if chord.mods & SHIFT != 0 { (severity + 3) % 4 } else { (severity + 1) % 4 };
        let input = p.input.clone();
        let normal = p.normal;
        let items = self.diagnostic_items(next);
        let mut p = Palette::new(Mode::Diagnostics { severity: next }, items, input);
        p.normal = normal;
        p.skip_group();
        self.palette = Some(p);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(text: &str) -> App {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("codeos-pick-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.rs");
        std::fs::write(&path, text).unwrap();
        let mut a = App::new(dir, Some(path), crate::keymap::Keymap::defaults(), Vec::new(), crate::config::Config::for_tests());
        a.clipboard = crate::clipboard::Clipboard::memory();
        a
    }

    fn diag(line: u64, severity: u8, message: &str) -> crate::lsp::Diagnostic {
        let at = serde_json::json!({ "line": line, "character": 0 });
        crate::lsp::Diagnostic { start: at.clone(), end: at, severity, message: message.into(), raw: serde_json::Value::Null }
    }

    #[test]
    fn severity_filter_steps_with_tab() {
        let mut a = app("one\ntwo\n");
        let path = a.current().unwrap().file.path.clone().unwrap();
        a.lsp.diagnostics.insert(path, vec![diag(1, 2, "unused"), diag(0, 1, "broken\nmore")]);
        a.open_picker(Mode::Diagnostics { severity: 0 });
        let labels = |a: &App| a.palette.as_ref().unwrap().items.iter().map(|i| i.label.clone()).collect::<Vec<_>>();
        assert_eq!(labels(&a), ["a.rs", "✖ broken", "⚠ unused"]);
        // The selection starts past the file's heading.
        assert_eq!(a.palette.as_ref().unwrap().selected, 1);
        let tab = Chord { mods: 0, key: KeyCode::Tab };
        let ev = KeyEvent::from(KeyCode::Tab);
        assert!(a.picker_key(tab, &ev));
        assert_eq!(labels(&a), ["a.rs", "✖ broken"]);
        assert!(a.picker_key(tab, &ev));
        assert_eq!(labels(&a), ["a.rs", "⚠ unused"]);
        assert!(a.picker_key(tab, &ev));
        assert!(labels(&a).is_empty());
        assert!(a.picker_key(Chord { mods: SHIFT, key: KeyCode::Tab }, &ev));
        assert_eq!(a.palette.as_ref().unwrap().mode, Mode::Diagnostics { severity: 2 });
    }

    #[test]
    fn keymaps_list_space_keys_and_run_them() {
        let mut a = app("x\n");
        let items = a.keymap_items();
        assert!(items.iter().any(|i| i.label.starts_with("Space p") && i.label.ends_with("Go to File...")));
        assert!(items.iter().any(|i| i.label.starts_with("Ctrl+P") && i.detail == "go.toFile"));
        a.open_palette(Mode::Keymaps);
        a.palette.as_mut().unwrap().insert("Toggle Explorer");
        let shown = a.show_explorer;
        a.palette_accept(false);
        assert_eq!(a.show_explorer, !shown);
    }

    #[test]
    fn registers_list_and_paste() {
        let mut a = app("abc\n");
        a.vim_feed("\"ayiw");
        let items = a.register_items();
        assert!(items.iter().any(|i| i.label == "\"a  abc"), "{:?}", items.iter().map(|i| &i.label).collect::<Vec<_>>());
        a.paste_register('a');
        assert_eq!(a.current().unwrap().file.text.to_string(), "aabcbc\n");
    }

    #[test]
    fn marks_jumps_and_history_list_places() {
        let mut a = app("one\ntwo\nthree\n");
        a.vim_feed("jma");
        a.vim_feed("G");
        let marks = a.mark_items();
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].label, "a  two");
        assert!(marks[0].detail.ends_with("a.rs:2"));
        let jumps = a.jump_items();
        assert_eq!(jumps[0].label, "two");
        a.ex.remember("1");
        a.ex.remember("s/one/ONE/");
        let history = a.history_items();
        assert_eq!(history[0].label, "s/one/ONE/");
        // Enter runs it again.
        a.open_palette(Mode::History);
        a.palette_accept(false);
        assert_eq!(a.current().unwrap().file.text.to_string(), "one\ntwo\nthree\n");
        a.vim_feed("gg");
        a.open_palette(Mode::History);
        a.palette_accept(false);
        assert_eq!(a.current().unwrap().file.text.to_string(), "ONE\ntwo\nthree\n");
    }

    #[test]
    fn resume_brings_back_query_and_selection() {
        let mut a = app("x\n");
        a.open_palette(Mode::Commands);
        a.palette.as_mut().unwrap().insert("toggle");
        a.palette.as_mut().unwrap().down();
        let selected = a.palette.as_ref().unwrap().selected;
        a.palette_cancel();
        assert!(a.palette.is_none());
        a.resume_picker();
        let p = a.palette.as_ref().unwrap();
        assert_eq!((p.mode, p.input.as_str(), p.selected), (Mode::Commands, "toggle", selected));
    }
}
