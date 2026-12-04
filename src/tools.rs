//! What the Tools share: the pickers they open in the Command Palette, the split a result
//! opens in beside the file, and their settings in config.toml.

use crate::app::App;
use crate::file::File;
use crate::palette::{Item, Mode, Palette};

/// A Tools list in the Command Palette; Enter hands the chosen item's value to `tool_accept`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Picker {
    /// HTTP: Select Environment.
    HttpEnv,
}

impl Picker {
    pub fn title(self) -> &'static str {
        match self {
            Picker::HttpEnv => "HTTP: Environment",
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Picker::HttpEnv => "Pick the environment {{variables}} come from (http-client.env.json)",
        }
    }
}

impl App {
    pub fn open_tool_picker(&mut self, picker: Picker, items: Vec<Item>) {
        self.palette = Some(Palette::new(Mode::Tool(picker), items, String::new()));
    }

    /// Enter on an item of a Tools picker.
    pub fn tool_accept(&mut self, picker: Picker, value: String) {
        match picker {
            Picker::HttpEnv => {
                self.message = Some(format!("HTTP environment: {value}"));
                self.http.env = Some(value);
            }
        }
    }

    /// Space t (and a lens) in a file a Tool runs: true when it was one.
    pub fn tool_run_here(&mut self) -> bool {
        match self.current().and_then(|e| e.file.language) {
            Some(crate::syntax::Language::Http) => {
                self.send_request();
                true
            }
            _ => false,
        }
    }

    /// Background work the Tools are waiting on; true when something arrived.
    pub fn tools_poll(&mut self) -> bool {
        self.http_poll()
    }

    /// Shows `file` in a split beside the current one, replacing the tab whose title starts
    /// with `key` (the last response or result), and keeps the focus where it is.
    pub fn show_beside(&mut self, file: File, key: &str) {
        self.sync_panes();
        let (source_tab, source_pane) = (self.active, self.pane);
        let editor = crate::editor::Editor::new(file);
        let tab = match self.tabs.iter().position(|e| e.file.path.is_none() && e.file.title.as_deref().is_some_and(|t| t.starts_with(key))) {
            Some(i) => {
                self.tabs[i] = editor;
                i
            }
            None => {
                self.tabs.push(editor);
                self.tabs.len() - 1
            }
        };
        if !self.panes.contains(&tab) {
            if source_pane + 1 < self.panes.len() {
                self.panes[source_pane + 1] = tab;
            } else if self.panes.len() < 4 {
                self.panes.push(tab);
            } else if let Some(last) = self.panes.last_mut() {
                *last = tab;
            }
        }
        // A tab shown in the source's own split (it was the only one) gives way to the file.
        self.active = source_tab;
        self.pane = source_pane;
        self.panes[source_pane] = source_tab;
    }
}
