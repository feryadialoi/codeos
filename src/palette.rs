//! The Command Palette and the other one-line prompts that share it: Go to File, Go to Line,
//! Find and Save As.

use std::path::{Path, PathBuf};

use crate::keymap::Action;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Commands,
    Files,
    Symbols,
    Line,
    Find,
    SaveAs,
    Rename,
    References,
    Problems,
    CodeActions,
    /// Replace's second step: the replacement for the Find query.
    Replace,
    /// Find in Project: text search across the project's files.
    Search,
    NewPath,
    RenamePath,
    /// The commit message, from Source Control.
    Commit,
    /// Replace in Project's second step: the replacement, Find in Project's matches listed.
    ProjectReplace,
    /// Preferences: Settings; Enter changes the selected one.
    Settings,
}

impl Mode {
    pub fn title(self) -> &'static str {
        match self {
            Mode::Commands => "Command Palette",
            Mode::Files => "Go to File",
            Mode::Symbols => "Go to Symbol",
            Mode::Line => "Go to Line",
            Mode::Find => "Find",
            Mode::SaveAs => "Save As",
            Mode::Rename => "Rename Symbol",
            Mode::References => "References",
            Mode::Problems => "Problems",
            Mode::CodeActions => "Refactor / Quick Fix",
            Mode::Replace => "Replace",
            Mode::Search => "Find in Project",
            Mode::NewPath => "New File or Folder",
            Mode::RenamePath => "Rename / Move",
            Mode::Commit => "Commit",
            Mode::ProjectReplace => "Replace in Project",
            Mode::Settings => "Settings",
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Mode::Commands => "Type a command",
            Mode::Files => "Search files by name   (@ symbols, : line)",
            Mode::Symbols => "Search symbols in this file",
            Mode::Line => "Line number, or line:column   (or q, w, wq, q!, qa, s/old/new/g, %s/...)",
            Mode::Find => "Find in file",
            Mode::SaveAs => "Path of the new file",
            Mode::Rename => "New name",
            Mode::References => "Filter references",
            Mode::Problems => "Filter problems",
            Mode::CodeActions => "Filter actions",
            Mode::Replace => "Replace with",
            Mode::Search => "Search text in every file",
            Mode::NewPath => "Path of the new file; end with / for a folder",
            Mode::RenamePath => "New path",
            Mode::Commit => "Commit message (Enter commits the staged files)",
            Mode::ProjectReplace => "Replace with (Enter shows the count, Enter again replaces)",
            Mode::Settings => "Filter settings   (Enter changes one, saved to config.toml)",
        }
    }

    /// What the input starts with in this mode, as in VS Code's ⌘P (@ and :).
    pub fn prefix(self) -> Option<char> {
        match self {
            Mode::Symbols => Some('@'),
            Mode::Line => Some(':'),
            _ => None,
        }
    }

    /// Whether the mode lists items to pick from.
    pub fn has_list(self) -> bool {
        matches!(
            self,
            Mode::Commands
                | Mode::Files
                | Mode::Symbols
                | Mode::References
                | Mode::Problems
                | Mode::CodeActions
                | Mode::Search
                | Mode::ProjectReplace
                | Mode::Settings
        )
    }
}

pub enum Target {
    Action(Action),
    File(PathBuf),
    /// A place in the current file, as a character index.
    Position(usize),
    /// A place in any file, as an LSP position, and whether it counts UTF-8 bytes.
    Location(PathBuf, serde_json::Value, bool),
    /// One of the code actions the server offered, by index.
    CodeAction(usize),
    /// A setting, by its config.toml key.
    Setting(&'static str),
    /// A file's heading over its matches in Find in Project; not something to choose.
    Group(PathBuf),
}

pub struct Item {
    pub label: String,
    pub detail: String,
    pub target: Target,
}

pub struct Match {
    pub item: usize,
    /// Character positions of `label` that matched, to draw them bold.
    pub hits: Vec<usize>,
}

pub struct Palette {
    pub mode: Mode,
    pub input: String,
    /// Cursor in `input`, in characters.
    pub cursor: usize,
    pub items: Vec<Item>,
    pub matches: Vec<Match>,
    pub selected: usize,
    pub scroll: usize,
}

impl Palette {
    pub fn new(mode: Mode, items: Vec<Item>, input: String) -> Palette {
        let cursor = input.chars().count();
        let mut p = Palette { mode, input, cursor, items, matches: Vec::new(), selected: 0, scroll: 0 };
        p.filter();
        p
    }

    pub fn filter(&mut self) {
        self.selected = 0;
        self.scroll = 0;
        if !self.mode.has_list() {
            self.matches.clear();
            return;
        }
        // The replacement's input does not filter the matches it will replace.
        if self.mode == Mode::ProjectReplace {
            self.matches = (0..self.items.len()).map(|i| Match { item: i, hits: Vec::new() }).collect();
            self.skip_group();
            return;
        }
        // Search results already match; mark where the text is in each line.
        if self.mode == Mode::Search {
            let needle = self.input.to_lowercase();
            self.matches = (0..self.items.len())
                .map(|i| {
                    let label = self.items[i].label.to_lowercase();
                    let hits = label
                        .find(&needle)
                        .map(|b| {
                            let start = label[..b].chars().count();
                            (start..start + needle.chars().count()).collect()
                        })
                        .unwrap_or_default();
                    Match { item: i, hits }
                })
                .collect();
            self.skip_group();
            return;
        }
        let query = match self.mode.prefix() {
            Some(p) => self.input.strip_prefix(p).unwrap_or(&self.input),
            None => &self.input,
        };
        let mut scored: Vec<(i32, Match)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                let (score, hits) = fuzzy(query, &item.label)?;
                Some((score, Match { item: i, hits }))
            })
            .collect();
        // Stable sort: equal scores keep the items' own order.
        scored.sort_by_key(|s| std::cmp::Reverse(s.0));
        self.matches = scored.into_iter().map(|(_, m)| m).collect();
    }

    pub fn selected_item(&self) -> Option<&Item> {
        self.matches.get(self.selected).map(|m| &self.items[m.item])
    }

    /// Whether the row at `i` is a file heading, which the selection steps over.
    fn is_group(&self, i: usize) -> bool {
        self.matches.get(i).is_some_and(|m| matches!(self.items[m.item].target, Target::Group(_)))
    }

    pub fn up(&mut self) {
        let mut i = self.selected;
        while i > 0 {
            i -= 1;
            if !self.is_group(i) {
                self.selected = i;
                break;
            }
        }
        // At the top the heading above stays in view.
        if self.selected > 0 && self.is_group(self.selected - 1) && self.scroll >= self.selected {
            self.scroll = self.selected - 1;
        }
    }

    pub fn down(&mut self) {
        let mut i = self.selected;
        while i + 1 < self.matches.len() {
            i += 1;
            if !self.is_group(i) {
                self.selected = i;
                break;
            }
        }
    }

    /// Moves the selection off a heading onto the first row after it.
    pub fn skip_group(&mut self) {
        if self.is_group(self.selected) {
            self.down();
        }
    }

    pub fn reveal_selected(&mut self, height: usize) {
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if height > 0 && self.selected >= self.scroll + height {
            self.scroll = self.selected + 1 - height;
        }
    }

    // ---- input line -------------------------------------------------------------------

    fn byte(&self, char_pos: usize) -> usize {
        self.input.char_indices().nth(char_pos).map(|(b, _)| b).unwrap_or(self.input.len())
    }

    pub fn insert(&mut self, text: &str) {
        let text: String = text.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        let at = self.byte(self.cursor);
        self.input.insert_str(at, &text);
        self.cursor += text.chars().count();
        self.filter();
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let (a, b) = (self.byte(self.cursor - 1), self.byte(self.cursor));
        self.input.replace_range(a..b, "");
        self.cursor -= 1;
        self.filter();
    }

    pub fn delete_word(&mut self) {
        let chars: Vec<char> = self.input.chars().collect();
        let mut start = self.cursor;
        while start > 0 && chars[start - 1] == ' ' {
            start -= 1;
        }
        while start > 0 && chars[start - 1] != ' ' && chars[start - 1] != '/' {
            start -= 1;
        }
        if start == self.cursor && start > 0 {
            start -= 1;
        }
        let (a, b) = (self.byte(start), self.byte(self.cursor));
        self.input.replace_range(a..b, "");
        self.cursor = start;
        self.filter();
    }

    pub fn left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.input.chars().count());
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.input.chars().count();
    }
}

/// The project's files for Go to File, relative to `root`, honoring .gitignore.
pub fn project_files(root: &Path) -> Vec<Item> {
    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .filter_entry(|e| e.file_name() != ".git")
        .build();
    let mut items = Vec::new();
    for entry in walker.flatten() {
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let path = entry.into_path();
        let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().into_owned();
        let detail = Path::new(&rel).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        items.push(Item { label: rel, detail, target: Target::File(path) });
        if items.len() >= 50_000 {
            break;
        }
    }
    items.sort_by(|a, b| a.label.len().cmp(&b.label.len()).then_with(|| a.label.cmp(&b.label)));
    items
}

/// Every line in the project's files containing `query` (lowercase queries ignore case),
/// at most `limit`, as items that open the file at the match.
pub fn search_project(root: &Path, query: &str, limit: usize) -> Vec<Item> {
    let ignore_case = !query.chars().any(char::is_uppercase);
    let needle = if ignore_case { query.to_lowercase() } else { query.to_string() };
    let walker = ignore::WalkBuilder::new(root).hidden(false).require_git(false).filter_entry(|e| e.file_name() != ".git").build();
    let mut items = Vec::new();
    for entry in walker.flatten() {
        if !entry.file_type().is_some_and(|t| t.is_file()) || entry.metadata().is_ok_and(|m| m.len() > 2_000_000) {
            continue;
        }
        // Not text: skipped.
        let Ok(text) = std::fs::read_to_string(entry.path()) else { continue };
        let path = entry.into_path();
        let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().into_owned();
        // The file's heading: its name, its folder, and (once counted) how many matches.
        let heading = items.len();
        let (dir, name) = match rel.rfind('/') {
            Some(i) => (rel[..i].to_string(), rel[i + 1..].to_string()),
            None => (String::new(), rel.clone()),
        };
        items.push(Item { label: name, detail: dir, target: Target::Group(path.clone()) });
        for (n, line) in text.lines().enumerate() {
            let hay = if ignore_case { line.to_lowercase() } else { line.to_string() };
            // Lowercasing may change byte offsets; then search the line as it is.
            let found = if hay.len() == line.len() { hay.find(&needle) } else { line.find(query) };
            let Some(byte) = found else { continue };
            let trimmed = line.trim_start();
            let label: String = trimmed.chars().take(160).collect();
            items.push(Item {
                label,
                detail: format!("{}", n + 1),
                target: Target::Location(path.clone(), serde_json::json!({ "line": n, "character": byte }), true),
            });
            if items.len() >= limit {
                break;
            }
        }
        let found = items.len() - heading - 1;
        if found == 0 {
            items.pop();
        } else if let Target::Group(_) = items[heading].target {
            let dir = std::mem::take(&mut items[heading].detail);
            items[heading].detail = format!("{dir}\u{0}{found}");
        }
        if items.len() >= limit {
            break;
        }
    }
    items
}

/// Scores `text` against `query`: every query character must appear in order. Matches at
/// word starts, runs of matches and matches in the file name score higher. Returns the score
/// and the matched character positions.
pub fn fuzzy(query: &str, text: &str) -> Option<(i32, Vec<usize>)> {
    let query: Vec<char> = query.chars().filter(|c| *c != ' ').flat_map(char::to_lowercase).collect();
    if query.is_empty() {
        return Some((0, Vec::new()));
    }
    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = chars.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
    let name_start = chars.iter().rposition(|c| *c == '/').map(|i| i + 1).unwrap_or(0);

    // Try to match the whole query inside the file name first, then anywhere.
    let attempt = |from: usize| -> Option<Vec<usize>> {
        let mut hits = Vec::with_capacity(query.len());
        let mut qi = 0;
        for (i, c) in lower.iter().enumerate().skip(from) {
            if qi < query.len() && *c == query[qi] {
                hits.push(i);
                qi += 1;
            }
        }
        (qi == query.len()).then_some(hits)
    };
    let (hits, in_name) = match attempt(name_start) {
        Some(h) if name_start > 0 => (h, true),
        _ => (attempt(0)?, name_start == 0),
    };

    let mut score = 0;
    for (n, &i) in hits.iter().enumerate() {
        score += 1;
        let prev = if i == 0 { None } else { Some(chars[i - 1]) };
        let boundary = match prev {
            None => true,
            Some(p) => !p.is_alphanumeric() || (p.is_lowercase() && chars[i].is_uppercase()),
        };
        if boundary {
            score += 6;
        }
        if n > 0 && hits[n - 1] + 1 == i {
            score += 4;
        }
    }
    if in_name {
        score += 10;
        if hits.first() == Some(&name_start) {
            score += 6;
        }
    }
    score -= (chars.len() / 8) as i32;
    Some((score, hits))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_needs_every_character_in_order() {
        assert!(fuzzy("mn", "src/main.rs").is_some());
        assert!(fuzzy("nm", "src/main.rs").is_none());
    }

    #[test]
    fn fuzzy_prefers_file_name_matches() {
        let (a, _) = fuzzy("edit", "src/editor.rs").unwrap();
        let (b, _) = fuzzy("edit", "docs/eds/initial.txt").unwrap();
        assert!(a > b);
    }

    #[test]
    fn fuzzy_hits_point_at_the_name() {
        let (_, hits) = fuzzy("main", "src/main.rs").unwrap();
        assert_eq!(hits, [4, 5, 6, 7]);
    }

    #[test]
    fn input_editing() {
        let mut p = Palette::new(Mode::Line, Vec::new(), String::new());
        p.insert("12:3");
        p.left();
        p.backspace();
        assert_eq!(p.input, "123");
        p.delete_word();
        assert_eq!(p.input, "3");
    }
}
