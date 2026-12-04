//! The Explorer: the project's folders and files on the left.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub struct Row {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub dir: bool,
}

pub struct Explorer {
    pub root: PathBuf,
    expanded: HashSet<PathBuf>,
    pub rows: Vec<Row>,
    pub selected: usize,
    pub scroll: usize,
    /// The folders shown, the root and the open ones: what the file watcher watches.
    pub shown: HashSet<PathBuf>,
    /// The selected row and view height `reveal_selected` last kept in view. Until either
    /// changes the view is left where the mouse wheel put it.
    revealed: Option<(usize, usize)>,
}

/// Names never worth showing.
fn hidden(name: &str) -> bool {
    matches!(name, ".git" | ".DS_Store")
}

impl Explorer {
    pub fn new(root: PathBuf) -> Explorer {
        let mut e = Explorer { root, expanded: HashSet::new(), rows: Vec::new(), selected: 0, scroll: 0, shown: HashSet::new(), revealed: None };
        e.refresh();
        e
    }

    /// Reads the folders again, keeping which ones are open and the selected row.
    pub fn refresh(&mut self) {
        let selected = self.rows.get(self.selected).map(|r| r.path.clone());
        self.rows.clear();
        self.shown.clear();
        let root = self.root.clone();
        self.add_children(&root, 0);
        if let Some(path) = selected
            && let Some(i) = self.rows.iter().position(|r| r.path == path)
        {
            self.selected = i;
        }
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
    }

    fn add_children(&mut self, dir: &Path, depth: usize) {
        self.shown.insert(dir.to_path_buf());
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        let mut items: Vec<(bool, String, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                if hidden(&name) {
                    return None;
                }
                let path = e.path();
                Some((path.is_dir(), name, path))
            })
            .collect();
        items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));
        for (dir, name, path) in items {
            let open = dir && self.expanded.contains(&path);
            self.rows.push(Row { path: path.clone(), name, depth, dir });
            if open {
                self.add_children(&path, depth + 1);
            }
        }
    }

    pub fn is_open(&self, path: &Path) -> bool {
        self.expanded.contains(path)
    }

    pub fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    pub fn down(&mut self) {
        if self.selected + 1 < self.rows.len() {
            self.selected += 1;
        }
    }

    /// Opens or closes the folder on row `i`.
    pub fn toggle(&mut self, i: usize) {
        let Some(row) = self.rows.get(i) else { return };
        if !row.dir {
            return;
        }
        let path = row.path.clone();
        if !self.expanded.remove(&path) {
            self.expanded.insert(path);
        }
        self.selected = i;
        self.refresh();
    }

    /// Left: closes the folder, or goes to the folder above.
    pub fn collapse(&mut self) {
        let Some(row) = self.rows.get(self.selected) else { return };
        if row.dir && self.expanded.contains(&row.path) {
            self.toggle(self.selected);
        } else if let Some(parent) = row.path.parent()
            && let Some(i) = self.rows.iter().position(|r| r.path == parent)
        {
            self.selected = i;
        }
    }

    /// Right: opens the folder.
    pub fn expand(&mut self) {
        if let Some(row) = self.rows.get(self.selected)
            && row.dir
            && !self.expanded.contains(&row.path)
        {
            self.toggle(self.selected);
        }
    }

    /// Opens the folders above `path` and selects it.
    pub fn reveal(&mut self, path: &Path) {
        let Ok(rel) = path.strip_prefix(&self.root) else { return };
        let mut dir = self.root.clone();
        let parts: Vec<_> = rel.components().collect();
        for part in parts.iter().take(parts.len().saturating_sub(1)) {
            dir.push(part);
            self.expanded.insert(dir.clone());
        }
        self.refresh();
        if let Some(i) = self.rows.iter().position(|r| r.path == path) {
            self.selected = i;
        }
    }

    /// Keeps the selected row inside a view of `height` rows, when the selection moved (or
    /// the view changed size) since the last call: a wheel scroll away from it stays.
    pub fn reveal_selected(&mut self, height: usize) {
        if self.revealed == Some((self.selected, height)) {
            return;
        }
        self.revealed = Some((self.selected, height));
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if height > 0 && self.selected >= self.scroll + height {
            self.scroll = self.selected + 1 - height;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shown_folders_are_the_root_and_the_open_ones() {
        let dir = std::env::temp_dir().join(format!("codeos-explorer-shown-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src/deep")).unwrap();
        let mut e = Explorer::new(dir.clone());
        assert_eq!(e.shown, [dir.clone()].into());
        let src = e.rows.iter().position(|r| r.name == "src").unwrap();
        e.toggle(src);
        assert_eq!(e.shown, [dir.clone(), dir.join("src")].into());
        e.toggle(src);
        assert_eq!(e.shown, [dir.clone()].into());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn folders_first_and_reveal_opens_parents() {
        let dir = std::env::temp_dir().join(format!("codeos-explorer-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src/deep")).unwrap();
        std::fs::write(dir.join("a.txt"), "").unwrap();
        std::fs::write(dir.join("src/deep/x.rs"), "").unwrap();
        let mut e = Explorer::new(dir.clone());
        let names: Vec<_> = e.rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["src", "a.txt"]);
        e.reveal(&dir.join("src/deep/x.rs"));
        assert_eq!(e.rows[e.selected].name, "x.rs");
        assert_eq!(e.rows[e.selected].depth, 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
