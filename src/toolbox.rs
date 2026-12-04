//! What the Tools share: the pickers they open in the Command Palette, the split a result
//! opens in beside the file, and their settings in config.toml.

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::App;
use crate::file::File;
use crate::keymap::{ALT, CMD, CTRL, Chord};
use crate::palette::{Item, Mode, Palette};

/// The Tools' settings in config.toml.
#[derive(Debug, PartialEq)]
pub struct UserConfig {
    /// `zen_width = 100`: the text's width in zen mode.
    pub zen_width: u16,
    /// `[db.<name>] url = "postgres://..."`, in the file's order.
    pub dbs: Vec<(String, String)>,
    /// `[[task]] name = "...", cmd = "...", cwd = "..."` for the tasks list.
    pub tasks: Vec<UserTask>,
}

impl Default for UserConfig {
    fn default() -> UserConfig {
        UserConfig { zen_width: 100, dbs: Vec::new(), tasks: Vec::new() }
    }
}

/// A task of the user's own, from config.toml.
#[derive(Clone, Debug, PartialEq)]
pub struct UserTask {
    pub name: String,
    pub cmd: String,
    /// The folder it runs in, relative to the project (the project when left out).
    pub cwd: Option<String>,
}

/// The Tools' settings in a config.toml's text, and what is wrong in them.
pub fn read_config(text: &str) -> (UserConfig, Vec<String>) {
    let mut config = UserConfig::default();
    let mut problems = Vec::new();
    let Ok(table) = text.parse::<toml::Table>() else { return (config, problems) };
    match table.get("zen_width") {
        None => {}
        Some(toml::Value::Integer(n)) if (40..=400).contains(n) => config.zen_width = *n as u16,
        Some(other) => problems.push(format!("zen_width = {other}: use a number of columns from 40 to 400")),
    }
    match table.get("db") {
        None => {}
        Some(toml::Value::Table(dbs)) => {
            for (name, db) in dbs {
                match db.get("url").and_then(|u| u.as_str()) {
                    Some(url) => config.dbs.push((name.clone(), url.to_string())),
                    None => problems.push(format!("[db.{name}] needs url = \"postgres://...\" (or mysql://, sqlite:)")),
                }
            }
        }
        Some(_) => problems.push("db must be tables: [db.<name>] url = \"...\"".into()),
    }
    match table.get("task") {
        None => {}
        Some(toml::Value::Array(tasks)) => {
            for (i, t) in tasks.iter().enumerate() {
                let field = |k: &str| t.get(k).and_then(|v| v.as_str()).map(String::from);
                match (field("name"), field("cmd")) {
                    (Some(name), Some(cmd)) => config.tasks.push(UserTask { name, cmd, cwd: field("cwd") }),
                    _ => problems.push(format!("[[task]] number {} needs name = \"...\" and cmd = \"...\"", i + 1)),
                }
            }
        }
        Some(_) => problems.push("task must be a list: [[task]] name = \"...\" cmd = \"...\"".into()),
    }
    (config, problems)
}

/// Problems in the Tools' settings, for config.toml's check.
pub fn check(text: &str, problems: &mut Vec<String>) {
    problems.extend(read_config(text).1);
}

/// The Tools' settings, read from config.toml when asked so an edit applies at once. Tests
/// never read the user's file.
pub fn user_config() -> UserConfig {
    if cfg!(test) {
        return UserConfig::default();
    }
    std::fs::read_to_string(crate::config::dir().join("config.toml")).map(|t| read_config(&t).0).unwrap_or_default()
}

/// A Tools list in the Command Palette; Enter hands the chosen item's value to `tool_accept`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Picker {
    /// HTTP: Select Environment.
    HttpEnv,
    /// Database: Choose Connection, for .sql files.
    DbConnection,
    /// Database: Browse, its first step: the connections.
    DbBrowse,
    /// Database: Browse, a connection's tables.
    DbTables,
    /// Task: Run Task.
    Tasks,
    /// Python: Select Interpreter.
    PythonInterpreter,
}

impl Picker {
    pub fn title(self) -> &'static str {
        match self {
            Picker::HttpEnv => "HTTP: Environment",
            Picker::DbConnection => "Database: Connection for .sql files",
            Picker::DbBrowse => "Database: Browse",
            Picker::DbTables => "Database: Tables",
            Picker::Tasks => "Task: Run Task",
            Picker::PythonInterpreter => "Python: Select Interpreter",
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Picker::HttpEnv => "Pick the environment {{variables}} come from (http-client.env.json)",
            Picker::DbConnection => "Pick the database .sql files run against",
            Picker::DbBrowse => "Pick a connection to list its tables",
            Picker::DbTables => "Enter: first 100 rows · d (Esc first) or Tab: columns and indexes",
            Picker::Tasks => "Run a task in a new terminal tab",
            Picker::PythonInterpreter => "Pick the Python this project's tests, debugger, language server and terminal use",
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
            Picker::DbConnection => self.choose_connection(value),
            Picker::DbBrowse => self.browse_tables(value),
            Picker::DbTables => self.open_table(&value, false),
            Picker::Tasks => self.choose_task(&value),
            Picker::PythonInterpreter => self.choose_python(&value),
        }
    }

    /// Space t (and a lens) in a file a Tool runs: true when it was one.
    pub fn tool_run_here(&mut self) -> bool {
        match self.current().and_then(|e| e.file.language) {
            Some(crate::syntax::Language::Http) => {
                self.send_request();
                true
            }
            Some(crate::syntax::Language::Sql | crate::syntax::Language::MongoDb) => {
                self.run_statement();
                true
            }
            _ => false,
        }
    }

    /// Background work the Tools are waiting on; true when something arrived.
    pub fn tools_poll(&mut self) -> bool {
        // Both, so neither waits for the other's turn.
        let http = self.http_poll();
        self.db_poll() || http
    }

    /// The Tools pickers' own keys; true when the key was one. In the tables list, `d` (in
    /// the list's Normal mode) or Tab shows the selected table's columns and indexes.
    pub fn tool_palette_key(&mut self, chord: Chord, ev: &KeyEvent) -> bool {
        let Some(p) = self.palette.as_ref() else { return false };
        if p.mode != Mode::Tool(Picker::DbTables) || chord.mods & (CMD | CTRL | ALT) != 0 {
            return false;
        }
        let columns = matches!(ev.code, KeyCode::Tab) || (p.normal && ev.code == KeyCode::Char('d'));
        if !columns {
            return false;
        }
        if let Some(crate::palette::Target::Tool(value)) = p.selected_item().map(|i| &i.target) {
            let value = value.clone();
            self.palette = None;
            self.open_table(&value, true);
        }
        true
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn databases_come_from_config_toml() {
        let (config, problems) = read_config("theme = \"dark\"\n[db.local]\nurl = \"postgres://me@h/app\"\n[db.broken]\nhost = \"x\"\n");
        assert_eq!(config.dbs, [("local".to_string(), "postgres://me@h/app".to_string())]);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("[db.broken]"));
        assert_eq!(read_config("").0, UserConfig::default());
        assert_eq!(read_config("zen_width = 88\n").0.zen_width, 88);
        assert_eq!(read_config("zen_width = 2\n").1.len(), 1);
        let (config, problems) = read_config("[[task]]\nname = \"serve\"\ncmd = \"./serve\"\ncwd = \"web\"\n[[task]]\nname = \"half\"\n");
        assert_eq!(config.tasks, [UserTask { name: "serve".into(), cmd: "./serve".into(), cwd: Some("web".into()) }]);
        assert!(problems[0].contains("number 2"), "{problems:?}");
    }
}
