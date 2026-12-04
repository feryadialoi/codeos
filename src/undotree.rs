//! The Undo Tree panel (Space u): every state of the file's text as a tree, with when it was
//! made and what changed. Moving previews that state in the editor, Enter keeps it, Esc goes
//! back. Also g- and g+, and where persistent undo keeps its files.

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::App;

/// Where persistent undo keeps its files: undo/ in the folder state.json is in.
pub fn undo_dir() -> std::path::PathBuf {
    if cfg!(test) {
        // Tests never touch the user's folder.
        std::env::temp_dir().join(format!("codeos-undo-test-{}", std::process::id()))
    } else {
        crate::config::dir().join("undo")
    }
}

/// One row of the panel: a state.
pub struct Row {
    pub id: usize,
    /// How far in its branch is drawn.
    pub depth: usize,
    pub current: bool,
    pub seq: usize,
    pub age: String,
    pub summary: String,
}

pub struct Panel {
    /// The tab whose history it shows.
    pub tab: usize,
    pub rows: Vec<Row>,
    pub selected: usize,
    /// The state when the panel opened, which Esc goes back to.
    origin: usize,
}

/// How long ago, in a few characters.
fn age(time: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let s = now.saturating_sub(time);
    match s {
        0..60 => format!("{s}s ago"),
        60..3600 => format!("{}m ago", s / 60),
        3600..86400 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86400),
    }
}

impl App {
    /// The panel's rows for the history of `tab`.
    fn undo_rows(&mut self, tab: usize) -> Vec<Row> {
        let Some(e) = self.tabs.get_mut(tab) else { return Vec::new() };
        let live = e.file.text.clone();
        let tree = &mut e.file.history;
        let outline = tree.outline();
        outline
            .into_iter()
            .map(|(id, depth)| {
                let summary = match tree.edit_of(id, &live) {
                    Some(edit) => edit.summary(),
                    None => "the text as it was opened".into(),
                };
                let n = &tree.nodes[id];
                Row { id, depth, current: id == tree.current, seq: n.seq, age: age(n.time), summary }
            })
            .collect()
    }

    /// Space u: opens the Undo Tree panel on the current file.
    pub(crate) fn open_undo_tree(&mut self) {
        if self.tabs.is_empty() {
            return;
        }
        let tab = self.active;
        let rows = self.undo_rows(tab);
        let origin = self.tabs[tab].file.history.current;
        let selected = rows.iter().position(|r| r.current).unwrap_or(0);
        self.undo_tree = Some(Panel { tab, rows, selected, origin });
    }

    /// Keys while the panel is open: j k (arrows) move and preview, Enter keeps the state,
    /// Esc or q goes back to where it was. Returns false when the panel is closed.
    pub(crate) fn undo_tree_key(&mut self, ev: KeyEvent) -> bool {
        let Some(p) = self.undo_tree.as_mut() else { return false };
        let (tab, origin) = (p.tab, p.origin);
        let to = match ev.code {
            KeyCode::Char('j') | KeyCode::Down => Some((p.selected + 1).min(p.rows.len().saturating_sub(1))),
            KeyCode::Char('k') | KeyCode::Up => Some(p.selected.saturating_sub(1)),
            KeyCode::Char('g') | KeyCode::Home => Some(0),
            KeyCode::Char('G') | KeyCode::End => Some(p.rows.len().saturating_sub(1)),
            KeyCode::Enter => {
                self.undo_tree = None;
                self.message = Some("Undo Tree: kept this state".into());
                return true;
            }
            KeyCode::Esc | KeyCode::Char('q') => {
                self.undo_tree = None;
                if let Some(e) = self.tabs.get_mut(tab) {
                    e.go_to_state(origin);
                }
                self.follow_cursor = true;
                return true;
            }
            _ => None,
        };
        if let Some(i) = to {
            let id = p.rows.get(i).map(|r| r.id);
            p.selected = i;
            if let (Some(id), Some(e)) = (id, self.tabs.get_mut(tab)) {
                e.go_to_state(id);
            }
            let rows = self.undo_rows(tab);
            if let Some(p) = self.undo_tree.as_mut() {
                p.rows = rows;
            }
            self.follow_cursor = true;
        }
        true
    }

    /// g- and g+: to the state made before or after this one, `n` times, on any branch.
    pub(crate) fn undo_time(&mut self, newer: bool, n: usize) {
        let Some(e) = self.editor() else { return };
        let Some(to) = e.file.history.time_target(newer, n.max(1)) else {
            self.message = Some(if newer { "At the newest change" } else { "At the oldest change" }.into());
            return;
        };
        e.go_to_state(to);
        let seq = e.file.history.nodes[to].seq;
        self.message = Some(format!("Undo state {seq}"));
    }

    /// Before quitting: every open file's undo history is saved (persistent undo).
    pub fn save_undo_all(&mut self) {
        if !self.persistent_undo {
            return;
        }
        let dir = undo_dir();
        for e in self.tabs.iter_mut() {
            let _ = e.file.save_undo(&dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::file::File;

    #[test]
    fn history_survives_closing_when_the_text_is_unchanged() {
        let dir = std::env::temp_dir().join(format!("codeos-undo-persist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.txt");
        std::fs::write(&path, "one\n").unwrap();
        let store = dir.join("undo");
        let mut e = crate::editor::Editor::new(File::open(&path).unwrap());
        e.insert_at(3, " two");
        e.insert_at(7, " three");
        e.undo();
        e.insert_at(7, " four");
        e.file.save().unwrap();
        e.file.save_undo(&store).unwrap();
        // Opened again: the history is there, branch and all, and the file is clean.
        let mut f = crate::editor::Editor::new(File::open(&path).unwrap());
        assert!(f.file.load_undo(&store));
        assert!(!f.file.is_dirty());
        assert_eq!(f.file.history.outline().len(), 4);
        f.undo();
        assert_eq!(f.file.text.to_string(), "one two\n");
        assert!(f.file.is_dirty());
        f.redo();
        assert!(!f.file.is_dirty());
        // Changed on disk since: the history no longer fits and is left alone.
        std::fs::write(&path, "other\n").unwrap();
        let mut g = File::open(&path).unwrap();
        assert!(!g.load_undo(&store));
        assert_eq!(g.history.outline().len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
