//! Git history like diffview.nvim: a file's commits (Space L) and the repository's log in a
//! picker whose preview is the selected commit's diff, a whole commit in a tab (its files
//! listed over their diffs), and the working tree compared with a branch.
//!
//! git and gh run on threads of their own (`spawn_git`), so a long history or a slow network
//! never holds up typing; a request replaces an earlier one of the same kind still running,
//! whose answer is then dropped.
//!
//! Views open as read-only diff tabs, known by their title. In one, Enter on a file row
//! jumps to its diff, Enter on a diff line opens the file at that line, ]c [c move between
//! hunks, and r reads it again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use ratatui::text::Line;
use ropey::Rope;

use crate::app::{App, Focus};
use crate::editor::Editor;
use crate::file::File;
use crate::palette::{Item, Mode, Palette, Target};

/// One commit of a log, with the paths it touched when the log asked for them.
#[derive(Clone, Debug, PartialEq)]
pub struct Commit {
    pub hash: String,
    pub short: String,
    pub date: String,
    pub author: String,
    pub subject: String,
    /// The file's path at this commit (both paths for a rename); empty for the whole log.
    pub paths: Vec<String>,
}

/// A local or remote branch, as the branch and compare pickers list it.
#[derive(Clone, Debug, PartialEq)]
pub struct Branch {
    pub name: String,
    pub remote: bool,
    pub current: bool,
    /// "3 days ago".
    pub when: String,
    pub subject: String,
}

/// What a row of one of these pickers stands for (`Target::Git` is its index).
#[derive(Clone, Debug)]
pub enum Entry {
    Commit(Commit),
    Ref(Branch),
    Stash(crate::branches::Stash),
    Worktree(crate::worktrees::Worktree),
    Pr(crate::pr::PullRequest),
    /// A verdict for the review of pull request number .0.
    Verdict(u64, crate::pr::Verdict),
}

/// A view tab: what it shows, so r can read it again.
#[derive(Clone, Debug, PartialEq)]
pub enum View {
    Commit(String),
    Compare(String),
    /// A pull request, by its number (src/pr.rs).
    Pr(u64),
}

#[derive(Default)]
pub struct State {
    pub entries: Vec<Entry>,
    /// The picker's preview: the key it was made for, its title and its lines.
    preview: Option<(String, String, Vec<Line<'static>>)>,
    /// View tabs by their title.
    pub views: HashMap<String, View>,
    /// What the next press of the same key confirms (deleting a branch, dropping a stash).
    pub armed: Option<String>,
    /// A first d of dd.
    pub pending_d: bool,
    /// lazygit in the floating window (src/lazygit.rs); it takes every key while open.
    pub float: Option<crate::terminal::Terminal>,
    /// Pull requests (src/pr.rs).
    pub pr: crate::pr::State,
    /// git and gh calls running on their own threads.
    jobs: Vec<Job>,
    /// The preview last asked for, by its key.
    asked_preview: Option<String>,
    /// Counts the times the picker's entries changed, so a preview made for old entries is
    /// not taken for the new ones.
    generation: u64,
}

impl State {
    /// The entries changed: the preview is made again.
    pub fn forget_preview(&mut self) {
        self.preview = None;
        self.generation += 1;
    }

    /// Whether a call of this kind is running.
    pub fn running(&self, key: &str) -> bool {
        self.jobs.iter().any(|j| j.key == key)
    }
}

/// A call running on its own thread: its kind (a newer one of the same kind replaces it),
/// what the status bar says meanwhile, and where its answer comes.
struct Job {
    key: &'static str,
    status: Option<String>,
    rx: Receiver<Done>,
}

/// What a call brings back, applied when it arrives.
pub enum Done {
    /// A commit picker's commits, or what to say when there are none.
    Commits(Mode, Vec<Commit>, String),
    /// A view tab's text; `follow` names files whose diff the cursor goes to.
    View { title: String, view: View, text: Result<String, String>, line: Option<usize>, follow: Vec<String> },
    /// A picker preview: its key, title and text.
    Preview(String, String, String),
    Pr(crate::pr::Done),
    /// What each listed worktree holds.
    Work(Vec<(PathBuf, crate::worktrees::Work)>),
    /// A worktree was made (its folder) or deleted, and what to say; or why not.
    Worktree(Result<(Option<PathBuf>, String), String>),
}

/// Runs git in `dir`: its output, or its whole error text (git explains over several lines).
pub(crate) fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() { "git failed".into() } else { err })
    }
}

/// The record format `parse_log` reads: fields split by 0x1f, commits by 0x1e.
pub const LOG_FORMAT: &str = "--format=%x1e%H%x1f%h%x1f%as%x1f%an%x1f%s";

/// Parses `git log` in `LOG_FORMAT`, with `--name-status` lines under each commit or not.
pub fn parse_log(out: &str) -> Vec<Commit> {
    let mut list = Vec::new();
    for record in out.split('\x1e').filter(|r| !r.trim().is_empty()) {
        let (head, rest) = record.split_once('\n').unwrap_or((record, ""));
        let f: Vec<&str> = head.split('\x1f').collect();
        if f.len() < 5 {
            continue;
        }
        let mut paths: Vec<String> = Vec::new();
        for l in rest.lines().filter(|l| !l.trim().is_empty()) {
            // "M\tpath", or "R100\told\tnew".
            for p in l.split('\t').skip(1) {
                if !paths.iter().any(|q| q == p) {
                    paths.push(p.to_string());
                }
            }
        }
        list.push(Commit {
            hash: f[0].to_string(),
            short: f[1].to_string(),
            date: f[2].to_string(),
            author: f[3].to_string(),
            subject: f[4].to_string(),
            paths,
        });
    }
    list
}

/// The record format `parse_branches` reads.
pub const BRANCH_FORMAT: &str = "--format=%(HEAD)%1f%(refname)%1f%(refname:short)%1f%(committerdate:relative)%1f%(subject)";

/// Parses `git for-each-ref` in `BRANCH_FORMAT` over refs/heads and refs/remotes: local
/// branches first, then remote ones, each in the order given. A remote's HEAD is left out.
pub fn parse_branches(out: &str) -> Vec<Branch> {
    let mut local = Vec::new();
    let mut remote = Vec::new();
    for l in out.lines() {
        let f: Vec<&str> = l.split('\x1f').collect();
        if f.len() < 5 || f[1].ends_with("/HEAD") {
            continue;
        }
        let is_remote = f[1].starts_with("refs/remotes/");
        let b = Branch { name: f[2].to_string(), remote: is_remote, current: f[0] == "*", when: f[3].to_string(), subject: f[4].to_string() };
        if is_remote { remote.push(b) } else { local.push(b) }
    }
    local.extend(remote);
    local
}

/// The branches, most recently committed first within local and remote.
pub fn branches(top: &Path) -> Vec<Branch> {
    git(top, &["for-each-ref", "--sort=-committerdate", BRANCH_FORMAT, "refs/heads", "refs/remotes"]).map(|o| parse_branches(&o)).unwrap_or_default()
}

/// A view's text: `heading` lines, the files `name_status` lists (one row each, which Enter
/// follows to its diff), then the diff. Every line above the diff starts with `#`, which no
/// diff line does.
pub fn view_text(heading: &[String], name_status: &str, diff: &str, hint: &str) -> String {
    let mut t = String::new();
    for h in heading {
        t.push_str(&format!("# {h}\n").replace("# \n", "#\n"));
    }
    let files: Vec<(char, String)> = name_status
        .lines()
        .filter_map(|l| {
            let mut parts = l.split('\t');
            let status = parts.next()?.chars().next()?;
            let paths: Vec<&str> = parts.collect();
            (!paths.is_empty()).then(|| (status, paths.join(" → ")))
        })
        .collect();
    t.push_str(&format!("#\n# {} file{} changed. {hint}\n", files.len(), if files.len() == 1 { "" } else { "s" }));
    for (status, shown) in &files {
        t.push_str(&format!("#   {status}  {shown}\n"));
    }
    t.push('\n');
    t.push_str(if diff.trim().is_empty() { "No changes\n" } else { diff });
    t
}

/// The file a `#   M  path` row of a view names (the new path of a rename).
pub fn file_row(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("#   ")?;
    let mut chars = rest.chars();
    let status = chars.next()?;
    if !status.is_ascii_uppercase() || !rest[1..].starts_with("  ") {
        return None;
    }
    let shown = &rest[3..];
    Some(shown.rsplit(" → ").next().unwrap_or(shown))
}

/// The line where `rel`'s diff starts.
pub fn diff_start(text: &str, rel: &str) -> Option<usize> {
    let tail = format!(" b/{rel}");
    text.lines().position(|l| l.starts_with("diff --git ") && l.ends_with(&tail))
}

/// Which side of a diff a line is on: the old file (removed lines) or the new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Old,
    New,
}

/// The `@@ -a,b +c,d @@` header's first old and new line numbers.
pub(crate) fn hunk_starts(header: &str) -> Option<(usize, usize)> {
    let mut parts = header.split_whitespace().skip(1);
    let num = |s: &str| s[1..].split(',').next()?.parse::<usize>().ok();
    let old = num(parts.next()?)?;
    let new = num(parts.next()?)?;
    Some((old, new))
}

/// The file, side and 1-based line number a diff line stands for. Lines starting with `#`
/// (comments shown in the diff) are skipped in the count; headers stand for nothing.
pub fn diff_location(text: &str, line: usize) -> Option<(String, Side, usize)> {
    let lines: Vec<&str> = text.lines().collect();
    let here = *lines.get(line)?;
    if !matches!(here.chars().next(), Some('+' | '-' | ' ')) || here.starts_with("+++") || here.starts_with("---") {
        return None;
    }
    let mut header = None;
    for i in (0..line).rev() {
        if lines[i].starts_with("@@") {
            header = Some(i);
            break;
        }
        if lines[i].starts_with("diff --git ") {
            return None;
        }
    }
    let header = header?;
    let rel = (0..header).rev().find_map(|i| lines[i].strip_prefix("diff --git ").and_then(|r| r.split_once(" b/")).map(|(_, b)| b.to_string()))?;
    let (mut old, mut new) = hunk_starts(lines[header])?;
    for l in &lines[header + 1..line] {
        match l.chars().next() {
            Some('-') => old += 1,
            Some('+') => new += 1,
            Some(' ') => {
                old += 1;
                new += 1;
            }
            _ => {}
        }
    }
    Some(match here.chars().next() {
        Some('-') => (rel, Side::Old, old),
        _ => (rel, Side::New, new),
    })
}

impl App {
    /// The view the current tab shows, when it is one of these.
    pub fn git_view_here(&self) -> Option<View> {
        let title = self.current()?.file.title.as_ref()?;
        self.gitv.views.get(title).cloned()
    }

    fn git_top_or_say(&mut self) -> Option<PathBuf> {
        if self.git.top.is_none() {
            self.message = Some("Not a Git repository".into());
        }
        self.git.top.clone()
    }

    /// Opens (or refreshes) a view tab, the cursor on `line` or where it was.
    pub(crate) fn show_view(&mut self, title: &str, text: &str, view: View, line: Option<usize>) {
        let mut file = File::view(title.to_string(), Rope::from_str(text), Some(crate::syntax::Language::Diff));
        file.indent = crate::file::Indent::Spaces(4);
        let at = self.tabs.iter().position(|e| e.file.title.as_deref() == Some(title));
        let line = line.or_else(|| at.map(|i| self.tabs[i].line_of(self.tabs[i].cursor))).unwrap_or(0);
        let mut e = Editor::new(file);
        e.go_to_line(line.min(e.line_count().saturating_sub(1)), 0);
        match at {
            Some(i) => {
                self.tabs[i] = e;
                self.active = i;
            }
            None => {
                self.tabs.push(e);
                self.active = self.tabs.len() - 1;
            }
        }
        self.gitv.views.insert(title.to_string(), view);
        self.focus = Focus::Editor;
        self.follow_cursor = true;
    }

    /// Runs `work` on a thread of its own; its answer is applied by `git_jobs_poll`. A call of
    /// the same `key` still running is forgotten. `status` shows in the status bar meanwhile.
    pub(crate) fn spawn_git(&mut self, key: &'static str, status: Option<String>, work: impl FnOnce() -> Done + Send + 'static) {
        self.gitv.jobs.retain(|j| j.key != key);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
        if let Some(s) = &status {
            self.message = Some(s.clone());
        }
        self.gitv.jobs.push(Job { key, status, rx });
    }

    /// Applies the answers that arrived; the running calls' status stays in the status bar.
    /// Returns whether anything changed.
    pub fn git_jobs_poll(&mut self) -> bool {
        if self.gitv.jobs.is_empty() {
            return false;
        }
        let mut done = Vec::new();
        self.gitv.jobs.retain(|j| match j.rx.try_recv() {
            Ok(d) => {
                done.push((j.status.clone(), d));
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => false,
        });
        let changed = !done.is_empty();
        for (status, d) in done {
            if status.is_some() && self.message == status {
                self.message = None;
            }
            self.apply_done(d);
        }
        if self.message.is_none()
            && let Some(s) = self.gitv.jobs.iter().find_map(|j| j.status.clone())
        {
            self.message = Some(s);
            return true;
        }
        changed
    }

    fn apply_done(&mut self, d: Done) {
        match d {
            Done::Commits(mode, commits, none) => {
                if commits.is_empty() {
                    self.message = Some(none);
                } else {
                    self.open_commit_picker(mode, commits);
                }
            }
            Done::View { title, view, text, line, follow } => match text {
                Err(e) => self.message = Some(e),
                Ok(text) => {
                    self.show_view(&title, &text, view, line);
                    if let Some(l) = follow.iter().rev().find_map(|p| diff_start(&text, p))
                        && let Some(e) = self.editor()
                    {
                        e.go_to_line(l, 0);
                    }
                }
            },
            Done::Preview(key, title, text) => {
                // Colored like a diff tab; wide enough for any pane (the pane cuts it).
                let head: String = text.lines().take(2000).flat_map(|l| [l, "\n"]).collect();
                let lines = crate::diffview::lines(&head, None, 400);
                self.gitv.preview = Some((key, title, lines));
            }
            Done::Pr(d) => self.apply_pr_done(d),
            Done::Work(found) => self.apply_work(found),
            Done::Worktree(d) => self.apply_worktree(d),
        }
    }

    /// Git: File History (Space L): the current file's commits, following renames.
    pub fn file_history(&mut self) {
        let Some(top) = self.git_top_or_say() else { return };
        let Some(path) = self.current().and_then(|e| e.file.path.clone()) else {
            self.message = Some("Open a saved file to see its history".into());
            return;
        };
        let Ok(rel) = path.strip_prefix(&top) else { return };
        let rel = rel.to_string_lossy().replace('\\', "/");
        let status = format!("Reading the history of {rel}…");
        self.spawn_git("view", Some(status), move || {
            let out = git(&top, &["log", "--follow", "--no-color", "--name-status", LOG_FORMAT, "--", &rel]).unwrap_or_default();
            Done::Commits(Mode::GitHistory, parse_log(&out), format!("No commit has {rel} yet"))
        });
    }

    /// Git: Log: the repository's commits, newest first.
    pub fn git_log(&mut self) {
        let Some(top) = self.git_top_or_say() else { return };
        self.spawn_git("view", Some("Reading the log…".into()), move || {
            let out = git(&top, &["log", "--no-color", "-n", "2000", LOG_FORMAT]).unwrap_or_default();
            Done::Commits(Mode::GitLog, parse_log(&out), "No commits yet".into())
        });
    }

    fn open_commit_picker(&mut self, mode: Mode, commits: Vec<Commit>) {
        let items = commits
            .iter()
            .enumerate()
            .map(|(i, c)| Item { label: c.subject.clone(), detail: format!("{} · {} · {}", c.short, c.date, c.author), target: Target::Git(i) })
            .collect();
        self.gitv.entries = commits.into_iter().map(Entry::Commit).collect();
        self.gitv.forget_preview();
        self.palette = Some(Palette::new(mode, items, String::new()));
    }

    /// Git: Compare with Branch...: the branches to compare the working tree with.
    pub fn compare_picker(&mut self) {
        let Some(top) = self.git_top_or_say() else { return };
        let list = branches(&top);
        let items = list.iter().enumerate().map(|(i, b)| Item { label: b.name.clone(), detail: branch_detail(b), target: Target::Git(i) }).collect();
        self.gitv.entries = list.into_iter().map(Entry::Ref).collect();
        self.gitv.forget_preview();
        self.palette = Some(Palette::new(Mode::GitRefs, items, String::new()));
    }

    /// Enter in one of these pickers.
    pub fn git_picker_accept(&mut self, mode: Mode, target: Option<usize>) {
        let Some(entry) = target.and_then(|i| self.gitv.entries.get(i).cloned()) else { return };
        // A refused switch keeps the picker, with the reason in the status bar.
        if mode != Mode::Branches {
            self.palette = None;
        }
        match (mode, entry) {
            // On the file whose history it was.
            (Mode::GitHistory, Entry::Commit(c)) => self.open_commit(&c.hash, Some(0), c.paths),
            (Mode::GitLog, Entry::Commit(c)) => self.open_commit(&c.hash, Some(0), Vec::new()),
            (Mode::GitRefs, Entry::Ref(b)) => self.open_compare(&b.name),
            (Mode::Branches, Entry::Ref(b)) => self.switch_branch(&b),
            _ => {}
        }
    }

    /// A whole commit in a tab: its message, the files it changed, and each file's diff.
    pub fn open_commit(&mut self, hash: &str, line: Option<usize>, follow: Vec<String>) {
        let Some(top) = self.git_top_or_say() else { return };
        let hash = hash.to_string();
        let short = hash[..hash.len().min(7)].to_string();
        self.spawn_git("view", Some(format!("Reading commit {short}…")), move || {
            let (title, text) = match commit_view(&top, &hash) {
                Ok((t, text)) => (t, Ok(text)),
                Err(e) => (String::new(), Err(e)),
            };
            Done::View { title, view: View::Commit(hash), text, line, follow }
        });
    }

    /// The working tree (untracked files too) compared with `reference`, in a tab.
    pub fn open_compare(&mut self, reference: &str) {
        let Some(top) = self.git_top_or_say() else { return };
        let title = format!("Compare {reference}");
        let keep = self.tabs.iter().any(|e| e.file.title.as_deref() == Some(&title));
        let reference = reference.to_string();
        self.spawn_git("view", Some(format!("Comparing with {reference}…")), move || {
            let text = compare_view(&top, &reference);
            Done::View { title, view: View::Compare(reference), text, line: if keep { None } else { Some(0) }, follow: Vec::new() }
        });
    }

    /// Keys in a view tab: Enter follows a file row or a diff line, r reads it again. True
    /// when the key was one of them.
    pub fn git_view_key(&mut self, c: char) -> bool {
        let Some(view) = self.git_view_here() else { return false };
        match (c, view) {
            ('\n', _) => self.git_view_enter(),
            ('r', view) => {
                match view {
                    View::Commit(hash) => self.open_commit(&hash, None, Vec::new()),
                    View::Compare(reference) => self.open_compare(&reference),
                    View::Pr(n) => self.open_pr(n, true),
                }
            }
            ('c', View::Pr(n)) => self.pr_comment_prompt(n),
            ('S', View::Pr(n)) => self.pr_verdict_picker(n),
            _ => return false,
        }
        true
    }

    fn git_view_enter(&mut self) {
        let Some(e) = self.current() else { return };
        let text = e.file.text.to_string();
        let line = e.line_of(e.cursor);
        let here = text.lines().nth(line).unwrap_or("");
        if let Some(rel) = file_row(here) {
            match diff_start(&text, rel) {
                Some(l) => {
                    if let Some(e) = self.editor() {
                        e.go_to_line(l, 0);
                    }
                    self.follow_cursor = true;
                }
                None => self.message = Some(format!("{rel} has no diff here (binary or only renamed)")),
            }
            return;
        }
        let Some((rel, side, n)) = diff_location(&text, line) else {
            self.message = Some("Enter on a file row jumps to its diff; on a diff line, opens the file".into());
            return;
        };
        let Some(top) = self.git.top.clone() else { return };
        let path = top.join(&rel);
        if !path.exists() {
            self.message = Some(format!("{rel} is not in the working tree"));
            return;
        }
        self.open(&path);
        // A removed line opens where it would be in the file now: near enough.
        let _ = side;
        if let Some(e) = self.editor() {
            e.go_to_line(n.saturating_sub(1).min(e.line_count().saturating_sub(1)), 0);
        }
    }

    /// The picker's preview of the selected entry: its title and diff lines, made once per
    /// entry on a thread of its own and kept while it stays selected; "Loading" until then.
    pub fn git_preview(&mut self) -> Option<(&str, &[Line<'static>])> {
        let p = self.palette.as_ref()?;
        let mode = p.mode;
        let Target::Git(i) = p.selected_item()?.target else { return None };
        let entry = self.gitv.entries.get(i)?.clone();
        let top = self.git.top.clone()?;
        let key = format!("{} {mode:?} {i}", self.gitv.generation);
        if self.gitv.preview.as_ref().is_none_or(|(k, _, _)| *k != key) {
            if self.gitv.asked_preview.as_deref() != Some(key.as_str()) || !self.gitv.running("preview") {
                self.gitv.asked_preview = Some(key.clone());
                self.spawn_git("preview", None, move || {
                    let (title, text) = preview_of(&top, mode, &entry).unwrap_or_default();
                    Done::Preview(key, title, text)
                });
            }
            return Some((" Loading… ", &[]));
        }
        self.gitv.preview.as_ref().map(|(_, t, l)| (t.as_str(), l.as_slice()))
    }
}

/// A whole commit as a view: its title and text.
fn commit_view(top: &Path, hash: &str) -> Result<(String, String), String> {
    let head = git(top, &["show", "--no-color", "-s", "--format=%h%x1f%s%x1f%an <%ae>%x1f%ad%x1f%b", hash]).unwrap_or_default();
    let f: Vec<&str> = head.trim_end().splitn(5, '\x1f').collect();
    if f.len() < 4 {
        return Err(format!("Can't read commit {hash}"));
    }
    let mut heading = vec![format!("Commit {}: {}", f[0], f[1]), format!("{}, {}", f[2], f[3])];
    if let Some(body) = f.get(4).filter(|b| !b.trim().is_empty()) {
        heading.push(String::new());
        heading.extend(body.trim_end().lines().map(|l| format!("  {l}")));
    }
    let args = ["show", "--no-color", "--no-ext-diff", "--format=", "-M", "--diff-merges=first-parent"];
    let names = git(top, &[&args[..], &["--name-status", hash]].concat()).unwrap_or_default();
    let diff = git(top, &[&args[..], &[hash]].concat()).unwrap_or_default();
    let text = view_text(&heading, &names, &diff, "Enter on a file: its diff · Enter in a diff: the file · F7 next change");
    Ok((format!("Commit {}", f[0]), text))
}

/// The working tree (untracked files too) against `reference`, as a view's text.
fn compare_view(top: &Path, reference: &str) -> Result<String, String> {
    let args = ["diff", "--no-color", "--no-ext-diff", "-M"];
    let mut names = git(top, &[&args[..], &["--name-status", reference]].concat())
        .map_err(|e| format!("Can't compare with {reference}: {}", e.lines().last().unwrap_or("")))?;
    let mut diff = git(top, &[&args[..], &[reference]].concat()).unwrap_or_default();
    let untracked = git(top, &["ls-files", "--others", "--exclude-standard", "-z"]).unwrap_or_default();
    for rel in untracked.split('\0').filter(|r| !r.is_empty()) {
        if let Ok(bytes) = std::fs::read(top.join(rel)) {
            names.push_str(&format!("A\t{rel}\n"));
            diff.push_str(&crate::review::new_file_patch(rel, &bytes));
        }
    }
    let heading = vec![format!("Working tree compared with {reference}")];
    Ok(view_text(&heading, &names, &diff, "Enter on a file: its diff · Enter in a diff: the file · F7 next change · r refresh"))
}

/// "current · 3 days ago · subject" for a branch row.
pub fn branch_detail(b: &Branch) -> String {
    let mut d = Vec::new();
    if b.current {
        d.push("current".to_string());
    } else if b.remote {
        d.push("remote".to_string());
    }
    d.push(b.when.clone());
    d.join(" · ")
}

/// The preview of one picker entry: a title and the text to show.
fn preview_of(top: &Path, mode: Mode, entry: &Entry) -> Option<(String, String)> {
    match entry {
        Entry::Commit(c) if mode == Mode::GitHistory => {
            let mut args = vec!["show", "--no-color", "--no-ext-diff", "--format=", "-M", "--diff-merges=first-parent", &c.hash, "--"];
            args.extend(c.paths.iter().map(String::as_str));
            Some((format!(" {} {} ", c.short, c.paths.last().map(String::as_str).unwrap_or("")), git(top, &args).ok()?))
        }
        Entry::Commit(c) => {
            let text = git(top, &["show", "--no-color", "--no-ext-diff", "--stat", "-p", "-M", "--diff-merges=first-parent", "--format=%h %s%n%an, %ad%n", &c.hash]).ok()?;
            Some((format!(" {} ", c.short), text))
        }
        Entry::Stash(s) => {
            let text = git(top, &["stash", "show", "--no-color", "-p", "--include-untracked", &s.name])
                .or_else(|_| git(top, &["stash", "show", "--no-color", "-p", &s.name]))
                .ok()?;
            Some((format!(" {} ", s.name), text))
        }
        Entry::Worktree(w) => crate::worktrees::preview(w),
        Entry::Pr(_) | Entry::Verdict(..) => None,
        Entry::Ref(b) => {
            let text = git(top, &["log", "--no-color", "-n", "40", "--format=%h %as %an  %s", &b.name]).ok()?;
            Some((format!(" {} ", b.name), text))
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn log_records_with_and_without_paths() {
        let out = "\x1eaaa\x1fa1\x1f2026-12-01\x1fAna\x1fRename it\n\nR100\told.rs\tnew.rs\n\x1ebbb\x1fb1\x1f2026-11-30\x1fBo\x1fFirst\n\nA\told.rs\n";
        let list = parse_log(out);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].subject, "Rename it");
        assert_eq!(list[0].paths, vec!["old.rs", "new.rs"]);
        assert_eq!(list[1].paths, vec!["old.rs"]);
        let plain = parse_log("\x1eccc\x1fc1\x1f2026-12-02\x1fCy\x1fA: b | c\n");
        assert_eq!(plain[0].subject, "A: b | c");
        assert!(plain[0].paths.is_empty());
    }

    #[test]
    fn branches_list_local_first_and_skip_remote_head() {
        let out = "\x1frefs/remotes/origin/main\x1forigin/main\x1f2 days ago\x1fx\n \x1frefs/remotes/origin/HEAD\x1forigin\x1f2 days ago\x1fx\n*\x1frefs/heads/main\x1fmain\x1f1 hour ago\x1fy\n \x1frefs/heads/feat\x1ffeat\x1f3 days ago\x1fz\n";
        let b = parse_branches(out);
        let names: Vec<&str> = b.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, vec!["main", "feat", "origin/main"]);
        assert!(b[0].current && !b[0].remote);
        assert!(b[2].remote);
        assert_eq!(branch_detail(&b[0]), "current · 1 hour ago");
        assert_eq!(branch_detail(&b[2]), "remote · 2 days ago");
    }

    const DIFF: &str = "diff --git a/a.rs b/a.rs\nindex 1..2 100644\n--- a/a.rs\n+++ b/a.rs\n@@ -3,3 +3,4 @@\n c\n-d\n+D\n+E\n e\ndiff --git a/b.rs b/b.rs\nnew file mode 100644\n--- /dev/null\n+++ b/b.rs\n@@ -0,0 +1 @@\n+b\n";

    #[test]
    fn view_text_lists_files_that_lead_to_their_diffs() {
        let text = view_text(&["Commit a1: Fix".into(), String::new(), "  body".into()], "M\ta.rs\nR090\told.rs\tb.rs\n", DIFF, "hint");
        assert!(text.starts_with("# Commit a1: Fix\n#\n#   body\n#\n# 2 files changed. hint\n#   M  a.rs\n#   R  old.rs → b.rs\n\ndiff --git"), "{text}");
        let rows: Vec<&str> = text.lines().filter_map(file_row).collect();
        assert_eq!(rows, vec!["a.rs", "b.rs"]);
        assert_eq!(text.lines().nth(diff_start(&text, "b.rs").unwrap()), Some("diff --git a/b.rs b/b.rs"));
        assert_eq!(file_row("#   body"), None);
    }

    #[test]
    fn diff_lines_know_their_file_side_and_number() {
        let at = |needle: &str| diff_location(DIFF, DIFF.lines().position(|l| l == needle).unwrap());
        assert_eq!(at(" c"), Some(("a.rs".into(), Side::New, 3)));
        assert_eq!(at("-d"), Some(("a.rs".into(), Side::Old, 4)));
        assert_eq!(at("+E"), Some(("a.rs".into(), Side::New, 5)));
        assert_eq!(at(" e"), Some(("a.rs".into(), Side::New, 6)));
        assert_eq!(at("+b"), Some(("b.rs".into(), Side::New, 1)));
        assert_eq!(at("--- a/a.rs"), None);
        assert_eq!(diff_location(DIFF, 0), None);
    }

    /// A repo with a.txt committed three times (renamed from old.txt in the second).
    pub(crate) fn repo() -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("codeos-gitview-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| {
            let out = Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.name", "Ana"]);
        run(&["config", "user.email", "ana@example.com"]);
        std::fs::write(dir.join("old.txt"), "one\ntwo\nthree\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-qm", "First"]);
        run(&["mv", "old.txt", "a.txt"]);
        std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-qm", "Rename and change"]);
        std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\nfour\n").unwrap();
        std::fs::write(dir.join("b.txt"), "b\n").unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-qm", "Add four and b"]);
        std::fs::canonicalize(&dir).unwrap()
    }

    pub(crate) fn app_in(dir: &Path, open: &str) -> App {
        use crate::config::Config;
        let config = Config { icons: crate::icons::Icons::None, vim: true, lsp: Default::default(), problems: Vec::new(), format_on_save: false, theme: "dark".into(), wrap: false, inlay_hints: true, transparent: false, relative_numbers: false, inline_diagnostics: true, highlight_references: true, semantic_highlighting: true, sticky_scroll: true, test_lens: true, quality: Default::default(), spell: crate::spell::Scope::Markdown, persistent_undo: true, markdown_viewer: Vec::new() };
        let mut app = App::new(dir.to_path_buf(), Some(dir.join(open)), crate::keymap::Keymap::defaults(), Vec::new(), config);
        app.clipboard = crate::clipboard::Clipboard::memory();
        app
    }

    /// Types `keys` (<cr> <esc> <c-n> <c-d> stand for Enter, Esc, ⌃N, ⌃D).
    pub(crate) fn keys(app: &mut App, keys: &str) {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut rest = keys;
        while !rest.is_empty() {
            let (ev, n) = if let Some(r) = rest.strip_prefix("<cr>") {
                (KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), rest.len() - r.len())
            } else if let Some(r) = rest.strip_prefix("<esc>") {
                (KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), rest.len() - r.len())
            } else if let Some(r) = rest.strip_prefix("<c-n>") {
                (KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL), rest.len() - r.len())
            } else if let Some(r) = rest.strip_prefix("<c-d>") {
                (KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL), rest.len() - r.len())
            } else {
                let c = rest.chars().next().unwrap();
                let m = if c.is_ascii_uppercase() { KeyModifiers::SHIFT } else { KeyModifiers::NONE };
                (KeyEvent::new(KeyCode::Char(c), m), c.len_utf8())
            };
            app.key(ev);
            settle(app);
            rest = &rest[n..];
        }
    }

    /// Waits for the git and gh calls running on their threads, and applies their answers.
    pub(crate) fn settle(app: &mut App) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !app.gitv.jobs.is_empty() {
            app.git_jobs_poll();
            assert!(std::time::Instant::now() < deadline, "a git call did not end");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// The picker's preview once it is made: its title and lines.
    pub(crate) fn preview(app: &mut App) -> (String, Vec<String>) {
        app.git_preview();
        settle(app);
        let (title, lines) = app.git_preview().unwrap();
        (title.to_string(), lines.iter().map(|l| l.to_string().trim_end().to_string()).collect())
    }

    /// Whether a preview shows `text` as a line of code (after its line number).
    pub(crate) fn shows_added(shown: &[String], text: &str) -> bool {
        shown.iter().any(|l| l.ends_with(&format!("   {text}")))
    }

    pub(crate) fn text(app: &App) -> String {
        app.current().unwrap().file.text.to_string()
    }

    #[test]
    fn file_history_follows_renames_and_opens_the_whole_commit() {
        let dir = repo();
        let mut a = app_in(&dir, "a.txt");
        keys(&mut a, " L");
        let p = a.palette.as_ref().expect("history picker");
        assert_eq!(p.mode, Mode::GitHistory);
        let labels: Vec<&str> = p.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, vec!["Add four and b", "Rename and change", "First"]);
        assert!(p.items[0].detail.ends_with("· Ana"), "{}", p.items[0].detail);
        // Moving shows that commit's diff of the file only.
        keys(&mut a, "<c-n>");
        let (title, shown) = preview(&mut a);
        assert!(title.contains("a.txt"), "{title}");
        assert!(shows_added(&shown, "TWO"), "{shown:?}");
        // The oldest commit, before the rename, still shows its file.
        keys(&mut a, "<c-n>");
        let (_, shown) = preview(&mut a);
        assert!(shows_added(&shown, "one"), "{shown:?}");
        // Enter: the whole commit, on the file's diff.
        a.palette.as_mut().unwrap().top();
        keys(&mut a, "<cr>");
        let t = text(&a);
        assert!(t.starts_with("# Commit "), "{t}");
        assert!(t.contains("#   M  a.txt\n#   A  b.txt\n"), "{t}");
        assert_eq!(a.current().unwrap().file.title.as_deref().map(|t| t.starts_with("Commit ")), Some(true));
        let e = a.current().unwrap();
        assert_eq!(t.lines().nth(e.line_of(e.cursor)), Some("diff --git a/a.txt b/a.txt"));
        // Enter on a file row jumps to its diff; on a diff line, opens the file there.
        let row = t.lines().position(|l| l == "#   A  b.txt").unwrap();
        a.editor().unwrap().go_to_line(row, 0);
        keys(&mut a, "<cr>");
        let e = a.current().unwrap();
        // Its header lines are one row, which the cursor rests on the last line of.
        let m = crate::diffview::model(e);
        assert_eq!(m.row_of(false, e.line_of(e.cursor)), m.row_of(false, diff_start(&t, "b.txt").unwrap()));
        let four = t.lines().position(|l| l == "+four").unwrap();
        a.editor().unwrap().go_to_line(four, 0);
        keys(&mut a, "<cr>");
        let e = a.current().unwrap();
        assert_eq!(e.file.path.as_deref(), Some(dir.join("a.txt").as_path()));
        assert_eq!(e.line_of(e.cursor), 3);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn log_and_compare_with_a_branch() {
        let dir = repo();
        let mut a = app_in(&dir, "a.txt");
        a.run(crate::keymap::Action::GitLog);
        settle(&mut a);
        assert_eq!(a.palette.as_ref().unwrap().items.len(), 3);
        let (_, lines) = preview(&mut a);
        assert!(lines.iter().any(|l| l.contains("b.txt")));
        keys(&mut a, "<esc><esc>");
        // The working tree against main~2: the rename, the change, a new untracked file.
        std::fs::write(dir.join("new.txt"), "n\n").unwrap();
        a.open_compare("main~2");
        settle(&mut a);
        let t = text(&a);
        assert!(t.starts_with("# Working tree compared with main~2\n"), "{t}");
        assert!(t.contains("#   R  old.txt → a.txt\n") && t.contains("#   A  new.txt\n"), "{t}");
        assert!(t.contains("+four\n") && t.contains("+n\n"), "{t}");
        // r reads it again.
        std::fs::write(dir.join("new.txt"), "changed\n").unwrap();
        keys(&mut a, "r");
        assert!(text(&a).contains("+changed\n"));
        // The compare picker lists the branches.
        a.run(crate::keymap::Action::CompareWithBranch);
        settle(&mut a);
        assert_eq!(a.palette.as_ref().unwrap().items[0].label, "main");
        std::fs::remove_dir_all(&dir).ok();
    }
}
