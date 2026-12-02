//! Replace in Project: Find in Project's matches, all replaced at once. Open files change
//! in their tabs (one undo step, left unsaved to review); the rest are written to disk.

use std::path::{Path, PathBuf};

use crate::app::App;
use crate::palette::{Mode, Palette};

/// Where `query` occurs in `text`, as byte ranges, without overlaps. A query without
/// capitals ignores case, as Find in Project does.
pub fn find(text: &str, query: &str) -> Vec<(usize, usize)> {
    let ignore_case = !query.chars().any(char::is_uppercase);
    let q: Vec<char> = query.chars().collect();
    if q.is_empty() {
        return Vec::new();
    }
    let same = |a: char, b: char| if ignore_case { a == b || a.to_lowercase().eq(b.to_lowercase()) } else { a == b };
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + q.len() <= chars.len() {
        if (0..q.len()).all(|k| same(chars[i + k].1, q[k])) {
            let start = chars[i].0;
            let end = chars.get(i + q.len()).map_or(text.len(), |c| c.0);
            out.push((start, end));
            i += q.len();
        } else {
            i += 1;
        }
    }
    out
}

/// `text` with every match of `query` replaced, and how many there were.
pub fn replace_all(text: &str, query: &str, with: &str) -> (String, usize) {
    let found = find(text, query);
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for &(s, e) in &found {
        out.push_str(&text[last..s]);
        out.push_str(with);
        last = e;
    }
    out.push_str(&text[last..]);
    (out, found.len())
}

/// The project's text files that contain `query`, with their match counts.
fn files_with(root: &Path, query: &str) -> Vec<(PathBuf, usize)> {
    let walker = ignore::WalkBuilder::new(root).hidden(false).require_git(false).filter_entry(|e| e.file_name() != ".git").build();
    let mut out = Vec::new();
    for entry in walker.flatten() {
        if !entry.file_type().is_some_and(|t| t.is_file()) || entry.metadata().is_ok_and(|m| m.len() > 2_000_000) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(entry.path()) else { continue };
        let n = find(&text, query).len();
        if n > 0 {
            out.push((entry.into_path(), n));
        }
    }
    out
}

impl App {
    /// ⌘⇧H: Find in Project whose Enter goes on to the replacement.
    pub fn replace_in_project(&mut self) {
        self.replacing_project = true;
        self.open_palette(Mode::Search);
    }

    /// From the search to the replacement text; the matches stay listed.
    pub fn project_replace_prompt(&mut self) {
        let Some(mut p) = self.palette.take() else { return };
        if self.search_query.chars().count() < 2 {
            self.palette = Some(p);
            return;
        }
        p.mode = Mode::ProjectReplace;
        p.input = self.project_replace_text.clone();
        p.cursor_to_end();
        p.filter();
        self.project_replace_armed = None;
        self.palette = Some(p);
    }

    /// Enter in the replacement: the first time it says what would change; the second
    /// (with the same text) replaces.
    pub fn project_replace_accept(&mut self) {
        let Some(p) = self.palette.as_ref() else { return };
        let with = p.input.clone();
        let query = self.search_query.clone();
        let files = files_with(&self.root, &query);
        let total: usize = files.iter().map(|f| f.1).sum();
        if files.is_empty() {
            self.message = Some(format!("No matches of \"{query}\" left"));
            return;
        }
        if self.project_replace_armed.as_deref() != Some(with.as_str()) {
            self.project_replace_armed = Some(with.clone());
            let f = if files.len() == 1 { "1 file".to_string() } else { format!("{} files", files.len()) };
            self.message = Some(format!("Replace {total} matches of \"{query}\" in {f} with \"{with}\"? Enter again"));
            return;
        }
        self.palette = None;
        self.project_replace_armed = None;
        self.project_replace_text = with.clone();
        let (mut replaced, mut open, mut failed) = (0, 0, Vec::new());
        for (path, _) in files {
            let canon = std::fs::canonicalize(&path).unwrap_or(path.clone());
            if let Some(e) = self.tabs.iter_mut().find(|e| e.file.path.as_deref() == Some(canon.as_path())) {
                // In the tab: one undo step, from the last match back so offsets hold.
                let text = e.file.text.to_string();
                let found = find(&text, &query);
                e.begin_group();
                for &(s, end) in found.iter().rev() {
                    let (cs, ce) = (e.file.text.byte_to_char(s), e.file.text.byte_to_char(end));
                    e.replace_range(cs, ce, &with);
                }
                e.end_group();
                replaced += found.len();
                open += 1;
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let (new, n) = replace_all(&text, &query, &with);
            match std::fs::write(&path, new) {
                Ok(()) => replaced += n,
                Err(e) => failed.push(format!("{}: {e}", self.relative(&path))),
            }
        }
        let mut msg = format!("Replaced {replaced} matches of \"{query}\"");
        if open > 0 {
            msg.push_str(&format!("; {open} open file{} changed, not saved yet", if open == 1 { "" } else { "s" }));
        }
        if !failed.is_empty() {
            msg.push_str(&format!("; failed: {}", failed.join(", ")));
        }
        self.message = Some(msg);
        // Files on disk changed: the Explorer's Git colors and open clean tabs follow.
        self.disk_checked = std::time::Instant::now() - std::time::Duration::from_secs(10);
        self.git.saved();
    }
}

impl Palette {
    pub fn cursor_to_end(&mut self) {
        self.cursor = self.input.chars().count();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_and_replaces_like_find_in_project() {
        assert_eq!(find("Foo foo FOO", "foo"), vec![(0, 3), (4, 7), (8, 11)]);
        assert_eq!(find("Foo foo FOO", "Foo"), vec![(0, 3)]);
        assert_eq!(find("ééé", "éé"), vec![(0, 4)]);
        assert_eq!(replace_all("let a = old(old);", "old", "new"), ("let a = new(new);".to_string(), 2));
        assert_eq!(replace_all("aaaa", "aa", "b"), ("bb".to_string(), 2));
    }
}
