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
    /// Surround With's templates (src/structural.rs).
    Surround,
    /// Replace's second step: the replacement for the Find query.
    Replace,
    /// Find in Project: text search across the project's files.
    Search,
    NewPath,
    RenamePath,
    /// The commit message, from Source Control.
    Commit,
    /// A comment for the agent on a hunk in Review Agent Work.
    ReviewComment,
    /// An annotation for the agent on the cursor's line or the selected lines (Space N).
    Annotate,
    /// Replace in Project's second step: the replacement, Find in Project's matches listed.
    ProjectReplace,
    /// Preferences: Settings; Enter changes the selected one.
    Settings,
    /// The open editors, to switch between.
    Buffers,
    /// Review Agent Work: other worktrees and unmerged branches.
    Review,
    /// Preferences: Color Theme; moving previews a theme, Enter keeps it.
    Themes,
    /// Show Call Hierarchy: a tree of callers (or callees) of a function (src/calls.rs).
    CallHierarchy { outgoing: bool },
    /// Git: File History: the current file's commits, previewing each one's diff of it.
    GitHistory,
    /// Git: Log: the repository's commits.
    GitLog,
    /// Git: Compare with Branch...: the branch to compare the working tree with.
    GitRefs,
    /// Git: Branches (Space V): switch, create (⌃N) or delete (⌃D).
    Branches,
    /// Git: Worktrees: open, make (⌃N) or delete (⌃D) one (src/worktrees.rs).
    Worktrees,
    /// Git: Stash List: Enter applies, p pops, dd drops.
    Stashes,
    /// Git: Stash Changes: the stash's message.
    StashMessage,
    /// Git: Pull Requests: the repository's open pull requests (src/pr.rs).
    PullRequests,
    /// A comment on a line of a pull request's diff.
    PrComment,
    /// What a review says: comment, approve or request changes.
    PrVerdict,
    /// The review's summary.
    PrReviewBody,
    /// Every file's diagnostics, grouped by file; Tab steps the severity shown: 0 all,
    /// 1 errors, 2 warnings, 3 information and hints.
    Diagnostics { severity: u8 },
    /// Every key with what it does; Enter runs it.
    Keymaps,
    /// The registers and the clipboard; Enter pastes one.
    Registers,
    /// Vim marks in the open files.
    Marks,
    /// Vim's jump list (⌃o ⌃i), newest first.
    Jumps,
    /// The `:` commands run before; Enter runs one again.
    History,
    /// The pinned files (src/pins.rs): J / K reorder, dd removes.
    Pins,
    /// A breadcrumb's siblings: a folder's entries, or the symbols beside one (src/outline.rs).
    Crumbs,
    /// Find: TODO Comments, every TODO, FIXME, NOTE ... in the project (src/todo.rs).
    Todos,
    /// A list of the Tools: tasks, databases, HTTP environments (src/toolbox.rs).
    Tool(crate::toolbox::Picker),
}

impl Mode {
    pub fn title(self) -> &'static str {
        match self {
            Mode::Commands => "All Commands",
            Mode::Files => "Go to File",
            Mode::Symbols => "Go to Symbol",
            Mode::Line => "Go to Line",
            Mode::Find => "Find",
            Mode::SaveAs => "Save As",
            Mode::Rename => "Rename Symbol",
            Mode::References => "References",
            Mode::Problems => "Problems",
            Mode::CodeActions => "Refactor / Quick Fix",
            Mode::Surround => "Surround With",
            Mode::Replace => "Replace",
            Mode::Search => "Find in Project",
            Mode::NewPath => "New File or Folder",
            Mode::RenamePath => "Rename / Move",
            Mode::Commit => "Commit",
            Mode::ReviewComment => "Comment for the agent",
            Mode::Annotate => "Annotation for the agent",
            Mode::ProjectReplace => "Replace in Project",
            Mode::Settings => "Settings",
            Mode::Buffers => "Open Editors",
            Mode::Review => "Review Agent Work",
            Mode::Themes => "Color Theme",
            Mode::CallHierarchy { outgoing: false } => "Call Hierarchy: Incoming Calls (who calls it)",
            Mode::CallHierarchy { outgoing: true } => "Call Hierarchy: Outgoing Calls (what it calls)",
            Mode::GitHistory => "File History",
            Mode::GitLog => "Git Log",
            Mode::GitRefs => "Compare with Branch",
            Mode::Branches => "Branches",
            Mode::Worktrees => "Worktrees",
            Mode::Stashes => "Stash List",
            Mode::StashMessage => "Stash Changes",
            Mode::PullRequests => "Pull Requests",
            Mode::PrComment => "Comment on this line",
            Mode::PrVerdict => "Submit Review",
            Mode::PrReviewBody => "Review Summary",
            Mode::Diagnostics { severity: 1 } => "Workspace Diagnostics: Errors",
            Mode::Diagnostics { severity: 2 } => "Workspace Diagnostics: Warnings",
            Mode::Diagnostics { severity: 3 } => "Workspace Diagnostics: Information and Hints",
            Mode::Diagnostics { .. } => "Workspace Diagnostics",
            Mode::Keymaps => "Keymaps",
            Mode::Registers => "Registers",
            Mode::Marks => "Marks",
            Mode::Jumps => "Jump List",
            Mode::History => "Command History",
            Mode::Pins => "Pinned Files",
            Mode::Crumbs => "Breadcrumbs",
            Mode::Todos => "TODO Comments",
            Mode::Tool(p) => p.title(),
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
            Mode::Surround => "Filter templates",
            Mode::Replace => "Replace with",
            Mode::Search => "Search text in every file",
            Mode::NewPath => "Path of the new file; end with / for a folder",
            Mode::RenamePath => "New path",
            Mode::Commit => "Commit message (Enter commits the staged files)",
            Mode::ReviewComment => "What should change in this hunk (Enter saves it for the agent)",
            Mode::Annotate => "What should the agent do with these lines (Enter saves it for the agent)",
            Mode::ProjectReplace => "Replace with (Enter shows the count, Enter again replaces)",
            Mode::Settings => "Filter settings   (Enter changes one, saved to config.toml)",
            Mode::Buffers => "Switch to an open editor",
            Mode::Review => "Review a worktree or branch",
            Mode::Themes => "Pick a theme: moving shows it, Enter keeps it, Esc goes back",
            Mode::CallHierarchy { .. } => "l/→ expand · h/← collapse · Tab incoming/outgoing · o jump",
            Mode::GitHistory | Mode::GitLog => "Filter commits   (moving shows the diff, Enter opens the whole commit)",
            Mode::GitRefs => "Compare the working tree with a branch",
            Mode::Branches => "Switch branch   (Ctrl+N new branch of the typed name · Ctrl+T worktree of it · Ctrl+D delete)",
            Mode::Worktrees => "Open worktree   (Ctrl+N new of the typed branch · Ctrl+R review · Ctrl+D delete)",
            Mode::Stashes => "Enter apply · p pop · dd drop · j/k move · Esc close",
            Mode::StashMessage => "Stash message (Enter stashes every change, new files too)",
            Mode::PullRequests => "Filter open pull requests",
            Mode::PrComment => "Your comment (Enter keeps it for the review; S sends the review)",
            Mode::PrVerdict => "Comment, approve, or request changes",
            Mode::PrReviewBody => "Summary (Enter sends the review with your comments)",
            Mode::Diagnostics { .. } => "Filter diagnostics   (Tab: all, errors, warnings, info · Ctrl+Q to quickfix)",
            Mode::Keymaps => "Search keys and actions (Enter runs one)",
            Mode::Registers => "Search registers (Enter pastes one)",
            Mode::Marks => "Search marks",
            Mode::Jumps => "Search the jump list",
            Mode::History => "Search : commands (Enter runs one again)",
            Mode::Pins => "J/K move · dd remove",
            Mode::Crumbs => "Go to a file or symbol beside this one",
            Mode::Todos => "Filter   (a kind, fixme todo hack warn perf note test, shows only those)",
            Mode::Tool(p) => p.placeholder(),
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
                | Mode::Surround
                | Mode::Search
                | Mode::ProjectReplace
                | Mode::Settings
                | Mode::Buffers
                | Mode::Review
                | Mode::Themes
                | Mode::CallHierarchy { .. }
                | Mode::GitHistory
                | Mode::GitLog
                | Mode::GitRefs
                | Mode::Branches
                | Mode::Worktrees
                | Mode::Stashes
                | Mode::PullRequests
                | Mode::PrVerdict
                | Mode::Diagnostics { .. }
                | Mode::Keymaps
                | Mode::Registers
                | Mode::Marks
                | Mode::Jumps
                | Mode::History
                | Mode::Pins
                | Mode::Crumbs
                | Mode::Todos
                | Mode::Tool(_)
        )
    }

    /// Whether the list can draw a preview of the selected item's file beside it.
    pub fn has_preview(self) -> bool {
        matches!(self, Mode::Files | Mode::Buffers | Mode::Search | Mode::Symbols | Mode::References | Mode::Problems | Mode::CallHierarchy { .. } | Mode::Diagnostics { .. } | Mode::Marks | Mode::Jumps | Mode::Pins | Mode::Crumbs | Mode::Todos)
            || self.git_preview()
    }

    /// Whether the preview is a git diff (src/gitview.rs) rather than a file.
    pub fn git_preview(self) -> bool {
        matches!(self, Mode::GitHistory | Mode::GitLog | Mode::GitRefs | Mode::Branches | Mode::Worktrees | Mode::Stashes)
    }

    /// Whether Esc can leave the input for the picker's Normal mode (vim mode on).
    pub fn has_normal(self) -> bool {
        self.has_list() && self != Mode::ProjectReplace
    }
}

#[derive(Clone)]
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
    /// An open editor, by its tab index, with its file when it has one.
    Tab(usize, Option<PathBuf>),
    /// A worktree or branch to review, by its index in `App.review_sources`.
    Review(usize),
    /// A color theme by its config.toml name (or "auto").
    Theme(&'static str),
    /// A row of a git picker, by its index in `App.gitv.entries` (src/gitview.rs).
    Git(usize),
    /// A register to paste, by its name (`+` the clipboard).
    Register(char),
    /// A `:` command to run again.
    Ex(String),
    /// A folder whose entries to list next (the breadcrumbs' picker).
    Folder(PathBuf),
    /// An item of a Tools list: a task, connection, table or environment, by name.
    Tool(String),
    /// A Surround With template, by its index (src/structural.rs).
    Surround(usize),
}

#[derive(Clone)]
pub struct Item {
    pub label: String,
    pub detail: String,
    pub target: Target,
}

#[derive(Clone)]
pub struct Match {
    pub item: usize,
    /// Character positions of `label` that matched, to draw them bold.
    pub hits: Vec<usize>,
}

#[derive(Clone)]
pub struct Palette {
    pub mode: Mode,
    pub input: String,
    /// Cursor in `input`, in characters.
    pub cursor: usize,
    pub items: Vec<Item>,
    pub matches: Vec<Match>,
    pub selected: usize,
    pub scroll: usize,
    /// Telescope-style Normal mode: the input stops taking letters and j/k move.
    pub normal: bool,
    /// A `g` waiting for the second `g` in Normal mode.
    pub pending_g: bool,
}

impl Palette {
    pub fn new(mode: Mode, items: Vec<Item>, input: String) -> Palette {
        let cursor = input.chars().count();
        let mut p = Palette { mode, input, cursor, items, matches: Vec::new(), selected: 0, scroll: 0, normal: false, pending_g: false };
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
        // Diagnostics keep their order under their file's heading, shown while any match.
        if let Mode::Diagnostics { .. } = self.mode {
            let mut group = None;
            let mut out = Vec::new();
            for (i, item) in self.items.iter().enumerate() {
                if let Target::Group(_) = item.target {
                    group = Some(i);
                } else if let Some((_, hits)) = fuzzy(query, &item.label) {
                    if let Some(g) = group.take() {
                        out.push(Match { item: g, hits: Vec::new() });
                    }
                    out.push(Match { item: i, hits });
                }
            }
            self.matches = out;
            self.skip_group();
            return;
        }
        // TODO comments: a kind's name keeps only that kind; the rest of the input matches.
        if self.mode == Mode::Todos {
            let (kinds, rest) = crate::todo::split_filter(query);
            let mut scored: Vec<(i32, Match)> = self
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| kinds.is_empty() || kinds.iter().any(|k| item.label.starts_with(k)))
                .filter_map(|(i, item)| fuzzy(&rest, &item.label).map(|(score, hits)| (score, Match { item: i, hits })))
                .collect();
            scored.sort_by_key(|s| std::cmp::Reverse(s.0));
            self.matches = scored.into_iter().map(|(_, m)| m).collect();
            return;
        }
        // A tree keeps its order: the filter only hides rows.
        if let Mode::CallHierarchy { .. } = self.mode {
            self.matches = (0..self.items.len()).filter_map(|i| fuzzy(query, &self.items[i].label).map(|(_, hits)| Match { item: i, hits })).collect();
            return;
        }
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

    pub fn top(&mut self) {
        self.selected = 0;
        self.scroll = 0;
        self.skip_group();
    }

    pub fn bottom(&mut self) {
        self.selected = self.matches.len().saturating_sub(1);
        if self.is_group(self.selected) {
            self.up();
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

/// The first line and the marked row of a preview `height` rows tall over `total` lines,
/// with `target` (0-based) centered where the file is long enough. No target shows the top.
pub fn preview_window(total: usize, target: Option<usize>, height: usize) -> (usize, Option<usize>) {
    if total == 0 || height == 0 {
        return (0, None);
    }
    let Some(t) = target else { return (0, None) };
    let t = t.min(total - 1);
    let first = t.saturating_sub(height / 2).min(total.saturating_sub(height));
    (first, Some(t - first))
}

/// The file an item points at and the line to show, 0-based. `current` is the path of the
/// editor Go to Symbol lists, and `line_of` turns its character indexes into lines.
pub fn preview_target(item: &Item, current: Option<&Path>, line_of: impl Fn(usize) -> usize) -> Option<(PathBuf, Option<usize>)> {
    match &item.target {
        Target::File(p) | Target::Group(p) => Some((p.clone(), None)),
        Target::Tab(_, p) => p.clone().map(|p| (p, None)),
        Target::Location(p, at, _) => Some((p.clone(), at.get("line").and_then(|l| l.as_u64()).map(|l| l as usize))),
        Target::Position(pos) => current.map(|p| (p.to_path_buf(), Some(line_of(*pos)))),
        _ => None,
    }
}

/// A file read for the preview pane, kept until the path or the file's mtime changes.
pub struct Preview {
    pub lines: Vec<String>,
    /// Highlighted once per load, filled by the drawing code.
    pub styled: Vec<ratatui::text::Line<'static>>,
}

#[derive(Default)]
pub struct PreviewCache {
    path: Option<PathBuf>,
    mtime: Option<std::time::SystemTime>,
    /// None: nothing to show ("No preview").
    content: Option<Preview>,
}

impl PreviewCache {
    /// The preview of `path`, read only when it is not the cached file or has changed.
    pub fn get(&mut self, path: &Path, style: impl FnOnce(&[String]) -> Vec<ratatui::text::Line<'static>>) -> Option<&Preview> {
        let meta = std::fs::metadata(path).ok();
        let mtime = meta.as_ref().and_then(|m| m.modified().ok());
        if self.path.as_deref() != Some(path) || self.mtime != mtime {
            self.path = Some(path.to_path_buf());
            self.mtime = mtime;
            if crate::pictures::is_image(path) {
                let about = crate::pictures::describe(path);
                self.content = Some(Preview { styled: vec![about.clone().into()], lines: vec![about] });
                return self.content.as_ref();
            }
            self.content = meta
                .filter(|m| m.is_file() && m.len() <= 1_000_000)
                .and_then(|_| std::fs::read(path).ok())
                .and_then(|b| String::from_utf8(b).ok())
                .map(|t| {
                    let lines: Vec<String> = t.lines().map(|l| l.replace('\t', "    ")).collect();
                    let styled = style(&lines);
                    Preview { lines, styled }
                });
        }
        self.content.as_ref()
    }
}

/// The project's files under `root` (at most 50,000), honoring .gitignore: the list Go to
/// File shows and `codeos problems` checks.
pub fn project_paths(root: &Path) -> Vec<PathBuf> {
    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .filter_entry(|e| e.file_name() != ".git")
        .build();
    let mut paths = Vec::new();
    for entry in walker.flatten() {
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        paths.push(entry.into_path());
        if paths.len() >= 50_000 {
            break;
        }
    }
    paths
}

/// The project's files for Go to File, relative to `root`, honoring .gitignore.
pub fn project_files(root: &Path) -> Vec<Item> {
    let mut items: Vec<Item> = project_paths(root)
        .into_iter()
        .map(|path| {
            let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().into_owned();
            let detail = Path::new(&rel).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            Item { label: rel, detail, target: Target::File(path) }
        })
        .collect();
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
    fn preview_window_centers_and_clamps() {
        // No target: the top, nothing marked.
        assert_eq!(preview_window(100, None, 20), (0, None));
        // Centered in the middle of a long file.
        assert_eq!(preview_window(100, Some(50), 20), (40, Some(10)));
        // Near the top the window stays at line 0.
        assert_eq!(preview_window(100, Some(3), 20), (0, Some(3)));
        // Near the end it stops so the window stays full.
        assert_eq!(preview_window(100, Some(98), 20), (80, Some(18)));
        // A target past the end is clamped to the last line.
        assert_eq!(preview_window(100, Some(500), 20), (80, Some(19)));
        // A file shorter than the window starts at 0.
        assert_eq!(preview_window(5, Some(4), 20), (0, Some(4)));
        // Nothing to show.
        assert_eq!(preview_window(0, Some(1), 20), (0, None));
        assert_eq!(preview_window(10, Some(1), 0), (0, None));
    }

    #[test]
    fn preview_target_reads_the_line_of_each_item() {
        let loc = Item { label: String::new(), detail: String::new(), target: Target::Location("a.rs".into(), serde_json::json!({ "line": 7 }), true) };
        assert_eq!(preview_target(&loc, None, |_| 0), Some(("a.rs".into(), Some(7))));
        let file = Item { label: String::new(), detail: String::new(), target: Target::File("b.rs".into()) };
        assert_eq!(preview_target(&file, None, |_| 0), Some(("b.rs".into(), None)));
        let pos = Item { label: String::new(), detail: String::new(), target: Target::Position(30) };
        assert_eq!(preview_target(&pos, Some(Path::new("c.rs")), |p| p / 10), Some(("c.rs".into(), Some(3))));
        assert_eq!(preview_target(&pos, None, |p| p), None);
    }

    #[test]
    fn preview_cache_skips_binary_and_big_files() {
        let dir = std::env::temp_dir().join(format!("codeos-preview-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = dir.join("a.txt");
        std::fs::write(&text, "one\ntwo\n").unwrap();
        let bin = dir.join("b.bin");
        std::fs::write(&bin, [0xff, 0xfe, 0x00]).unwrap();
        let big = dir.join("c.txt");
        std::fs::write(&big, vec![b'a'; 1_000_001]).unwrap();
        let mut cache = PreviewCache::default();
        assert_eq!(cache.get(&text, |_| Vec::new()).map(|p| p.lines.len()), Some(2));
        assert!(cache.get(&bin, |_| Vec::new()).is_none());
        assert!(cache.get(&big, |_| Vec::new()).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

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
