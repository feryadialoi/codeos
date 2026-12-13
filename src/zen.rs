//! Zen mode (Space Z) and Maximize Split (⌃W m).
//!
//! Zen hides the Explorer, tabs, status bar, line numbers (relative ones stay when on) and
//! the breadcrumbs, and centers the text at `zen_width` columns. A panel that opens (the
//! Terminal, Test Results, Debug, the Explorer) ends it, so nothing opens unseen.
//!
//! Maximize draws only the focused split over the whole editor area; the other splits are
//! kept as they were and come back when it is toggled off.

use ratatui::layout::Rect;

use crate::app::{App, Focus};
use crate::keymap::Action;

/// The widths Preferences: Settings steps through for zen_width.
pub const WIDTHS: &[&str] = &["80", "100", "120", "140"];

/// The centered part of `area` that zen draws the text in: `width` columns of text, and
/// `gutter` more for relative numbers.
pub fn centered(area: Rect, width: u16, gutter: u16) -> Rect {
    let w = (width + gutter).min(area.width);
    Rect { x: area.x + (area.width - w) / 2, width: w, ..area }
}

impl App {
    /// Space Z, View: Zen Mode.
    pub fn toggle_zen(&mut self) {
        if self.zen {
            self.zen = false;
            self.message = Some("Zen mode off".into());
            return;
        }
        if self.tabs.is_empty() {
            self.message = Some("Open a file first: zen mode shows the file alone".into());
            return;
        }
        // A finished test run's panel closes; a running one or a debug session stays in view.
        if self.test.as_ref().is_some_and(|t| t.status != crate::testrun::Status::Running) {
            self.test = None;
        }
        if self.test.is_some() || self.debug.is_some() {
            self.message = Some("Zen mode waits for the test run or debug session to end".into());
            return;
        }
        // The shells keep running while the panel is hidden.
        self.terminal_open = false;
        self.palette = None;
        self.focus = Focus::Editor;
        self.zen = true;
        self.follow_cursor = true;
        self.message = Some("Zen mode: Space Z again (or opening a panel) ends it".into());
    }

    /// Ends zen before an action that opens a panel or the Explorer. Returns true when the
    /// action is done by that (the Explorer, hidden only by zen, shows again).
    pub fn zen_before(&mut self, action: Action) -> bool {
        if !self.zen {
            return false;
        }
        match action {
            Action::ToggleExplorer if self.show_explorer => {
                self.zen = false;
                true
            }
            Action::ToggleExplorer | Action::FocusExplorer | Action::ToggleExplorerFocus | Action::ShowSourceControl | Action::ShowAttention | Action::FocusLeft => {
                self.zen = false;
                false
            }
            _ => false,
        }
    }

    /// Zen ends when a panel opened anyway (a task, a test run, a debugger, a sidebar's
    /// focus): checked before each draw.
    pub fn zen_check(&mut self) {
        if self.zen && (self.terminal_open || self.test.is_some() || self.debug.is_some() || matches!(self.focus, Focus::Explorer | Focus::SourceControl | Focus::Attention) || self.tabs.is_empty()) {
            self.zen = false;
        }
    }

    /// ⌃W m, View: Maximize Split.
    pub fn toggle_maximize(&mut self) {
        self.sync_panes();
        if !self.maximized && self.panes.len() < 2 {
            self.message = Some("Only one split: nothing to maximize".into());
            return;
        }
        self.maximized = !self.maximized;
        self.follow_cursor = true;
        self.message = Some(if self.maximized { "Split maximized: Ctrl+W m restores the others" } else { "Splits restored" }.into());
    }

    /// The splits drawn, by index: only the focused one when maximized or in zen.
    pub fn shown_panes(&self) -> Vec<usize> {
        if (self.maximized && self.panes.len() > 1) || self.zen { vec![self.pane.min(self.panes.len().saturating_sub(1))] } else { (0..self.panes.len()).collect() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        let dir = std::env::temp_dir().join(format!("codeos-zen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.txt");
        let b = dir.join("b.txt");
        std::fs::write(&a, "alpha line\n").unwrap();
        std::fs::write(&b, "beta line\n").unwrap();
        use crate::config::Config;
        use crate::icons::Icons;
        let config = Config { icons: Icons::None, vim: true, lsp: Default::default(), problems: Vec::new(), format_on_save: false, theme: "dark".into(), wrap: false, inlay_hints: true, transparent: false, relative_numbers: false, inline_diagnostics: true, highlight_references: true, semantic_highlighting: true, sticky_scroll: true, test_lens: true, quality: Default::default(), spell: crate::spell::Scope::Markdown, persistent_undo: true, markdown_viewer: Vec::new() };
        let mut app = App::new(dir, Some(a), crate::keymap::Keymap::defaults(), Vec::new(), config);
        app.open(&b);
        app
    }

    fn screen(a: &mut App, w: u16) -> Vec<String> {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 12)).unwrap();
        term.draw(|f| crate::ui::draw(f, a)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect()).collect()
    }

    #[test]
    fn zen_hides_the_chrome_and_centers_the_text() {
        let mut a = app();
        let before = screen(&mut a, 120);
        assert!(before.iter().any(|r| r.contains("a.txt")), "{before:?}");
        a.run(Action::ToggleZen);
        assert!(a.zen);
        let rows = screen(&mut a, 120);
        let text = rows.iter().find(|r| r.contains("beta line")).unwrap();
        // Centered at zen_width (100) in 120 columns: 10 columns in, no number before it.
        assert_eq!(text.find("beta line"), Some(10), "{text:?}");
        assert!(!rows.iter().any(|r| r.contains("a.txt") || r.contains('╭') || r.contains("NORMAL")), "{rows:?}");
        // Opening a panel ends it.
        a.run(Action::FocusExplorer);
        assert!(!a.zen && a.focus == Focus::Explorer);
        a.run(Action::ToggleZen);
        a.terminal_open = true;
        screen(&mut a, 120);
        assert!(!a.zen);
    }

    #[test]
    fn maximize_keeps_the_other_splits() {
        let mut a = app();
        a.run(Action::ToggleMaximize);
        assert!(!a.maximized, "one split: nothing to maximize");
        a.run(Action::SplitEditor);
        assert_eq!(a.panes.len(), 2);
        a.run(Action::ToggleMaximize);
        assert!(a.maximized);
        screen(&mut a, 120);
        assert_eq!(a.layout.panes.len(), 1);
        assert_eq!(a.panes.len(), 2);
        a.run(Action::ToggleMaximize);
        screen(&mut a, 120);
        assert_eq!(a.layout.panes.len(), 2);
    }
}
