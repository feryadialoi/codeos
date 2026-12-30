//! Source Control: the sidebar view of what changed (Staged and Changes), diffs in a tab,
//! stage and unstage, and commit. Everything goes through the git command.

use std::path::{Path, PathBuf};
use std::process::Command;

use ropey::Rope;

use crate::app::{App, Focus};
use crate::editor::Editor;
use crate::file::File;
use crate::palette::{Mode, Palette};

/// One row of the view: a section title, a folder (tree view) or a file in it.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Header { staged: bool, count: usize },
    /// MERGE CHANGES: files with conflicts, above the others.
    Merge { count: usize },
    /// A folder of changed files: its path, the name shown (`src/git` when `src` holds only
    /// `git`), how deep it sits, and whether its files are shown.
    Folder { dir: String, name: String, staged: bool, depth: usize, open: bool },
    /// A changed file; `depth` is its folder's depth in the tree view (0 in the list).
    File { rel: String, staged: bool, status: char, depth: usize },
}

/// The list's rows as a tree: in each section, folders first, then files, by name; a folder
/// holding only one folder shares its row; the folders in `closed` (staged, path) hide their
/// files.
pub fn tree(list: &[Row], closed: &std::collections::HashSet<(bool, String)>) -> Vec<Row> {
    #[derive(Default)]
    struct Node {
        dirs: std::collections::BTreeMap<String, Node>,
        files: Vec<Row>,
    }
    fn emit(node: &Node, prefix: &str, depth: usize, staged: bool, closed: &std::collections::HashSet<(bool, String)>, out: &mut Vec<Row>) {
        for (name, child) in &node.dirs {
            // Folders holding only one folder: one row, `a/b`.
            let (mut name, mut child) = (name.clone(), child);
            while child.files.is_empty() && child.dirs.len() == 1 {
                let (n, c) = child.dirs.iter().next().unwrap();
                name = format!("{name}/{n}");
                child = c;
            }
            let dir = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            let open = !closed.contains(&(staged, dir.clone()));
            out.push(Row::Folder { dir: dir.clone(), name, staged, depth, open });
            if open {
                emit(child, &dir, depth + 1, staged, closed, out);
            }
        }
        for f in &node.files {
            if let Row::File { rel, staged, status, .. } = f {
                out.push(Row::File { rel: rel.clone(), staged: *staged, status: *status, depth });
            }
        }
    }
    let mut out = Vec::new();
    let mut section: Vec<Row> = Vec::new();
    let flush = |section: &mut Vec<Row>, out: &mut Vec<Row>| {
        let mut root = Node::default();
        let mut staged = false;
        for f in section.drain(..) {
            let Row::File { rel, staged: s, .. } = &f else { continue };
            staged = *s;
            let parts: Vec<&str> = rel.split('/').collect();
            let mut node = &mut root;
            for p in &parts[..parts.len() - 1] {
                node = node.dirs.entry(p.to_string()).or_default();
            }
            node.files.push(f.clone());
        }
        sort_files(&mut root);
        emit(&root, "", 0, staged, closed, out);
    };
    fn sort_files(node: &mut Node) {
        node.files.sort_by(|a, b| match (a, b) {
            (Row::File { rel: x, .. }, Row::File { rel: y, .. }) => x.rsplit('/').next().cmp(&y.rsplit('/').next()),
            _ => std::cmp::Ordering::Equal,
        });
        for child in node.dirs.values_mut() {
            sort_files(child);
        }
    }
    for row in list {
        match row {
            Row::File { .. } => section.push(row.clone()),
            _ => {
                flush(&mut section, &mut out);
                out.push(row.clone());
            }
        }
    }
    flush(&mut section, &mut out);
    out
}

#[derive(Default)]
pub struct Scm {
    /// The selected row and height the view last followed (`ui::follow`).
    pub shown: Option<(usize, usize)>,
    pub rows: Vec<Row>,
    /// The rows as a list, from git; `rows` is them as a tree unless `list` is set.
    pub flat: Vec<Row>,
    /// Source Control: View as Tree or List: true shows the list.
    pub list: bool,
    /// Closed folders of the tree: (staged, path).
    pub closed: std::collections::HashSet<(bool, String)>,
    pub selected: usize,
    pub scroll: usize,
    /// Commits ahead of and behind the upstream branch; None without one.
    pub ahead_behind: Option<(usize, usize)>,
    /// A push or pull running in the background: what it is, and its result to come.
    pub job: Option<(&'static str, std::sync::mpsc::Receiver<Result<String, String>>)>,
}

/// A git command for the network: never prompts (a prompt would draw over the editor).
fn network_git(dir: &Path, args: &[String]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args).env("GIT_TERMINAL_PROMPT", "0").stdin(std::process::Stdio::null());
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    let out = cmd.output().map_err(|e| e.to_string())?;
    let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
    if out.status.success() {
        // Push reports on stderr.
        let all = format!("{}\n{}", text(&out.stdout), text(&out.stderr));
        Ok(all.trim().to_string())
    } else {
        let err = text(&out.stderr);
        Err(err.lines().rfind(|l| !l.trim().is_empty() && !l.starts_with("hint:")).unwrap_or("git failed").to_string())
    }
}

/// Runs git in `dir`: its output, or its error text.
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let err = if err.is_empty() { String::from_utf8_lossy(&out.stdout).trim().to_string() } else { err };
        Err(err.lines().last().unwrap_or("git failed").to_string())
    }
}

/// The rows for `git status --porcelain=v1 -z` output: staged files, then the rest.
pub fn rows(status: &[u8]) -> Vec<Row> {
    let mut merge = Vec::new();
    let mut staged = Vec::new();
    let mut changes = Vec::new();
    let mut parts = status.split(|b| *b == 0).filter(|p| p.len() > 3);
    while let Some(entry) = parts.next() {
        let (x, y) = (entry[0] as char, entry[1] as char);
        let rel = String::from_utf8_lossy(&entry[3..]).into_owned();
        if x == 'R' || x == 'C' {
            parts.next();
        }
        if x == '?' {
            changes.push(Row::File { rel, staged: false, status: 'U', depth: 0 });
            continue;
        }
        // Unmerged: both sides changed it (UU, AA, DD, AU, UA, DU, UD).
        if x == 'U' || y == 'U' || (x == 'A' && y == 'A') || (x == 'D' && y == 'D') {
            merge.push(Row::File { rel, staged: false, status: '!', depth: 0 });
            continue;
        }
        if x != ' ' {
            staged.push(Row::File { rel: rel.clone(), staged: true, status: x, depth: 0 });
        }
        if y != ' ' {
            changes.push(Row::File { rel, staged: false, status: y, depth: 0 });
        }
    }
    let mut out = Vec::new();
    if !merge.is_empty() {
        out.push(Row::Merge { count: merge.len() });
        out.extend(merge);
    }
    if !staged.is_empty() {
        out.push(Row::Header { staged: true, count: staged.len() });
        out.extend(staged);
    }
    out.push(Row::Header { staged: false, count: changes.len() });
    out.extend(changes);
    out
}

impl Scm {
    pub fn selected_file(&self) -> Option<(&str, bool, char)> {
        match self.rows.get(self.selected)? {
            Row::File { rel, staged, status, .. } => Some((rel, *staged, *status)),
            Row::Header { .. } | Row::Merge { .. } | Row::Folder { .. } => None,
        }
    }

    /// The selected folder of the tree: its path, whether it is under Staged, whether open.
    pub fn selected_folder(&self) -> Option<(&str, bool, bool)> {
        match self.rows.get(self.selected)? {
            Row::Folder { dir, staged, open, .. } => Some((dir, *staged, *open)),
            _ => None,
        }
    }

    /// The rows again from `flat`: as a tree, or the list.
    pub fn rebuild(&mut self) {
        self.rows = if self.list { self.flat.clone() } else { tree(&self.flat, &self.closed) };
    }

    /// Opens or closes a folder of the tree, keeping it selected.
    pub fn set_open(&mut self, dir: &str, staged: bool, open: bool) {
        let key = (staged, dir.to_string());
        if open {
            self.closed.remove(&key);
        } else {
            self.closed.insert(key);
        }
        self.rebuild();
        if let Some(i) = self.rows.iter().position(|r| matches!(r, Row::Folder { dir: d, staged: s, .. } if d == dir && *s == staged)) {
            self.selected = i;
        }
    }

    /// The folder row above the selected file in the tree (its parent).
    pub fn parent_row(&self) -> Option<usize> {
        let Row::File { depth, .. } = self.rows.get(self.selected)? else { return None };
        if *depth == 0 {
            return None;
        }
        (0..self.selected).rev().find(|&i| matches!(&self.rows[i], Row::Folder { depth: d, .. } if *d + 1 == *depth))
    }

    pub fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    pub fn down(&mut self) {
        if self.selected + 1 < self.rows.len() {
            self.selected += 1;
        }
    }
}

impl App {
    fn git_top(&self) -> Option<PathBuf> {
        self.git.top.clone()
    }

    /// Reads the changes again, keeping the selection on the same file when it is still there.
    pub fn scm_refresh(&mut self) {
        let Some(top) = self.git_top() else {
            self.scm.rows.clear();
            return;
        };
        let keep = self.scm.selected_file().map(|(r, s, _)| (r.to_string(), s));
        let keep_folder = self.scm.selected_folder().map(|(d, s, _)| (d.to_string(), s));
        // -uall: each file of a new folder, not the folder as one row (as VS Code lists them).
        let out = Command::new("git").arg("-C").arg(&top).args(["--no-optional-locks", "status", "--porcelain=v1", "-z", "-uall"]).output();
        self.scm.flat = out.map(|o| rows(&o.stdout)).unwrap_or_default();
        self.scm.rebuild();
        let found = keep
            .and_then(|(rel, staged)| self.scm.rows.iter().position(|r| matches!(r, Row::File { rel: r2, staged: s2, .. } if *r2 == rel && *s2 == staged)))
            .or_else(|| {
                let (dir, staged) = keep_folder?;
                self.scm.rows.iter().position(|r| matches!(r, Row::Folder { dir: d, staged: s, .. } if *d == dir && *s == staged))
            });
        self.scm.selected = found.unwrap_or_else(|| self.scm.rows.iter().position(|r| matches!(r, Row::File { .. })).unwrap_or(0));
        self.scm.selected = self.scm.selected.min(self.scm.rows.len().saturating_sub(1));
        self.scm.ahead_behind = git(&top, &["rev-list", "--left-right", "--count", "HEAD...@{u}"]).ok().and_then(|o| {
            let mut n = o.split_whitespace().map(|v| v.parse::<usize>().ok());
            Some((n.next()??, n.next()??))
        });
        self.git.refresh();
    }

    /// ⌃⇧G: shows Source Control in the sidebar and focuses it; again, back to the Explorer.
    pub fn toggle_scm(&mut self) {
        if self.git_top().is_none() {
            self.message = Some("Not a Git repository".into());
            return;
        }
        if self.show_scm && self.focus == Focus::SourceControl {
            self.show_scm = false;
            self.focus = Focus::Explorer;
            return;
        }
        self.show_scm = true;
        self.show_explorer = true;
        self.focus = Focus::SourceControl;
        self.scm_refresh();
    }

    /// Opens the selected file's diff in a read-only tab.
    pub fn scm_open_diff(&mut self) {
        let Some(top) = self.git_top() else { return };
        let Some((rel, staged, status)) = self.scm.selected_file().map(|(r, s, c)| (r.to_string(), s, c)) else { return };
        // A conflicted file opens itself, at its first conflict.
        if status == '!' {
            self.open(&top.join(&rel));
            self.focus = Focus::Editor;
            self.jump_conflict(true);
            return;
        }
        self.show_diff(&top, &rel, staged, status);
    }

    /// Opens (or refreshes) the diff tab of `rel`, keeping its cursor line.
    fn show_diff(&mut self, top: &Path, rel: &str, staged: bool, status: char) {
        let text = diff_text(top, rel, staged, status);
        let title = format!("{} ({})", Path::new(rel).file_name().unwrap_or_default().to_string_lossy(), if staged { "staged" } else { "changes" });
        // The same diff tab is reused.
        let mut file = File::view(title.clone(), Rope::from_str(&text), Some(crate::syntax::Language::Diff));
        file.indent = crate::file::Indent::Spaces(4);
        file.diff_of = Some((rel.to_string(), staged));
        match self.tabs.iter().position(|e| e.file.title.as_deref() == Some(&title)) {
            Some(i) => {
                let line = self.tabs[i].line_of(self.tabs[i].cursor);
                let mut e = Editor::new(file);
                e.go_to_line(line.min(e.line_count().saturating_sub(1)), 0);
                self.tabs[i] = e;
                self.active = i;
            }
            None => {
                self.tabs.push(Editor::new(file));
                self.active = self.tabs.len() - 1;
            }
        }
        self.follow_cursor = true;
    }

    /// Enter in a diff tab on a row of unchanged lines: shows them in place. False when the
    /// cursor is on another row.
    pub fn diff_unfold(&mut self) -> bool {
        let Some(e) = self.current().filter(|e| crate::diffview::is_view(e)) else { return false };
        let Some((at, count, blob)) = crate::diffview::fold_at(e, e.line_of(e.cursor)) else { return false };
        if e.file.review_of.is_some() {
            self.message = Some("A review shows the changes only; open the file to read around them".into());
            return true;
        }
        let text = e.file.text.to_string();
        let old = blob.and_then(|b| crate::gitview::git(&self.git.top.clone()?, &["cat-file", "blob", &b]).ok());
        let Some(open) = old.and_then(|o| crate::diffview::unfold(&text, at, count, &o)) else {
            self.message = Some("These lines are not in this repository; open the file to read them".into());
            return true;
        };
        let mut file = File::view(e.file.title.clone().unwrap_or_default(), Rope::from_str(&open), e.file.language);
        file.indent = crate::file::Indent::Spaces(4);
        file.diff_of = e.file.diff_of.clone();
        let mut new = Editor::new(file);
        new.scroll_line = e.scroll_line;
        new.go_to_line(at + 1, 0);
        let active = self.active;
        self.tabs[active] = new;
        self.follow_cursor = true;
        true
    }

    /// In a diff tab: opens the file at the line under the cursor (a removed line: where it
    /// was, which is near enough).
    pub fn scm_diff_enter(&mut self) {
        let Some(top) = self.git_top() else { return };
        let Some(e) = self.current() else { return };
        let Some((rel, _)) = e.file.diff_of.clone() else { return };
        let text = e.file.text.to_string();
        let line = e.line_of(e.cursor);
        let n = if text.starts_with("new file ") {
            // A new file's lines follow its @@ line (line 1) in order.
            Some(line.saturating_sub(1).max(1))
        } else {
            crate::gitview::diff_location(&text, line).map(|(_, _, n)| n)
        };
        let path = top.join(&rel);
        if !path.exists() {
            self.message = Some(format!("{rel} is not in the working tree"));
            return;
        }
        self.open(&path);
        if let Some(n) = n
            && let Some(e) = self.editor()
        {
            e.go_to_line(n.saturating_sub(1).min(e.line_count().saturating_sub(1)), 0);
        }
        self.follow_cursor = true;
    }

    /// In a diff tab: stages the hunk under the cursor, or unstages it from a staged diff.
    pub fn stage_hunk(&mut self) {
        let Some(top) = self.git_top() else { return };
        let Some(e) = self.current() else { return };
        let Some((rel, staged)) = e.file.diff_of.clone() else {
            self.stage_editor_hunk();
            return;
        };
        let diff = e.file.text.to_string();
        let line = e.line_of(e.cursor);
        // A new file is added whole.
        if diff.starts_with("new file ") {
            let result = git(&top, &["add", "--", &rel]);
            self.message = Some(match result {
                Ok(_) => format!("Staged {rel}"),
                Err(e) => format!("Can't stage {rel}: {e}"),
            });
            self.scm_refresh();
            return;
        }
        let Some(patch) = hunk_patch(&diff, line) else {
            self.message = Some("Put the cursor on a change".into());
            return;
        };
        let mut args = vec!["apply", "--cached", "--whitespace=nowarn"];
        if staged {
            args.push("--reverse");
        }
        args.push("-");
        match git_stdin(&top, &args, patch.as_bytes()) {
            Ok(_) => self.message = Some(format!("{} a hunk of {rel}", if staged { "Unstaged" } else { "Staged" })),
            Err(e) => {
                self.message = Some(format!("Can't {} the hunk: {e}", if staged { "unstage" } else { "stage" }));
                return;
            }
        }
        // The diff tab now shows what is left.
        self.show_diff(&top, &rel, staged, 'M');
        self.scm_refresh();
    }

    /// Git: Toggle Blame.
    pub fn toggle_blame(&mut self) {
        if self.git_top().is_none() {
            self.message = Some("Not a Git repository".into());
            return;
        }
        self.blame_on = !self.blame_on;
        self.blame.clear();
        self.message = Some(if self.blame_on { "Blame on: the cursor's line shows its last commit" } else { "Blame off" }.into());
    }

    /// Blames the current file again when its text changed, at most every 500 ms.
    pub fn blame_poll(&mut self) -> bool {
        if !self.blame_on {
            return false;
        }
        let Some(top) = self.git_top() else { return false };
        let Some(e) = self.current() else { return false };
        let Some(path) = e.file.path.clone() else { return false };
        let revision = e.file.revision();
        if let Some((r, at, _)) = self.blame.get(&path)
            && (*r == revision || at.elapsed() < std::time::Duration::from_millis(500))
        {
            return false;
        }
        let Ok(rel) = path.strip_prefix(&top) else { return false };
        let rel = rel.to_string_lossy().into_owned();
        let text = e.file.text.to_string();
        // The editor's text, so unsaved lines line up; a file git doesn't know has none.
        let lines = git_stdin(&top, &["blame", "--porcelain", "--contents", "-", "--", &rel], text.as_bytes())
            .map(|out| parse_blame(&out))
            .unwrap_or_default();
        self.blame.insert(path, (revision, std::time::Instant::now(), lines));
        true
    }

    /// The blame text for the current file's cursor line.
    pub fn blame_here(&self) -> Option<String> {
        if !self.blame_on {
            return None;
        }
        let e = self.current()?;
        let (_, _, lines) = self.blame.get(e.file.path.as_ref()?)?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
        lines.get(e.line_of(e.cursor)).map(|b| b.label(now))
    }

    /// Git: Pull (fast-forward only) or Git: Push, in the background.
    pub fn git_sync(&mut self, push: bool) {
        let Some(top) = self.git_top() else {
            self.message = Some("Not a Git repository".into());
            return;
        };
        if let Some((what, _)) = &self.scm.job {
            self.message = Some(format!("{what} is still running"));
            return;
        }
        let args: Vec<String> = if !push {
            vec!["pull".into(), "--ff-only".into()]
        } else if git(&top, &["rev-parse", "--abbrev-ref", "@{u}"]).is_ok() {
            vec!["push".into()]
        } else {
            // No upstream yet: publish the branch to the only remote, or origin.
            let remotes = git(&top, &["remote"]).unwrap_or_default();
            let remotes: Vec<&str> = remotes.lines().collect();
            let remote = match remotes.as_slice() {
                [] => {
                    self.message = Some("No remote to push to: add one with git remote add".into());
                    return;
                }
                [one] => one.to_string(),
                many if many.contains(&"origin") => "origin".into(),
                many => many[0].to_string(),
            };
            vec!["push".into(), "-u".into(), remote, "HEAD".into()]
        };
        let what = if push { "Push" } else { "Pull" };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(network_git(&top, &args));
        });
        self.scm.job = Some((what, rx));
        self.message = Some(format!("{}…", if push { "Pushing" } else { "Pulling" }));
    }

    /// The push or pull finished: report it and read the state again.
    pub fn git_job_poll(&mut self) -> bool {
        let Some((what, rx)) = &self.scm.job else { return false };
        let Ok(result) = rx.try_recv() else { return false };
        let what = *what;
        self.scm.job = None;
        self.message = Some(match result {
            Ok(out) if what == "Pull" && out.contains("Already up to date") => "Already up to date".into(),
            Ok(_) => format!("{what} done"),
            Err(e) if what == "Pull" && (e.contains("fast-forward") || e.contains("diverg")) => {
                "Pull needs a merge or rebase: do it in the Terminal (Ctrl+`)".into()
            }
            Err(e) => format!("{what} failed: {e}"),
        });
        if self.show_scm {
            self.scm_refresh();
        } else {
            self.git.refresh();
        }
        self.branch = crate::app::git_branch(&self.root);
        // Files the pull changed reload on the next disk check.
        self.disk_dirty = true;
        true
    }

    /// Discard Changes, on the Source Control row or the diff tab's hunk under the cursor.
    /// Asks first; then the file as it was goes to the Trash as a backup.
    pub fn discard(&mut self, confirmed: bool) {
        let Some(top) = self.git_top() else { return };
        let in_diff = self.focus == Focus::Editor && self.current().is_some_and(|e| e.file.diff_of.is_some());
        let (rel, staged, status, hunk) = if in_diff {
            let Some(e) = self.current() else { return };
            let Some((rel, staged)) = e.file.diff_of.clone() else { return };
            let text = e.file.text.to_string();
            let line = e.line_of(e.cursor);
            if text.starts_with("new file ") {
                (rel, staged, 'U', None)
            } else {
                let Some(patch) = hunk_patch(&text, line) else {
                    self.message = Some("Put the cursor on a change".into());
                    return;
                };
                (rel, staged, 'M', Some(patch))
            }
        } else {
            let Some((rel, staged, status)) = self.scm.selected_file().map(|(r, s, c)| (r.to_string(), s, c)) else { return };
            (rel, staged, status, None)
        };
        if staged {
            self.message = Some("Staged changes are kept: unstage them first (s), then discard".into());
            return;
        }
        if status == '!' {
            self.message = Some(format!("{rel} is in a merge: resolve its conflicts instead (⏎ opens it)"));
            return;
        }
        let path = top.join(&rel);
        let canon = std::fs::canonicalize(&path).unwrap_or(path.clone());
        if self.tabs.iter().any(|e| e.file.is_dirty() && e.file.path.as_deref() == Some(canon.as_path())) {
            self.message = Some(format!("{rel} has unsaved edits open: save or close it first"));
            return;
        }
        let what = if hunk.is_some() { format!("this hunk of {rel}") } else if status == 'U' { format!("new file {rel}") } else { format!("all changes to {rel}") };
        if !confirmed {
            self.message = Some(format!("Discard {what}? Press d again (a copy goes to the Trash)."));
            self.confirm = Some(crate::keymap::Action::Discard);
            return;
        }
        // The untracked file itself goes to the Trash; anything else, a copy of it first.
        let result = if status == 'U' {
            trash::delete(&path).map_err(|e| e.to_string())
        } else {
            backup_to_trash(&path)
                .and_then(|_| match &hunk {
                    Some(patch) => git_stdin(&top, &["apply", "--reverse", "--whitespace=nowarn", "-"], patch.as_bytes()).map(|_| ()),
                    None => git(&top, &["restore", "--", &rel]).map(|_| ()),
                })
        };
        match result {
            Ok(()) => self.message = Some(format!("Discarded {what}; the old copy is in the Trash")),
            Err(e) => {
                self.message = Some(format!("Can't discard {what}: {e}"));
                return;
            }
        }
        // Open tabs of it reload; a diff tab shows what is left.
        self.disk_dirty = true;
        if in_diff {
            self.show_diff(&top, &rel, false, status);
        }
        self.explorer.refresh();
        self.scm_refresh();
    }

    /// A conflicted file may be staged (marked resolved) once it is saved with no markers.
    fn resolved_on_disk(&mut self, top: &Path, rel: &str) -> bool {
        let path = top.join(rel);
        let canon = std::fs::canonicalize(&path).unwrap_or(path.clone());
        if self.tabs.iter().any(|e| e.file.is_dirty() && e.file.path.as_deref() == Some(canon.as_path())) {
            self.message = Some(format!("{rel} has unsaved edits: save it, then stage it to mark it resolved"));
            return false;
        }
        if crate::conflict::has_conflicts(&path) {
            self.message = Some(format!("{rel} still has conflict markers: resolve them first (⏎ opens it)"));
            return false;
        }
        true
    }

    /// Stages a file (or a folder of the tree) from Changes, or unstages one from Staged.
    pub fn scm_toggle_stage(&mut self) {
        let Some(top) = self.git_top() else { return };
        if let Some((dir, staged, _)) = self.scm.selected_folder().map(|(d, s, o)| (d.to_string(), s, o)) {
            let inside = |rel: &str| rel.starts_with(&format!("{dir}/"));
            if !staged && self.scm.flat.iter().any(|r| matches!(r, Row::File { rel, status: '!', .. } if inside(rel))) {
                self.message = Some(format!("{dir} has files in a merge: resolve and stage them one by one"));
                return;
            }
            let result = if staged { git(&top, &["restore", "--staged", "--", &dir]) } else { git(&top, &["add", "--", &dir]) };
            match result {
                Ok(_) => self.message = Some(format!("{} {dir}/", if staged { "Unstaged" } else { "Staged" })),
                Err(e) => self.message = Some(format!("Can't {} {dir}: {e}", if staged { "unstage" } else { "stage" })),
            }
            self.scm_refresh();
            return;
        }
        let Some((rel, staged, status)) = self.scm.selected_file().map(|(r, s, c)| (r.to_string(), s, c)) else { return };
        if status == '!' && !self.resolved_on_disk(&top, &rel) {
            return;
        }
        let result = if staged { git(&top, &["restore", "--staged", "--", &rel]) } else { git(&top, &["add", "--", &rel]) };
        match result {
            Ok(_) => self.message = Some(format!("{} {rel}", if staged { "Unstaged" } else { "Staged" })),
            Err(e) => self.message = Some(format!("Can't {} {rel}: {e}", if staged { "unstage" } else { "stage" })),
        }
        self.scm_refresh();
    }

    pub fn scm_stage_all(&mut self) {
        let Some(top) = self.git_top() else { return };
        let conflicted: Vec<String> = self.scm.flat.iter().filter_map(|r| match r {
            Row::File { rel, status: '!', .. } => Some(rel.clone()),
            _ => None,
        }).collect();
        for rel in conflicted {
            if !self.resolved_on_disk(&top, &rel) {
                return;
            }
        }
        match git(&top, &["add", "-A"]) {
            Ok(_) => self.message = Some("Staged all changes".into()),
            Err(e) => self.message = Some(format!("Can't stage: {e}")),
        }
        self.scm_refresh();
    }

    /// Asks for the commit message.
    pub fn scm_commit_prompt(&mut self) {
        if !self.scm.flat.iter().any(|r| matches!(r, Row::File { staged: true, .. })) {
            self.message = Some("Nothing staged: stage files with s, or all with a".into());
            return;
        }
        if self.scm.flat.iter().any(|r| matches!(r, Row::Merge { .. })) {
            self.message = Some("Resolve and stage the files under MERGE CHANGES first".into());
            return;
        }
        // Finishing a merge: git's own message to start from.
        let merge_msg = self.git_top().and_then(|t| std::fs::read_to_string(t.join(".git/MERGE_MSG")).ok());
        let first = merge_msg.as_deref().and_then(|m| m.lines().next()).unwrap_or("").to_string();
        self.palette = Some(Palette::new(Mode::Commit, Vec::new(), first));
    }

    pub fn scm_commit(&mut self, message: &str) {
        let message = message.trim();
        let Some(top) = self.git_top() else { return };
        if message.is_empty() {
            self.message = Some("Commit message is empty: nothing committed".into());
            return;
        }
        match git(&top, &["commit", "-m", message]) {
            Ok(out) => {
                // "[branch abc1234] message"
                let first = out.lines().next().unwrap_or("").to_string();
                self.message = Some(format!("Committed {first}"));
            }
            Err(e) => self.message = Some(format!("Commit failed: {e}")),
        }
        self.scm_refresh();
        self.branch = crate::app::git_branch(&self.root);
    }
}


/// Copies the file into the Trash as "name (discarded date time)" before it is changed.
fn backup_to_trash(path: &Path) -> Result<(), String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stamp = Command::new("date").arg("+%Y-%m-%d %H.%M.%S").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let dir = std::env::temp_dir().join(format!("codeos-discard-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let copy = dir.join(format!("{name} (discarded {stamp})"));
    std::fs::copy(path, &copy).map_err(|e| format!("backup copy: {e}"))?;
    trash::delete(&copy).map_err(|e| format!("backup to Trash: {e}"))
}

/// Runs git with `input` on stdin.
pub(crate) fn git_stdin(dir: &Path, args: &[&str], input: &[u8]) -> Result<String, String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input).map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or("git failed").to_string())
    }
}

/// One line's last change, from `git blame --porcelain`.
#[derive(Clone, Debug, PartialEq)]
pub struct Blame {
    pub hash: String,
    pub author: String,
    pub time: i64,
    pub summary: String,
}

/// Parses `git blame --porcelain`: one entry per line of the file.
pub fn parse_blame(out: &str) -> Vec<Blame> {
    let mut commits: std::collections::HashMap<String, Blame> = std::collections::HashMap::new();
    let mut lines = Vec::new();
    let mut current = String::new();
    for l in out.lines() {
        if l.starts_with('\t') {
            lines.push(commits.get(&current).cloned().unwrap_or(Blame { hash: current.clone(), author: String::new(), time: 0, summary: String::new() }));
        } else if l.len() > 40 && l.as_bytes()[..40].iter().all(u8::is_ascii_hexdigit) && l.as_bytes()[40] == b' ' {
            current = l[..40].to_string();
            commits.entry(current.clone()).or_insert(Blame { hash: current.clone(), author: String::new(), time: 0, summary: String::new() });
        } else if let Some(v) = l.strip_prefix("author ") {
            if let Some(c) = commits.get_mut(&current) {
                c.author = v.to_string();
            }
        } else if let Some(v) = l.strip_prefix("author-time ") {
            if let Some(c) = commits.get_mut(&current) {
                c.time = v.parse().unwrap_or(0);
            }
        } else if let Some(v) = l.strip_prefix("summary ")
            && let Some(c) = commits.get_mut(&current)
        {
            c.summary = v.to_string();
        }
    }
    lines
}

/// "3 days ago" for a time `secs` seconds ago.
pub fn ago(secs: i64) -> String {
    let (n, unit) = match secs.max(0) {
        s if s < 60 => return "just now".into(),
        s if s < 3600 => (s / 60, "minute"),
        s if s < 86_400 => (s / 3600, "hour"),
        s if s < 86_400 * 30 => (s / 86_400, "day"),
        s if s < 86_400 * 365 => (s / (86_400 * 30), "month"),
        s => (s / (86_400 * 365), "year"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

impl Blame {
    /// The text shown after the cursor's line.
    pub fn label(&self, now: i64) -> String {
        if self.hash.bytes().all(|b| b == b'0') {
            return "Not committed yet".into();
        }
        format!("{}, {} · {} ({})", self.author, ago(now - self.time), self.summary, &self.hash[..7.min(self.hash.len())])
    }
}

/// The diff of one file: staged or not; an untracked file shows as all added.
fn diff_text(top: &Path, rel: &str, staged: bool, status: char) -> String {
    let text = if status == 'U' {
        // Untracked: the whole file is new.
        std::fs::read_to_string(top.join(rel))
            .map(|t| format!("new file {rel}\n@@ +1,{} @@\n{}", t.lines().count(), t.lines().map(|l| format!("+{l}\n")).collect::<String>()))
            .unwrap_or_else(|e| format!("{rel}: {e}\n"))
    } else {
        let mut args = vec!["diff", "--no-color", "--no-ext-diff"];
        if staged {
            args.push("--cached");
        }
        args.extend(["--", rel]);
        git(top, &args).unwrap_or_else(|e| format!("git diff failed: {e}\n"))
    };
    if text.trim().is_empty() { "No changes\n".to_string() } else { text }
}

/// The patch for the hunk holding `line` of a one-file diff: the file header and that hunk.
pub fn hunk_patch(diff: &str, line: usize) -> Option<String> {
    let lines: Vec<&str> = diff.lines().collect();
    let first = lines.iter().position(|l| l.starts_with("@@"))?;
    if line < first || line >= lines.len() {
        return None;
    }
    let start = (first..=line).rev().find(|&i| lines[i].starts_with("@@"))?;
    let end = (start + 1..lines.len()).find(|&i| lines[i].starts_with("@@")).unwrap_or(lines.len());
    let mut patch: String = lines[..first].iter().map(|l| format!("{l}\n")).collect();
    for l in &lines[start..end] {
        patch.push_str(l);
        patch.push('\n');
    }
    Some(patch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tree_puts_files_under_folders_and_joins_single_folder_chains() {
        let list = rows(b"M  src/app.rs\0 M src/ui.rs\0 M src/git/diff.rs\0 M README.md\0");
        let t = tree(&list, &Default::default());
        let show: Vec<String> = t
            .iter()
            .map(|r| match r {
                Row::Header { staged, count } => format!("{} {count}", if *staged { "STAGED" } else { "CHANGES" }),
                Row::Merge { count } => format!("MERGE {count}"),
                Row::Folder { name, depth, .. } => format!("{}{name}/", "  ".repeat(*depth)),
                Row::File { rel, depth, .. } => format!("{}{}", "  ".repeat(*depth), rel.rsplit('/').next().unwrap()),
            })
            .collect();
        assert_eq!(show, ["STAGED 1", "src/", "  app.rs", "CHANGES 3", "src/", "  git/", "    diff.rs", "  ui.rs", "README.md"]);
        // A folder of only a folder shares its row; a closed folder hides its files.
        let list = rows(b" M a/b/c/x.rs\0 M a/b/c/y.rs\0");
        let t = tree(&list, &Default::default());
        assert!(matches!(&t[1], Row::Folder { name, dir, .. } if name == "a/b/c" && dir == "a/b/c"));
        let closed = [(false, "a/b/c".to_string())].into_iter().collect();
        assert_eq!(tree(&list, &closed).len(), 2);
    }

    #[test]
    fn hunk_patch_takes_the_header_and_one_hunk() {
        let diff = "diff --git a/f b/f\nindex 1..2 100644\n--- a/f\n+++ b/f\n@@ -1,2 +1,2 @@\n a\n-b\n+B\n@@ -9,2 +9,2 @@\n x\n-y\n+Y\n";
        let second = hunk_patch(diff, 10).unwrap();
        assert_eq!(second, "diff --git a/f b/f\nindex 1..2 100644\n--- a/f\n+++ b/f\n@@ -9,2 +9,2 @@\n x\n-y\n+Y\n");
        assert!(hunk_patch(diff, 6).unwrap().contains("+B\n") && !hunk_patch(diff, 6).unwrap().contains("+Y"));
        assert_eq!(hunk_patch(diff, 1), None);
    }

    #[test]
    fn reads_porcelain_blame() {
        let h1 = "a".repeat(40);
        let h0 = "0".repeat(40);
        let out = format!(
            "{h1} 1 1 2\nauthor Ana\nauthor-time 1000\nsummary First\nfilename f\n\tone\n{h1} 2 2\n\ttwo\n{h0} 3 3 1\nauthor Not Committed Yet\nauthor-time 2000\nsummary Version of f from -\nfilename f\n\tthree\n"
        );
        let b = parse_blame(&out);
        assert_eq!(b.len(), 3);
        assert_eq!(b[1].author, "Ana");
        assert_eq!(b[1].label(1000 + 3 * 86_400), format!("Ana, 3 days ago · First ({})", &h1[..7]));
        assert_eq!(b[2].label(0), "Not committed yet");
    }

    #[test]
    fn rows_split_staged_and_changes() {
        let out = b"M  a.rs\0MM b.rs\0 M c.rs\0?? d.rs\0R  new.rs\0old.rs\0";
        let r = rows(out);
        let f = |rel: &str, staged, status| Row::File { rel: rel.into(), staged, status, depth: 0 };
        assert_eq!(
            r,
            vec![
                Row::Header { staged: true, count: 3 },
                f("a.rs", true, 'M'),
                f("b.rs", true, 'M'),
                f("new.rs", true, 'R'),
                Row::Header { staged: false, count: 3 },
                f("b.rs", false, 'M'),
                f("c.rs", false, 'M'),
                f("d.rs", false, 'U'),
            ]
        );
        assert_eq!(rows(b""), vec![Row::Header { staged: false, count: 0 }]);
        // Conflicts get their own section first, and are not also listed as changes.
        let m = rows(b"UU a.rs\0AA b.rs\0 M c.rs\0");
        assert_eq!(
            m,
            vec![
                Row::Merge { count: 2 },
                f("a.rs", false, '!'),
                f("b.rs", false, '!'),
                Row::Header { staged: false, count: 1 },
                f("c.rs", false, 'M'),
            ]
        );
    }
}
