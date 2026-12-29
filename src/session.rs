//! What CodeOS remembers between runs, in ~/.config/codeos/state.json: each project's
//! open tabs (with cursor and scroll) and the recently opened files.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::app::App;

/// Recent files kept, across projects.
const RECENT: usize = 50;

#[derive(Debug, Default, PartialEq)]
pub struct Tab {
    pub path: PathBuf,
    pub cursor: usize,
    pub scroll: usize,
}

#[derive(Debug, Default, PartialEq)]
pub struct State {
    pub projects: HashMap<PathBuf, (Vec<Tab>, usize)>,
    pub recent: Vec<PathBuf>,
    /// The side panel's width, once the user changed it.
    pub explorer_width: Option<u16>,
    /// Each project's pinned files (src/pins.rs), pin 1 first.
    pub pins: HashMap<PathBuf, Vec<PathBuf>>,
    /// The interpreter picked for each project (Python: Select Interpreter).
    pub python: HashMap<PathBuf, PathBuf>,
    /// Source Control as a list rather than a tree.
    pub scm_list: bool,
    /// How diffs are laid out, once chosen with t: "split" or "unified".
    pub diff_layout: Option<String>,
}

fn path() -> PathBuf {
    crate::config::dir().join("state.json")
}

impl State {
    pub fn parse(text: &str) -> State {
        let Ok(v) = serde_json::from_str::<Value>(text) else { return State::default() };
        let mut state = State::default();
        if let Some(projects) = v["projects"].as_object() {
            for (root, p) in projects {
                let tabs = p["tabs"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|t| {
                                Some(Tab {
                                    path: PathBuf::from(t["path"].as_str()?),
                                    cursor: t["cursor"].as_u64().unwrap_or(0) as usize,
                                    scroll: t["scroll"].as_u64().unwrap_or(0) as usize,
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let active = p["active"].as_u64().unwrap_or(0) as usize;
                state.projects.insert(PathBuf::from(root), (tabs, active));
            }
        }
        if let Some(r) = v["recent"].as_array() {
            state.recent = r.iter().filter_map(|p| p.as_str().map(PathBuf::from)).collect();
        }
        state.explorer_width = v["explorer_width"].as_u64().map(|w| w as u16);
        state.scm_list = v["scm_list"].as_bool().unwrap_or(false);
        state.diff_layout = v["diff_layout"].as_str().map(String::from);
        if let Some(pins) = v["pins"].as_object() {
            for (root, list) in pins {
                let list: Vec<PathBuf> = list.as_array().into_iter().flatten().filter_map(|p| p.as_str().map(PathBuf::from)).collect();
                state.pins.insert(PathBuf::from(root), list);
            }
        }
        if let Some(python) = v["python"].as_object() {
            for (root, p) in python {
                if let Some(p) = p.as_str() {
                    state.python.insert(PathBuf::from(root), PathBuf::from(p));
                }
            }
        }
        state
    }

    pub fn to_json(&self) -> String {
        let projects: serde_json::Map<String, Value> = self
            .projects
            .iter()
            .map(|(root, (tabs, active))| {
                let tabs: Vec<Value> = tabs
                    .iter()
                    .map(|t| json!({ "path": t.path.to_string_lossy(), "cursor": t.cursor, "scroll": t.scroll }))
                    .collect();
                (root.to_string_lossy().into_owned(), json!({ "tabs": tabs, "active": active }))
            })
            .collect();
        let recent: Vec<String> = self.recent.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        let mut v = json!({ "projects": projects, "recent": recent });
        if let Some(w) = self.explorer_width {
            v["explorer_width"] = json!(w);
        }
        if self.scm_list {
            v["scm_list"] = json!(true);
        }
        if let Some(l) = &self.diff_layout {
            v["diff_layout"] = json!(l);
        }
        if !self.pins.is_empty() {
            let pins: serde_json::Map<String, Value> = self
                .pins
                .iter()
                .map(|(root, list)| (root.to_string_lossy().into_owned(), json!(list.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>())))
                .collect();
            v["pins"] = Value::Object(pins);
        }
        if !self.python.is_empty() {
            let python: serde_json::Map<String, Value> =
                self.python.iter().map(|(root, p)| (root.to_string_lossy().into_owned(), json!(p.to_string_lossy()))).collect();
            v["python"] = Value::Object(python);
        }
        serde_json::to_string_pretty(&v).unwrap_or_default()
    }

    pub fn load() -> State {
        std::fs::read_to_string(path()).map(|t| State::parse(&t)).unwrap_or_default()
    }

    /// Puts `file` first in the recent list.
    pub fn touch(recent: &mut Vec<PathBuf>, file: &Path) {
        recent.retain(|p| p != file);
        recent.insert(0, file.to_path_buf());
        recent.truncate(RECENT);
    }
}

impl App {
    fn session_root(&self) -> PathBuf {
        std::fs::canonicalize(&self.root).unwrap_or(self.root.clone())
    }

    /// Opens the tabs this project had open last time, where they were.
    pub fn restore_session(&mut self) {
        let state = State::load();
        self.recent = state.recent.clone();
        self.explorer_width = state.explorer_width;
        self.scm.list = state.scm_list;
        self.diff_layout = crate::diffview::Layout::from_name(state.diff_layout.as_deref());
        self.pins.list = state.pins.get(&self.session_root()).cloned().unwrap_or_default();
        if let Some(p) = state.python.get(&self.session_root()) {
            self.set_python(Some(p.clone()));
        }
        let Some((tabs, active)) = state.projects.get(&self.session_root()) else { return };
        let before = self.tabs.len();
        for t in tabs {
            if !t.path.is_file() || self.tabs.iter().any(|e| e.file.path.as_ref() == Some(&t.path)) {
                continue;
            }
            self.open(&t.path);
            if let Some(e) = self.tabs.last_mut() {
                e.cursor = t.cursor.min(e.len());
                e.scroll_line = t.scroll.min(e.line_count().saturating_sub(1));
            }
        }
        if before == 0 && !self.tabs.is_empty() {
            self.active = (*active).min(self.tabs.len() - 1);
        }
        // Restoring is not opening: the recent list keeps its order.
        self.recent = state.recent.clone();
        self.follow_cursor = false;
    }

    /// Writes this project's tabs and the recent list.
    pub fn save_session(&self) {
        let mut state = State::load();
        let tabs: Vec<Tab> = self
            .tabs
            .iter()
            .filter_map(|e| Some(Tab { path: e.file.path.clone().or_else(|| crate::preview::tab::image_of(e).map(Into::into))?, cursor: e.cursor, scroll: e.scroll_line }))
            .filter(|t| t.path.is_file())
            .collect();
        state.projects.insert(self.session_root(), (tabs, self.active));
        // Other runs may have opened files meanwhile: ours go first.
        let mut recent = state.recent.clone();
        for p in self.recent.iter().rev() {
            State::touch(&mut recent, p);
        }
        state.recent = recent;
        if self.explorer_width.is_some() {
            state.explorer_width = self.explorer_width;
        }
        state.scm_list = self.scm.list;
        state.diff_layout = self.diff_layout.name().map(String::from);
        if self.pins.list.is_empty() {
            state.pins.remove(&self.session_root());
        } else {
            state.pins.insert(self.session_root(), self.pins.list.clone());
        }
        match &self.pyenv.chosen {
            Some(p) => state.python.insert(self.session_root(), p.clone()),
            None => state.python.remove(&self.session_root()),
        };
        let _ = std::fs::create_dir_all(crate::config::dir());
        let _ = std::fs::write(path(), state.to_json());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trips() {
        let mut s = State::default();
        s.projects.insert(PathBuf::from("/p"), (vec![Tab { path: "/p/a.rs".into(), cursor: 7, scroll: 2 }], 0));
        State::touch(&mut s.recent, Path::new("/p/a.rs"));
        State::touch(&mut s.recent, Path::new("/q/b.rs"));
        State::touch(&mut s.recent, Path::new("/p/a.rs"));
        s.pins.insert(PathBuf::from("/p"), vec![PathBuf::from("/p/b.rs"), PathBuf::from("/p/a.rs")]);
        s.python.insert(PathBuf::from("/p"), PathBuf::from("/p/.venv/bin/python"));
        assert_eq!(s.recent, vec![PathBuf::from("/p/a.rs"), PathBuf::from("/q/b.rs")]);
        assert_eq!(State::parse(&s.to_json()), s);
        assert_eq!(State::parse("not json"), State::default());
    }
}
