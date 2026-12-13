//! The Attention pane (Space P, for pending): what needs the person at the keyboard, what is running and
//! what finished, from FleetOS (src/fleet.rs) and from the agent branches and worktrees that
//! Review Agent Work (src/review.rs) shows. It sits in the side panel, like Source Control.
//!
//! - needs you: approvals only a person may answer (y allows, Y allows for the rest of the
//!   task, n denies), agent work with hunks not yet reviewed (Enter opens the review), and
//!   tasks that failed since you last looked (Enter shows the result).
//! - running: FleetOS tasks at work, with the worker's last tool call or words (Enter attaches
//!   to the worker in a floating window).
//! - done: tasks finished in the last day (Enter shows the result).
//!
//! A task and the branch its worker works on are one row: running while the task runs, then
//! a review row once it ends with hunks left. Needs-you rows come from every project; running
//! and done rows from this one unless `a` shows all. Everything follows events (FleetOS's
//! `events` call, the file watcher on .git), never a timer, and the rows change in place: the
//! selected row stays selected while others come and go.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

use ratatui::Frame;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ropey::Rope;
use unicode_width::UnicodeWidthStr;

use crate::app::{App, Focus};
use crate::editor::Editor;
use crate::file::File;
use crate::fleet::{Approval, Event, Fleet, Msg, Task, Worker};
use crate::keymap::{Chord, SHIFT};
use crate::ui::{DIM, card, follow};

/// How long a finished task stays in the list.
const DAY: i64 = 86_400;
/// A branch with no worktree shows only when its last commit is this recent, or a FleetOS
/// task names it: old unmerged branches are not news.
const BRANCH_FRESH: i64 = 7 * DAY;
/// The most finished tasks shown.
const DONE_MAX: usize = 20;

/// Agent work in git: a worktree or an unmerged branch, and its hunks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Branch {
    pub label: String,
    pub worktree: bool,
    /// Each hunk's key (`review::hunk_key`), so hunks decided in a review tab drop out.
    pub hunks: Vec<u64>,
    /// Unix seconds of its last commit.
    pub when: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Header(&'static str, usize),
    Approve { id: String, worker: String, tool: String, detail: String },
    Review { label: String, hunks: usize, note: String, when: i64 },
    Task { id: String, worker: String, state: String, note: String, when: i64 },
    Note(String),
}

impl Row {
    /// What names the row across updates, so the selection follows it.
    pub fn key(&self) -> Option<String> {
        match self {
            Row::Approve { id, .. } => Some(format!("a:{id}")),
            Row::Review { label, .. } => Some(format!("r:{label}")),
            Row::Task { id, .. } => Some(format!("t:{id}")),
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct Attention {
    pub open: bool,
    /// The selected row's key, and the row it was on when the key went away.
    pub selected: Option<String>,
    pub selected_at: usize,
    pub scroll: usize,
    pub shown: Option<(usize, usize)>,
    /// Running and done rows from every project, not only this one.
    pub all: bool,
    pub fleet: Option<Fleet>,
    /// Why FleetOS can't be reached, while it can't; the socket's change time then, so the
    /// reader is woken only for a new socket, not the stale one a crash leaves; and whether
    /// the socket was looked at once the watcher watched its folder (it may have come back
    /// before that).
    pub down: Option<String>,
    pub down_socket: Option<std::time::SystemTime>,
    down_checked: bool,
    pub tasks: HashMap<String, Task>,
    pub approvals: Vec<Approval>,
    pub workers: HashMap<String, Worker>,
    /// Each running task's last tool call or words.
    pub doing: HashMap<String, String>,
    /// Failed tasks already looked at.
    pub seen: HashSet<String>,
    pub branches: Vec<Branch>,
    branches_job: Option<Receiver<Vec<Branch>>>,
    branches_again: bool,
    /// This project's `origin`, as `repo_key` reads it, to tell its tasks.
    pub origin: Option<String>,
    /// git's common folder (.git, shared by worktrees), whose refs say when agent work moves.
    pub git_common: Option<PathBuf>,
    /// The folders under refs/heads and worktrees/, watched for agent commits and worktrees.
    pub git_dirs: HashSet<PathBuf>,
}

/// `owner/repo` of a remote URL, whatever its form (`git@host:o/r.git`, `https://host/o/r`).
pub fn repo_key(url: &str) -> String {
    let url = url.trim().trim_end_matches('/').trim_end_matches(".git");
    let parts: Vec<&str> = url.split(['/', ':']).filter(|p| !p.is_empty()).collect();
    match parts.as_slice() {
        [.., owner, repo] => format!("{owner}/{repo}").to_lowercase(),
        [one] => one.to_lowercase(),
        [] => String::new(),
    }
}

/// What the rows are built from besides the pane's own state.
pub struct Ctx<'a> {
    pub now: i64,
    pub root: &'a Path,
    /// Hunks decided in open review tabs, by source label.
    pub decided: &'a HashMap<String, HashSet<u64>>,
}

impl Attention {
    /// Whether task `t` is this project's: its remote is the project's, or its worker works
    /// in the project's folder.
    fn ours(&self, t: &Task, root: &Path) -> bool {
        if let Some(origin) = &self.origin
            && !t.repo.is_empty()
            && repo_key(&t.repo) == *origin
        {
            return true;
        }
        self.workers.get(&t.worker).is_some_and(|w| {
            [&w.cwd, &w.worktree].iter().any(|d| !d.is_empty() && (Path::new(d.as_str()).starts_with(root) || canon(d).starts_with(canon_path(root))))
        })
    }

    /// The rows to show, section by section.
    pub fn rows(&self, cx: &Ctx) -> Vec<Row> {
        let in_scope = |t: &Task| self.all || self.ours(t, cx.root);
        let mut tasks: Vec<&Task> = self.tasks.values().collect();
        tasks.sort_by(|a, b| b.updated.cmp(&a.updated).then(a.id.cmp(&b.id)));
        // A task's branch, while the task runs, is that task's row.
        let running_branches: HashSet<&str> = tasks.iter().filter(|t| !t.finished() && !t.branch.is_empty()).map(|t| t.branch.as_str()).collect();
        let task_branches: HashMap<&str, &Task> = tasks.iter().filter(|t| !t.branch.is_empty()).map(|t| (t.branch.as_str(), *t)).rev().collect();

        let mut needs = Vec::new();
        for a in self.approvals.iter().filter(|a| a.approvals == "human") {
            needs.push(Row::Approve { id: a.request_id.clone(), worker: a.worker.clone(), tool: a.tool.clone(), detail: a.detail.clone() });
        }
        let mut reviewed: HashSet<&str> = HashSet::new();
        for b in &self.branches {
            if running_branches.contains(b.label.as_str()) {
                continue;
            }
            let task = task_branches.get(b.label.as_str());
            if !b.worktree && task.is_none() && cx.now - b.when > BRANCH_FRESH {
                continue;
            }
            let decided = cx.decided.get(&b.label);
            let left = b.hunks.iter().filter(|h| decided.is_none_or(|d| !d.contains(h))).count();
            if left == 0 {
                continue;
            }
            let note = match task {
                Some(t) => format!("task {} {}", t.state, crate::scm::ago(cx.now - t.updated)),
                None if b.worktree => format!("worktree · {}", crate::scm::ago(cx.now - b.when)),
                None => format!("branch · {}", crate::scm::ago(cx.now - b.when)),
            };
            if task.is_some() {
                reviewed.insert(b.label.as_str());
            }
            needs.push(Row::Review { label: b.label.clone(), hunks: left, note, when: b.when });
        }
        for t in tasks.iter().filter(|t| t.state == "failed" && !self.seen.contains(&t.id) && cx.now - t.updated < DAY && in_scope(t)) {
            needs.push(Row::Task { id: t.id.clone(), worker: t.worker.clone(), state: t.state.clone(), note: first_line(&t.result), when: t.updated });
        }

        let running: Vec<Row> = tasks
            .iter()
            .filter(|t| !t.finished() && in_scope(t))
            .map(|t| {
                let note = match t.state.as_str() {
                    "queued" => "queued".to_string(),
                    "awaiting_approval" if !self.approvals.iter().any(|a| a.task == t.id && a.approvals == "human") => "waiting on its supervisor".to_string(),
                    "awaiting_approval" => "waiting on you".to_string(),
                    _ => self.doing.get(&t.id).cloned().unwrap_or_else(|| first_line(&t.prompt)),
                };
                Row::Task { id: t.id.clone(), worker: t.worker.clone(), state: t.state.clone(), note, when: t.created }
            })
            .collect();

        let done: Vec<Row> = tasks
            .iter()
            .filter(|t| t.finished() && cx.now - t.updated < DAY && in_scope(t))
            .filter(|t| !(t.state == "failed" && !self.seen.contains(&t.id)) && !reviewed.contains(t.branch.as_str()))
            .take(DONE_MAX)
            .map(|t| {
                let note = match (t.state.as_str(), t.check.is_empty()) {
                    ("done", false) => format!("check: {}", first_line(&t.check)),
                    _ => first_line(&t.result),
                };
                Row::Task { id: t.id.clone(), worker: t.worker.clone(), state: t.state.clone(), note, when: t.updated }
            })
            .collect();

        let mut out = vec![Row::Header("NEEDS YOU", needs.len())];
        if needs.is_empty() {
            out.push(Row::Note("Nothing waits on you".into()));
        }
        out.extend(needs);
        out.push(Row::Header("RUNNING", running.len()));
        if let Some(why) = &self.down {
            out.push(Row::Note(why.clone()));
        } else if running.is_empty() {
            out.push(Row::Note("No task is running".into()));
        }
        out.extend(running);
        if !done.is_empty() {
            out.push(Row::Header("DONE TODAY", done.len()));
            out.extend(done);
        }
        out
    }

    /// The selected row's place in `rows`: the selected key's row, else the nearest row that
    /// can be selected.
    pub fn place(&self, rows: &[Row]) -> Option<usize> {
        if let Some(k) = &self.selected
            && let Some(i) = rows.iter().position(|r| r.key().as_ref() == Some(k))
        {
            return Some(i);
        }
        let from = self.selected_at.min(rows.len().saturating_sub(1));
        (from..rows.len()).chain((0..from).rev()).find(|&i| rows[i].key().is_some())
    }

    /// Applies one message of the FleetOS reader; true when something shown changed.
    pub fn take(&mut self, m: Msg) -> Option<String> {
        match m {
            Msg::Down(why, changed) => {
                self.down = Some(why);
                self.down_socket = changed;
                self.down_checked = false;
                // What was running is not known any more; finished work still is.
                self.approvals.clear();
            }
            Msg::Tasks(list) => {
                self.down = None;
                self.tasks = list.into_iter().map(|t| (t.id.clone(), t)).collect();
            }
            Msg::Task(t) => {
                if t.finished() {
                    self.doing.remove(&t.id);
                }
                self.tasks.insert(t.id.clone(), t);
            }
            Msg::Approvals(list) => self.approvals = list,
            Msg::Workers(list) => self.workers = list.into_iter().map(|w| (w.name.clone(), w)).collect(),
            Msg::Events(list) => self.events(&list),
            Msg::Answered(Ok(said)) => return Some(said),
            Msg::Answered(Err(why)) if why.contains("human_only") => {
                return Some(format!("FleetOS did not take the answer from here ({why}): answer it in fleetos console"));
            }
            Msg::Answered(Err(why)) => return Some(format!("FleetOS refused the answer: {why}")),
        }
        None
    }

    fn events(&mut self, list: &[Event]) {
        for e in list {
            if e.task.is_empty() {
                continue;
            }
            if let Some(doing) = e.doing() {
                self.doing.insert(e.task.clone(), doing);
            }
            // A task dispatched since the snapshot: a row at once, filled in when it is read.
            if e.kind == "dispatched" && !self.tasks.contains_key(&e.task) {
                let prompt = e.data["prompt"].as_str().unwrap_or_default().to_string();
                self.tasks.insert(e.task.clone(), Task { id: e.task.clone(), worker: e.worker.clone(), prompt, state: "queued".into(), created: e.at, updated: e.at, ..Task::default() });
            }
        }
    }
}

/// One part of the detail box: a dim label and its text.
pub type Detail = Vec<(&'static str, String)>;

impl Attention {
    /// Everything known about a row, for the detail box under the list: enough to decide
    /// without opening anything.
    pub fn detail(&self, row: &Row, cx: &Ctx) -> Detail {
        let mut out: Detail = Vec::new();
        let task_lines = |out: &mut Detail, t: &Task| {
            if !t.prompt.trim().is_empty() {
                out.push(("Task", t.prompt.trim().to_string()));
            }
            if !t.branch.is_empty() {
                out.push(("Branch", t.branch.clone()));
            }
        };
        let place = |worker: &str| self.workers.get(worker).map(|w| if w.worktree.is_empty() { w.cwd.clone() } else { w.worktree.clone() }).filter(|p| !p.is_empty());
        match row {
            Row::Approve { id, worker, tool, detail } => {
                let a = self.approvals.iter().find(|a| &a.request_id == id);
                let full = a.map(|a| a.full.clone()).filter(|f| !f.trim().is_empty()).unwrap_or_else(|| detail.clone());
                out.push(("Who", worker.clone()));
                if let Some(p) = place(worker) {
                    out.push(("In", p));
                }
                if tool == "request_approval" {
                    out.push(("Asks", full));
                } else {
                    out.push(("Wants", tool.clone()));
                    out.push(("Runs", full));
                }
                if let Some(t) = a.and_then(|a| self.tasks.get(&a.task)) {
                    task_lines(&mut out, t);
                }
                out.push(("Keys", "y allow · Y allow for the rest of the task · n deny".into()));
            }
            Row::Review { label, hunks, note, when } => {
                out.push(("Review", format!("{hunks} hunk{} left in {label}", if *hunks == 1 { "" } else { "s" })));
                out.push(("From", note.clone()));
                if *when > 0 {
                    out.push(("Last commit", crate::scm::ago(cx.now - when)));
                }
                if let Some(t) = self.tasks.values().filter(|t| &t.branch == label).max_by_key(|t| t.updated) {
                    out.push(("By", t.worker.clone()));
                    task_lines(&mut out, t);
                    if !t.result.trim().is_empty() {
                        out.push(("Result", t.result.trim().to_string()));
                    }
                }
                out.push(("Keys", "Enter reviews it hunk by hunk".into()));
            }
            Row::Task { id, worker, state, .. } => {
                let t = self.tasks.get(id);
                out.push(("Worker", format!("{worker} · {state}")));
                if let Some(p) = place(worker) {
                    out.push(("In", p));
                }
                if let Some(t) = t {
                    task_lines(&mut out, t);
                    if !t.finished()
                        && let Some(d) = self.doing.get(id)
                    {
                        out.push(("Doing", d.clone()));
                    }
                    if !t.check.trim().is_empty() {
                        out.push(("Check", t.check.trim().to_string()));
                    }
                    if !t.result.trim().is_empty() {
                        out.push(("Result", t.result.trim().to_string()));
                    }
                }
                let enter = if t.is_some_and(Task::finished) { "Enter opens the whole result in a tab" } else { "Enter attaches to the worker's screen" };
                out.push(("Keys", enter.into()));
            }
            Row::Header(..) | Row::Note(_) => {}
        }
        out
    }
}

fn canon(p: &str) -> PathBuf {
    canon_path(Path::new(p))
}

fn canon_path(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

fn first_line(s: &str) -> String {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default().to_string()
}

/// Agent work in git under `top`, with each source's hunks and last commit time.
pub fn read_branches(top: &Path) -> Vec<Branch> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let mut out = Vec::new();
    for s in crate::review::sources(top) {
        let when = std::process::Command::new("git")
            .arg("-C")
            .arg(top)
            .args(["log", "-1", "--format=%ct", &s.head])
            .output()
            .ok()
            .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<i64>().ok())
            .unwrap_or(0);
        // Old branches without a worktree are skipped before their diff is read: it is the
        // costly part, and they would not show.
        if s.worktree.is_none() && now - when > BRANCH_FRESH {
            out.push(Branch { label: s.label, worktree: false, hunks: Vec::new(), when });
            continue;
        }
        let hunks = crate::review::hunks_of(top, &s);
        out.push(Branch { label: s.label, worktree: s.worktree.is_some(), hunks, when });
    }
    out
}

/// The folders whose changes mean agent work moved: refs/heads (and its folders, one per
/// `feat/` prefix) and worktrees/ (and one per worktree).
pub fn ref_dirs(common: &Path) -> HashSet<PathBuf> {
    let mut out = HashSet::new();
    let mut stack = vec![common.join("refs").join("heads")];
    while let Some(d) = stack.pop() {
        if !d.is_dir() {
            continue;
        }
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(e.path());
            }
        }
        out.insert(d);
    }
    let worktrees = common.join("worktrees");
    if worktrees.is_dir() {
        for e in std::fs::read_dir(&worktrees).into_iter().flatten().flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                out.insert(e.path());
            }
        }
        out.insert(worktrees);
    }
    out
}

impl App {
    /// Starts reading FleetOS and agent work in git; main.rs calls it once, so tests that
    /// build an App never reach the person's own fleetosd.
    pub fn attention_start(&mut self) {
        self.attention_git();
        self.attention.fleet = Some(Fleet::start(crate::fleet::socket()));
    }

    /// Reads where git keeps its refs and this project's remote, then the agent work.
    fn attention_git(&mut self) {
        let Some(top) = self.git.top.clone() else { return };
        let git = |args: &[&str]| {
            let o = std::process::Command::new("git").arg("-C").arg(&top).args(args).output().ok()?;
            o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
        };
        self.attention.origin = git(&["remote", "get-url", "origin"]).map(|u| repo_key(&u)).filter(|k| !k.is_empty());
        self.attention.git_common = git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]).map(PathBuf::from);
        self.attention_branches();
    }

    /// Reads the agent work again, on a thread; once more after it if asked meanwhile.
    pub fn attention_branches(&mut self) {
        if let Some(common) = &self.attention.git_common {
            self.attention.git_dirs = ref_dirs(common);
        }
        if self.attention.branches_job.is_some() {
            self.attention.branches_again = true;
            return;
        }
        let Some(top) = self.git.top.clone() else { return };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(read_branches(&top));
        });
        self.attention.branches_job = Some(rx);
    }

    /// What the watcher saw, as the pane needs it: a change to git's refs reads the agent
    /// work again; the FleetOS socket appearing wakes its reader. Returns the changes that
    /// are not FleetOS's, for the rest of the editor.
    pub fn attention_changes(&mut self, changes: Vec<PathBuf>) -> Vec<PathBuf> {
        let fleet_home = crate::fleet::home();
        let (fleet, rest): (Vec<PathBuf>, Vec<PathBuf>) = changes.into_iter().partition(|p| !p.as_os_str().is_empty() && p.starts_with(&fleet_home));
        if let Some(f) = &self.attention.fleet
            && self.attention.down.is_some()
            && fleet.iter().any(|p| p.file_name().is_some_and(|n| n == "fleetosd.sock"))
        {
            f.wake();
        }
        if let Some(common) = self.attention.git_common.clone() {
            let refs = |p: &PathBuf| {
                p.as_os_str().is_empty()
                    || p.starts_with(common.join("refs"))
                    || p.starts_with(common.join("worktrees"))
                    || p.file_name().is_some_and(|n| n == "packed-refs")
                    || canon_path(p).starts_with(canon_path(&common.join("refs")))
            };
            if rest.iter().any(refs) {
                self.attention_branches();
            }
        }
        rest
    }

    /// The folders the pane wants watched: git's refs, and FleetOS's folder while it is down.
    pub fn attention_dirs(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = self.attention.git_dirs.iter().cloned().collect();
        if self.attention.down.is_some() {
            let home = crate::fleet::home();
            if home.is_dir() {
                out.push(home);
            }
        }
        out
    }

    /// Called once the watcher watches FleetOS's folder: a socket made between the reader
    /// failing and the watch starting was not seen as an event, so it is looked at once.
    pub fn attention_watching(&mut self) {
        let a = &mut self.attention;
        if a.down.is_none() || a.down_checked {
            return;
        }
        a.down_checked = true;
        let Some(fleet) = &a.fleet else { return };
        let now = std::fs::metadata(&fleet.socket).and_then(|m| m.modified()).ok();
        if now.is_some() && now != a.down_socket {
            fleet.wake();
        }
    }

    /// Takes what FleetOS and the git reader sent; true when the pane or the badge changed.
    pub fn attention_poll(&mut self) -> bool {
        let mut changed = false;
        let mut said = None;
        while let Some(m) = self.attention.fleet.as_ref().and_then(|f| f.rx.try_recv().ok()) {
            changed = true;
            if let Some(s) = self.attention.take(m) {
                said = Some(s);
            }
        }
        if let Some(rx) = &self.attention.branches_job {
            match rx.try_recv() {
                Ok(list) => {
                    self.attention.branches = list;
                    self.attention.branches_job = None;
                    changed = true;
                    if std::mem::take(&mut self.attention.branches_again) {
                        self.attention_branches();
                    }
                }
                Err(TryRecvError::Disconnected) => self.attention.branches_job = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(s) = said {
            self.message = Some(s);
        }
        changed
    }

    pub(crate) fn attention_decided(&self) -> HashMap<String, HashSet<u64>> {
        self.reviews.iter().map(|(k, s)| (k.clone(), s.decided.clone())).collect()
    }

    pub fn attention_rows(&self) -> Vec<Row> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let decided = self.attention_decided();
        self.attention.rows(&Ctx { now, root: &self.root, decided: &decided })
    }

    /// How many rows wait on the person, for the status bar.
    pub fn attention_needed(&self) -> usize {
        match self.attention_rows().first() {
            Some(Row::Header(_, n)) => *n,
            _ => 0,
        }
    }

    /// Space P: shows the pane in the side panel and focuses it; hides it when focused.
    pub fn toggle_attention(&mut self) {
        if self.attention.open && self.focus == Focus::Attention {
            self.attention.open = false;
            self.focus = Focus::Explorer;
            return;
        }
        self.attention.open = true;
        self.show_scm = false;
        self.show_explorer = true;
        self.focus = Focus::Attention;
        self.attention.shown = None;
    }

    /// Keys in the pane. True when the key was one.
    pub fn attention_key(&mut self, chord: Chord) -> bool {
        if chord.mods != 0 && chord.mods != SHIFT {
            return false;
        }
        let rows = self.attention_rows();
        let at = self.attention.place(&rows);
        let select = |a: &mut Attention, i: Option<usize>| {
            if let Some(i) = i {
                a.selected = rows[i].key();
                a.selected_at = i;
            }
        };
        let selectable: Vec<usize> = (0..rows.len()).filter(|&i| rows[i].key().is_some()).collect();
        let pos = at.and_then(|i| selectable.iter().position(|&s| s == i));
        let shift = chord.mods == SHIFT;
        match chord.key {
            KeyCode::Char('j') | KeyCode::Down => select(&mut self.attention, pos.map_or(selectable.first(), |p| selectable.get(p + 1).or(selectable.last())).copied()),
            KeyCode::Char('k') | KeyCode::Up => select(&mut self.attention, pos.map_or(selectable.first(), |p| selectable.get(p.saturating_sub(1))).copied()),
            KeyCode::Char('g' | 'G') if shift => select(&mut self.attention, selectable.last().copied()),
            KeyCode::Char('g') => select(&mut self.attention, selectable.first().copied()),
            KeyCode::Char('a') => {
                self.attention.all = !self.attention.all;
                self.message = Some(if self.attention.all { "Showing every project's tasks" } else { "Showing this project's tasks" }.into());
            }
            KeyCode::Char(c @ ('y' | 'Y' | 'n')) => {
                let Some(Row::Approve { id, .. }) = at.map(|i| &rows[i]) else {
                    self.message = Some("y, Y and n answer an approval row".into());
                    return true;
                };
                let Some(fleet) = &self.attention.fleet else { return true };
                fleet.approve(id, c != 'n', c == 'Y');
                self.message = Some("Answering…".into());
            }
            KeyCode::Enter | KeyCode::Char('o') => {
                if let Some(row) = at.map(|i| rows[i].clone()) {
                    self.attention_open(row);
                }
            }
            KeyCode::Char('q') => {
                self.attention.open = false;
                self.focus = Focus::Explorer;
            }
            KeyCode::Esc => self.focus = Focus::Editor,
            _ => return false,
        }
        true
    }

    /// Enter on a row.
    fn attention_open(&mut self, row: Row) {
        match row {
            row @ Row::Approve { .. } => {
                // The whole request in a tab, for one too long for the box; y n stay in the pane.
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
                let decided = self.attention_decided();
                let parts = self.attention.detail(&row, &Ctx { now, root: &self.root, decided: &decided });
                let mut text = String::from("# Approval\n");
                for (label, body) in parts.iter().filter(|(l, _)| *l != "Keys") {
                    text.push_str(&format!("\n## {label}\n\n{body}\n"));
                }
                text.push_str("\nAnswer in the Attention pane (Space P): y allow, Y allow for the rest of the task, n deny.\n");
                let file = File::view("Approval".into(), Rope::from_str(&text), Some(crate::syntax::Language::Markdown));
                match self.tabs.iter().position(|e| e.file.path.is_none() && e.file.name() == "Approval") {
                    Some(i) => {
                        self.tabs[i] = Editor::new(file);
                        self.active = i;
                    }
                    None => {
                        self.tabs.push(Editor::new(file));
                        self.active = self.tabs.len() - 1;
                    }
                }
                self.follow_cursor = true;
            }
            Row::Review { label, .. } => {
                let Some(top) = self.git.top.clone() else { return };
                self.review_sources = crate::review::sources(&top);
                match self.review_sources.iter().position(|s| s.label == label) {
                    Some(i) => self.open_review(i),
                    None => self.message = Some(format!("{label} is gone")),
                }
            }
            Row::Task { worker, state, .. } if !matches!(state.as_str(), "done" | "cancelled" | "failed") => self.attach_worker(&worker),
            Row::Task { id, .. } => {
                self.attention.seen.insert(id.clone());
                self.show_task(&id);
            }
            Row::Header(..) | Row::Note(_) => {}
        }
    }

    /// A finished task's prompt, check and result, in a read-only tab.
    fn show_task(&mut self, id: &str) {
        let Some(t) = self.attention.tasks.get(id).cloned() else { return };
        let mut text = format!("# {} · {}\n\nTask {}\n", t.worker, t.state, t.id);
        if !t.branch.is_empty() {
            text.push_str(&format!("Branch {}\n", t.branch));
        }
        for (title, body) in [("Prompt", &t.prompt), ("Check", &t.check), ("Result", &t.result)] {
            if !body.trim().is_empty() {
                text.push_str(&format!("\n## {title}\n\n{}\n", body.trim_end()));
            }
        }
        let title = format!("Task {}", t.worker);
        let file = File::view(title.clone(), Rope::from_str(&text), Some(crate::syntax::Language::Markdown));
        match self.tabs.iter().position(|e| e.file.path.is_none() && e.file.name() == title) {
            Some(i) => {
                self.tabs[i] = Editor::new(file);
                self.active = i;
            }
            None => {
                self.tabs.push(Editor::new(file));
                self.active = self.tabs.len() - 1;
            }
        }
        self.focus = Focus::Editor;
        self.follow_cursor = true;
    }

    /// A running worker's own screen, through `fleetos attach`, in the floating window.
    fn attach_worker(&mut self, worker: &str) {
        if self.gitv.float.is_some() {
            return;
        }
        let Some(program) = crate::lazygit::find_program("fleetos", std::env::var_os("PATH").as_deref()) else {
            self.message = Some("fleetos is not on the PATH".into());
            return;
        };
        let (cols, rows) = ratatui::crossterm::terminal::size().unwrap_or((120, 40));
        let inner = crate::lazygit::float_rect(Rect::new(0, 0, cols, rows.saturating_sub(1)));
        let args = ["attach".to_string(), worker.to_string()];
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match crate::terminal::Terminal::spawn(&self.root, inner.height.saturating_sub(2), inner.width.saturating_sub(2), Some((&program, &args))) {
            Ok(t) => {
                self.gitv.float = Some(t);
                self.gitv.float_title = format!("fleetos attach {worker}");
            }
            Err(e) => self.message = Some(format!("Can't attach to {worker}: {e}")),
        }
    }
}

/// The pane, in the side panel.
pub fn draw(frame: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == Focus::Attention && app.palette.is_none();
    let rows = app.attention_rows();
    let title = if app.attention.all { " ATTENTION · all projects " } else { " ATTENTION " };
    let block = card(Line::from(title).bold(), focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let at = app.attention.place(&rows);
    // Under the list, the selected row in full: what is asked, by whom, for which task.
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let detail = {
        let decided = app.attention_decided();
        at.map(|i| app.attention.detail(&rows[i], &Ctx { now, root: &app.root, decided: &decided })).unwrap_or_default()
    };
    let (inner, detail_area) = if detail.is_empty() || inner.height < 12 {
        (inner, None)
    } else {
        // The list keeps its rows (and the hint) up to half the pane; the detail takes the rest.
        let list = (rows.len() as u16 + 2).clamp(5, inner.height / 2);
        let [top, bottom] = ratatui::layout::Layout::vertical([ratatui::layout::Constraint::Length(list), ratatui::layout::Constraint::Min(1)]).areas(inner);
        (top, Some(bottom))
    };
    app.layout.explorer = inner;
    let height = inner.height.saturating_sub(1) as usize;
    if let Some(i) = at {
        app.attention.selected_at = i;
    }
    let a = &mut app.attention;
    follow(&mut a.scroll, &mut a.shown, at.unwrap_or(0), height);
    a.scroll = a.scroll.min(rows.len().saturating_sub(1));
    let width = inner.width as usize;
    let mut lines = Vec::with_capacity(height);
    for (i, row) in rows.iter().enumerate().skip(a.scroll).take(height) {
        let mut line = row_line(row, now, width);
        if Some(i) == at && focused {
            line = line.style(Style::default().bg(crate::theme::row()));
        }
        lines.push(line);
    }
    frame.render_widget(Paragraph::new(lines), inner);
    if inner.height > 2 {
        let hint = Rect { y: inner.y + inner.height - 1, height: 1, ..inner };
        frame.render_widget(Paragraph::new(Line::styled(" ⏎ open  y/Y/n answer  a all", Style::default().fg(DIM))), hint);
    }
    if let Some(area) = detail_area {
        draw_detail(frame, &detail, area);
    }
}

/// `text` in lines of at most `width` columns, broken between words (a word too long for a
/// line is broken where it must be).
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(4);
    let mut out = Vec::new();
    for para in text.lines() {
        let mut line = String::new();
        for word in para.split_whitespace() {
            let mut word = word.to_string();
            if !line.is_empty() && line.width() + 1 + word.width() > width {
                out.push(std::mem::take(&mut line));
            }
            while word.width() > width {
                let cut: String = word.chars().scan(0, |w, c| {
                    *w += unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
                    (*w <= width).then_some(c)
                }).collect();
                let rest = word[cut.len()..].to_string();
                if !line.is_empty() {
                    out.push(std::mem::take(&mut line));
                }
                out.push(cut);
                word = rest;
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(&word);
        }
        out.push(line);
    }
    out
}

/// The detail box: each part as a dim label over its text, wrapped to the pane with its
/// indent kept; the keys stay on the last row, however long the rest is.
fn draw_detail(frame: &mut Frame, detail: &Detail, area: Rect) {
    let rule = "─".repeat(area.width.saturating_sub(10) as usize);
    let text_width = area.width.saturating_sub(4) as usize;
    let strong = Style::default().fg(crate::theme::theme().strong);
    let mut lines = vec![Line::styled(format!(" DETAIL {rule}"), Style::default().fg(DIM))];
    let keys = detail.iter().find(|(l, _)| *l == "Keys").map(|(_, k)| wrap(k, area.width.saturating_sub(2) as usize)).unwrap_or_default();
    let room = (area.height as usize).saturating_sub(if keys.is_empty() { 0 } else { keys.len() + 1 });
    let mut cut = false;
    for (label, body) in detail.iter().filter(|(l, _)| *l != "Keys") {
        let wrapped = wrap(body, text_width);
        // A short part sits beside its label; a long one under it.
        if label.len() + 2 + wrapped.first().map_or(0, |l| l.width()) <= text_width && wrapped.len() == 1 {
            lines.push(Line::from(vec![Span::styled(format!(" {label}  "), Style::default().fg(DIM)), Span::styled(wrapped[0].clone(), strong)]));
        } else {
            lines.push(Line::styled(format!(" {label}"), Style::default().fg(DIM)));
            lines.extend(wrapped.into_iter().map(|l| Line::styled(format!("   {l}"), strong)));
        }
        if lines.len() > room {
            cut = true;
            break;
        }
    }
    if cut || lines.len() > room {
        lines.truncate(room.saturating_sub(1));
        lines.push(Line::styled("   … more, Enter shows all", Style::default().fg(DIM)));
    }
    if !keys.is_empty() {
        while lines.len() < (area.height as usize).saturating_sub(keys.len()) {
            lines.push(Line::raw(""));
        }
        lines.extend(keys.into_iter().map(|k| Line::styled(format!(" {k}"), Style::default().fg(Color::Yellow))));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

/// How long ago, short: 12m, 3h, 2d.
fn short_ago(secs: i64) -> String {
    match secs.max(0) {
        s if s < 60 => "now".into(),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < DAY => format!("{}h", s / 3600),
        s => format!("{}d", s / DAY),
    }
}

fn row_line(row: &Row, now: i64, width: usize) -> Line<'static> {
    let fit = |s: &str, w: usize| -> String {
        if s.width() <= w {
            return s.to_string();
        }
        let mut out = String::new();
        for c in s.chars() {
            if out.width() + 2 > w {
                break;
            }
            out.push(c);
        }
        out.push('…');
        out
    };
    let (mark, color, name, note, when) = match row {
        Row::Header(title, n) => return Line::from(Span::styled(format!(" {title} ({n})"), Style::default().fg(DIM).bold())),
        Row::Note(text) => return Line::styled(format!("   {}", fit(text, width.saturating_sub(3))), Style::default().fg(DIM)),
        // An agent's question to you is its own words; a tool call says which tool.
        Row::Approve { worker, tool, detail, .. } if tool == "request_approval" => ("◆", Color::Yellow, worker.clone(), detail.clone(), None),
        Row::Approve { worker, tool, detail, .. } => ("◆", Color::Yellow, worker.clone(), format!("{tool}: {detail}"), None),
        Row::Review { label, hunks, note, .. } => ("◆", Color::Yellow, label.clone(), format!("review {hunks} hunk{} · {note}", if *hunks == 1 { "" } else { "s" }), None),
        Row::Task { worker, state, note, when, .. } => {
            let (mark, color) = match state.as_str() {
                "done" => ("✓", Color::Green),
                "failed" => ("✗", Color::Red),
                "cancelled" => ("–", DIM),
                "awaiting_approval" => ("◆", Color::Yellow),
                _ => ("●", Color::Cyan),
            };
            (mark, color, worker.clone(), note.clone(), Some(*when))
        }
    };
    let age = when.filter(|w| *w > 0).map(|w| short_ago(now - w)).unwrap_or_default();
    let name_w = (width / 3).clamp(8, 28);
    let name = fit(&name, name_w);
    let used = 3 + name.width() + 2 + age.width() + 1;
    let note = fit(&note, width.saturating_sub(used));
    let pad = width.saturating_sub(used + note.width());
    Line::from(vec![
        Span::styled(format!(" {mark} "), Style::default().fg(color)),
        Span::styled(name, Style::default().fg(crate::theme::theme().strong)),
        Span::raw("  "),
        Span::styled(note, Style::default().fg(Color::Gray)),
        Span::raw(" ".repeat(pad)),
        Span::styled(format!("{age} "), Style::default().fg(DIM)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, worker: &str, state: &str, updated: i64) -> Task {
        Task { id: id.into(), worker: worker.into(), state: state.into(), updated, created: updated, ..Task::default() }
    }

    fn pane() -> Attention {
        let mut a = Attention { origin: Some("me/codeos".into()), ..Attention::default() };
        a.workers.insert("here".into(), Worker { name: "here".into(), cwd: "/p/codeos".into(), worktree: String::new() });
        a.workers.insert("there".into(), Worker { name: "there".into(), cwd: "/p/other".into(), worktree: String::new() });
        a
    }

    fn rows(a: &Attention, now: i64) -> Vec<Row> {
        a.rows(&Ctx { now, root: Path::new("/p/codeos"), decided: &HashMap::new() })
    }

    fn keys(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::Header(t, n) => format!("{t} {n}"),
                Row::Note(t) => format!("· {t}"),
                r => r.key().unwrap(),
            })
            .collect()
    }

    #[test]
    fn an_agents_question_shows_in_its_own_words() {
        let ask = Row::Approve { id: "q".into(), worker: "claude.x".into(), tool: "request_approval".into(), detail: "Deploy now?".into() };
        let text: String = row_line(&ask, 0, 40).spans.iter().map(|s| s.content.to_string()).collect();
        assert!(text.contains("Deploy now?") && !text.contains("request_approval"), "{text}");
        let call = Row::Approve { id: "q".into(), worker: "claude.x".into(), tool: "Bash".into(), detail: "git push".into() };
        let text: String = row_line(&call, 0, 40).spans.iter().map(|s| s.content.to_string()).collect();
        assert!(text.contains("Bash: git push"), "{text}");
    }

    #[test]
    fn the_detail_says_enough_to_answer() {
        let now = 100_000;
        let mut a = pane();
        a.tasks.insert("t".into(), Task { prompt: "Release CodeOS 0.4.52".into(), branch: "feat/x".into(), ..task("t", "here", "awaiting_approval", now) });
        a.approvals.push(Approval {
            request_id: "q".into(),
            worker: "here".into(),
            task: "t".into(),
            tool: "Bash".into(),
            detail: "git push…".into(),
            full: "git push origin feat/x --force-with-lease".into(),
            approvals: "human".into(),
        });
        let r = rows(&a, now);
        let d = a.detail(&r[1], &Ctx { now, root: Path::new("/p/codeos"), decided: &HashMap::new() });
        let get = |k: &str| d.iter().find(|(l, _)| *l == k).map(|(_, v)| v.as_str());
        assert_eq!(get("Runs"), Some("git push origin feat/x --force-with-lease"), "the whole command, not the cut one");
        assert_eq!(get("Wants"), Some("Bash"));
        assert_eq!(get("In"), Some("/p/codeos"));
        assert_eq!(get("Task"), Some("Release CodeOS 0.4.52"));
        assert_eq!(get("Branch"), Some("feat/x"));
        // An agent's question is shown as it asked it.
        let ask = Row::Approve { id: "z".into(), worker: "w".into(), tool: "request_approval".into(), detail: "Deploy now?".into() };
        let d = a.detail(&ask, &Ctx { now, root: Path::new("/p/codeos"), decided: &HashMap::new() });
        assert!(d.contains(&("Asks", "Deploy now?".to_string())));
    }

    #[test]
    fn long_text_wraps_between_words_with_long_words_broken() {
        assert_eq!(wrap("git push origin feat/attention-pane", 16), ["git push origin", "feat/attention-p", "ane"]);
        assert_eq!(wrap("one two\n\nthree", 20), ["one two", "", "three"]);
    }

    #[test]
    fn remotes_compare_by_owner_and_repo() {
        assert_eq!(repo_key("git@github.com:Me/CodeOS.git"), "me/codeos");
        assert_eq!(repo_key("https://github.com/me/codeos/"), "me/codeos");
        assert_eq!(repo_key("ssh://git@host:22/me/codeos.git"), "me/codeos");
    }

    #[test]
    fn rows_group_by_what_they_need() {
        let now = 100_000;
        let mut a = pane();
        a.tasks.insert("r".into(), task("r", "here", "running", now - 60));
        a.tasks.insert("d".into(), task("d", "here", "done", now - 120));
        a.tasks.insert("f".into(), Task { result: "NOT DONE: no Slack token".into(), ..task("f", "here", "failed", now - 30) });
        a.tasks.insert("o".into(), task("o", "there", "running", now - 10));
        a.tasks.insert("old".into(), task("old", "here", "done", now - 2 * DAY));
        a.approvals.push(Approval { request_id: "q1".into(), worker: "there".into(), task: "o".into(), tool: "Bash".into(), detail: "git push".into(), approvals: "human".into(), ..Approval::default() });
        a.approvals.push(Approval { request_id: "q2".into(), worker: "here".into(), task: "r".into(), approvals: "supervisor".into(), ..Approval::default() });
        a.doing.insert("r".into(), "Bash: cargo test".into());
        let r = rows(&a, now);
        // Another project's approval needs you; its running task shows only with `a`.
        assert_eq!(keys(&r), ["NEEDS YOU 2", "a:q1", "t:f", "RUNNING 1", "t:r", "DONE TODAY 1", "t:d"]);
        assert!(matches!(&r[2], Row::Task { note, .. } if note == "NOT DONE: no Slack token"));
        assert!(matches!(&r[4], Row::Task { note, .. } if note == "Bash: cargo test"));
        a.all = true;
        assert_eq!(keys(&rows(&a, now))[3..6], ["RUNNING 2", "t:o", "t:r"]);
        // A failed task looked at moves to done.
        a.all = false;
        a.seen.insert("f".into());
        assert_eq!(keys(&rows(&a, now)), ["NEEDS YOU 1", "a:q1", "RUNNING 1", "t:r", "DONE TODAY 2", "t:f", "t:d"]);
    }

    #[test]
    fn a_task_and_its_branch_are_one_row() {
        let now = 100_000;
        let mut a = pane();
        a.tasks.insert("t".into(), Task { branch: "feat/x".into(), ..task("t", "here", "running", now - 60) });
        a.branches.push(Branch { label: "feat/x".into(), worktree: true, hunks: vec![1, 2, 3], when: now - 60 });
        assert_eq!(keys(&rows(&a, now)), ["NEEDS YOU 0", "· Nothing waits on you", "RUNNING 1", "t:t"]);
        // Once it ends, the branch is the row, and the task leaves done.
        a.tasks.get_mut("t").unwrap().state = "done".into();
        let r = rows(&a, now);
        assert_eq!(keys(&r), ["NEEDS YOU 1", "r:feat/x", "RUNNING 0", "· No task is running"]);
        assert!(matches!(&r[1], Row::Review { hunks: 3, note, .. } if note.starts_with("task done")));
        // Hunks decided in its review tab drop out; with none left it is done.
        let decided = HashMap::from([("feat/x".to_string(), HashSet::from([1, 2]))]);
        let r = a.rows(&Ctx { now, root: Path::new("/p/codeos"), decided: &decided });
        assert!(matches!(&r[1], Row::Review { hunks: 1, .. }));
        let decided = HashMap::from([("feat/x".to_string(), HashSet::from([1, 2, 3]))]);
        let r = a.rows(&Ctx { now, root: Path::new("/p/codeos"), decided: &decided });
        assert_eq!(keys(&r), ["NEEDS YOU 0", "· Nothing waits on you", "RUNNING 0", "· No task is running", "DONE TODAY 1", "t:t"]);
    }

    #[test]
    fn old_branches_without_a_task_are_not_news() {
        let now = 100 * DAY;
        let mut a = pane();
        a.branches.push(Branch { label: "old".into(), worktree: false, hunks: vec![1], when: now - 30 * DAY });
        a.branches.push(Branch { label: "fresh".into(), worktree: false, hunks: vec![1], when: now - DAY });
        a.branches.push(Branch { label: "wt".into(), worktree: true, hunks: vec![1], when: now - 30 * DAY });
        assert_eq!(keys(&rows(&a, now))[..3], ["NEEDS YOU 2", "r:fresh", "r:wt"]);
    }

    #[test]
    fn the_selection_follows_its_row() {
        let now = 100_000;
        let mut a = pane();
        a.tasks.insert("r".into(), task("r", "here", "running", now - 60));
        a.selected = Some("t:r".into());
        let r = rows(&a, now);
        assert_eq!(a.place(&r), Some(3));
        // An approval arrives above it: the same task stays selected.
        a.approvals.push(Approval { request_id: "q".into(), approvals: "human".into(), ..Approval::default() });
        let r = rows(&a, now);
        assert_eq!(r[a.place(&r).unwrap()].key().as_deref(), Some("t:r"));
        // When the row goes, the nearest one below or above it is.
        a.selected_at = a.place(&r).unwrap();
        a.tasks.clear();
        let r = rows(&a, now);
        assert_eq!(r[a.place(&r).unwrap()].key().as_deref(), Some("a:q"));
    }

    #[test]
    fn events_fill_in_running_tasks() {
        let mut a = pane();
        a.take(Msg::Tasks(vec![]));
        a.take(Msg::Events(vec![
            Event { task: "n".into(), worker: "here".into(), kind: "dispatched".into(), data: serde_json::json!({ "prompt": "add receipts" }), at: 50, ..Event::default() },
            Event { task: "n".into(), worker: "here".into(), kind: "tool".into(), data: serde_json::json!({ "name": "Edit", "detail": "src/a.rs" }), ..Event::default() },
        ]));
        assert_eq!(a.tasks["n"].state, "queued");
        assert_eq!(a.doing["n"], "Edit: src/a.rs");
        a.take(Msg::Task(task("n", "here", "done", 60)));
        assert!(!a.doing.contains_key("n"));
        assert_eq!(a.take(Msg::Answered(Err("only a person may answer (human_only)".into()))).unwrap(), "FleetOS did not take the answer from here (only a person may answer (human_only)): answer it in fleetos console");
        a.take(Msg::Down("FleetOS is not running".into(), None));
        assert_eq!(keys(&rows(&a, 100))[2..4], ["RUNNING 0", "· FleetOS is not running"]);
    }

    #[test]
    fn ref_dirs_cover_branch_prefixes_and_worktrees() {
        let dir = std::env::temp_dir().join(format!("codeos-refdirs-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("refs/heads/feat/deep")).unwrap();
        std::fs::create_dir_all(dir.join("worktrees/agent")).unwrap();
        let got = ref_dirs(&dir);
        for d in ["refs/heads", "refs/heads/feat", "refs/heads/feat/deep", "worktrees", "worktrees/agent"] {
            assert!(got.contains(&dir.join(d)), "{d} missing from {got:?}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
