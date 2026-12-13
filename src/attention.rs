//! The Inbox (Space P): what needs the person at the keyboard, what agents are working on and
//! what they finished, floating over the editor like lazygit's window. It reads FleetOS
//! (src/fleet.rs) and the agent worktrees and branches that Review Agent Work (src/review.rs)
//! shows.
//!
//! The list on the left says each item in one plain sentence ("claude.x wants to run a
//! command", "agent/receipts has 2 changes to review"); the right side shows the selected
//! item in full, and the bottom bar lists, in words, only the keys that work on it. While
//! open it takes every key and click: j k move, Esc closes, a click only selects.
//!
//! A task and the branch its worker works on are one item: working while the task runs, then
//! a review once it ends with changes left. What needs you comes from every project; what is
//! working and finished from this one unless Tab shows all. Everything follows events
//! (FleetOS's `events` call, the file watcher on .git), never a timer, and the list changes
//! in place: the selected item stays selected while others come and go.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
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
    /// Where the list was drawn, for clicks.
    pub list_area: Rect,
    /// A Space typed in the Inbox, waiting for P (Space P closes it).
    pub space: bool,
    /// What happened to the last answer, shown over the keys.
    pub said: Option<String>,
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
    /// Hunks decided in open review tabs, by source label.
    pub decided: &'a HashMap<String, HashSet<u64>>,
}

impl Attention {
    /// The repo a task works in, as a short name: its remote's repo, else its worker's
    /// folder (`~` for the home folder).
    fn repo_of(&self, t: Option<&Task>, worker: &str) -> String {
        if let Some(t) = t.filter(|t| !t.repo.is_empty()) {
            let key = repo_key(&t.repo);
            return key.rsplit('/').next().unwrap_or(&key).to_string();
        }
        let Some(w) = self.workers.get(worker) else { return String::new() };
        let dir = if w.cwd.is_empty() { &w.worktree } else { &w.cwd };
        let home = std::env::var("HOME").unwrap_or_default();
        if dir.is_empty() {
            String::new()
        } else if !home.is_empty() && Path::new(dir) == Path::new(&home) {
            "~".into()
        } else {
            Path::new(dir).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        }
    }

    /// The repo an item belongs to, shown at its right.
    pub fn repo_of_row(&self, row: &Row, root: &Path) -> String {
        match row {
            Row::Approve { id, worker, .. } => {
                let task = self.approvals.iter().find(|a| &a.request_id == id).and_then(|a| self.tasks.get(&a.task));
                self.repo_of(task, worker)
            }
            Row::Task { id, worker, .. } => self.repo_of(self.tasks.get(id), worker),
            Row::Review { .. } => match &self.origin {
                Some(o) => o.rsplit('/').next().unwrap_or(o).to_string(),
                None => root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            },
            _ => String::new(),
        }
    }

    /// The rows to show, section by section.
    pub fn rows(&self, cx: &Ctx) -> Vec<Row> {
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
        for t in tasks.iter().filter(|t| t.state == "failed" && !self.seen.contains(&t.id) && cx.now - t.updated < DAY) {
            needs.push(Row::Task { id: t.id.clone(), worker: t.worker.clone(), state: t.state.clone(), note: summary(&t.result), when: t.updated });
        }

        let running: Vec<Row> = tasks
            .iter()
            .filter(|t| !t.finished())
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
            .filter(|t| t.finished() && cx.now - t.updated < DAY)
            .filter(|t| !(t.state == "failed" && !self.seen.contains(&t.id)) && !reviewed.contains(t.branch.as_str()))
            .take(DONE_MAX)
            .map(|t| {
                let note = match (t.state.as_str(), t.check.is_empty()) {
                    ("done", false) => format!("check: {}", first_line(&t.check)),
                    _ => summary(&t.result),
                };
                Row::Task { id: t.id.clone(), worker: t.worker.clone(), state: t.state.clone(), note, when: t.updated }
            })
            .collect();

        let mut out = vec![Row::Header("Needs you", needs.len())];
        if needs.is_empty() {
            out.push(Row::Note("Nothing needs you right now.".into()));
        }
        out.extend(needs);
        out.push(Row::Header("Working now", running.len()));
        if let Some(why) = &self.down {
            out.push(Row::Note(if why == "FleetOS is not running" { "FleetOS is not running, so agent tasks can't be shown.".into() } else { why.clone() }));
        } else if running.is_empty() {
            out.push(Row::Note("No agent is working.".into()));
        }
        out.extend(running);
        if !done.is_empty() {
            out.push(Row::Header("Finished today", done.len()));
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
            Msg::Answered(Ok(said)) => {
                self.said = Some(format!("{said}."));
                return Some(said);
            }
            Msg::Answered(Err(why)) => {
                let said = if why.contains("human_only") {
                    format!("FleetOS did not take the answer from here ({why}). Answer it in fleetos console.")
                } else {
                    format!("FleetOS refused the answer: {why}")
                };
                self.said = Some(said.clone());
                return Some(said);
            }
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

/// The selected item in full, for the right side of the Inbox.
#[derive(Debug, Default, PartialEq)]
pub struct View {
    /// What it is, as a sentence.
    pub title: String,
    /// The text that decides it: the whole command or question, the result, what it does now.
    pub body: String,
    /// Short facts under it: where, for which task, when.
    pub facts: Vec<(&'static str, String)>,
    /// The keys that work on it, and what each does, in words.
    pub keys: Vec<(&'static str, &'static str)>,
}

/// A tool call's input as a person reads it: the command, or the file and what changes in
/// it, and the tool's own description as why. Text that is not a JSON object stays as it is.
pub fn request_text(full: &str) -> (String, Vec<(&'static str, String)>) {
    let Ok(serde_json::Value::Object(o)) = serde_json::from_str::<serde_json::Value>(full.trim()) else {
        return (full.to_string(), Vec::new());
    };
    let s = |k: &str| o.get(k).and_then(|v| v.as_str()).map(str::to_string);
    let mut facts = Vec::new();
    if let Some(why) = s("description") {
        facts.push(("Why", why));
    }
    if let Some(file) = s("file_path").or_else(|| s("path")).or_else(|| s("notebook_path")) {
        facts.insert(0, ("File", file));
    }
    let body = if let Some(cmd) = s("command") {
        cmd
    } else if let (Some(old), Some(new)) = (s("old_string"), s("new_string")) {
        let mut out = String::new();
        for l in old.lines() {
            out.push_str(&format!("- {l}\n"));
        }
        for l in new.lines() {
            out.push_str(&format!("+ {l}\n"));
        }
        out
    } else if let Some(content) = s("content") {
        content
    } else {
        // Anything else: each field on its line.
        o.iter()
            .filter(|(k, _)| !matches!(k.as_str(), "description" | "file_path" | "path"))
            .map(|(k, v)| format!("{k}: {}", v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())))
            .collect::<Vec<_>>()
            .join("\n")
    };
    (body, facts)
}

/// "1 needs you" or "3 need you".
pub fn needs_you(n: usize) -> String {
    format!("{n} need{} you", if n == 1 { "s" } else { "" })
}

/// "1 change" or "3 changes".
fn changes(n: usize) -> String {
    format!("{n} change{}", if n == 1 { "" } else { "s" })
}

/// How long ago, in words: "just now", "4 min ago", "2 h ago".
fn ago_words(secs: i64) -> String {
    match secs.max(0) {
        s if s < 60 => "just now".into(),
        s if s < 3600 => format!("{} min ago", s / 60),
        s if s < DAY => format!("{} h ago", s / 3600),
        s => format!("{} days ago", s / DAY),
    }
}

/// How long something has been going, in words: "12 min".
fn for_words(secs: i64) -> String {
    match secs.max(0) {
        s if s < 60 => "under a minute".into(),
        s if s < 3600 => format!("{} min", s / 60),
        s => format!("{} h {} min", s / 3600, s % 3600 / 60),
    }
}

/// An item of the list as a sentence, and the time shown at its right.
pub fn sentence(row: &Row, now: i64) -> (String, String) {
    match row {
        Row::Approve { worker, tool, .. } => match tool.as_str() {
            "request_approval" => (format!("{worker} asks you something"), String::new()),
            "Bash" => (format!("{worker} wants to run a command"), String::new()),
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => (format!("{worker} wants to change a file"), String::new()),
            _ => (format!("{worker} wants to use {tool}"), String::new()),
        },
        Row::Review { label, hunks, .. } => (format!("{label} has {} to review", changes(*hunks)), String::new()),
        Row::Task { worker, state, when, note, .. } => {
            // A finished task says what came of it, so two of one worker tell apart.
            let why = note.trim().trim_start_matches("NOT DONE:").trim().trim_start_matches("check:").trim();
            let what = match state.as_str() {
                "done" if !why.is_empty() => format!("{worker} finished: {why}"),
                "done" => format!("{worker} finished"),
                "failed" if !why.is_empty() => format!("{worker} failed: {why}"),
                "failed" => format!("{worker} failed"),
                "cancelled" => format!("{worker} was stopped"),
                "queued" => format!("{worker} is waiting to start"),
                "awaiting_approval" => format!("{worker} is waiting for an answer"),
                _ => format!("{worker} is working"),
            };
            let time = if *when <= 0 {
                String::new()
            } else if matches!(state.as_str(), "done" | "failed" | "cancelled") {
                ago_words(now - when)
            } else {
                for_words(now - when)
            };
            (what, time)
        }
        Row::Header(title, _) => (title.to_string(), String::new()),
        Row::Note(text) => (text.clone(), String::new()),
    }
}

impl Attention {
    /// Everything known about an item: enough to decide without opening anything.
    pub fn view(&self, row: &Row, cx: &Ctx) -> View {
        let place = |worker: &str| self.workers.get(worker).map(|w| if w.worktree.is_empty() { w.cwd.clone() } else { w.worktree.clone() }).filter(|p| !p.is_empty());
        let task_facts = |facts: &mut Vec<(&'static str, String)>, t: &Task| {
            if !t.prompt.trim().is_empty() {
                facts.push(("For", t.prompt.trim().to_string()));
            }
            if !t.branch.is_empty() {
                facts.push(("Branch", t.branch.clone()));
            }
        };
        let mut v = View { title: sentence(row, cx.now).0, ..View::default() };
        match row {
            Row::Approve { id, worker, tool, detail } => {
                let a = self.approvals.iter().find(|a| &a.request_id == id);
                let full = a.map(|a| a.full.clone()).filter(|f| !f.trim().is_empty()).unwrap_or_else(|| detail.clone());
                let (body, mut facts) = request_text(&full);
                v.body = body;
                if tool != "request_approval" && tool != "Bash" {
                    v.facts.push(("Tool", tool.clone()));
                }
                v.facts.append(&mut facts);
                if let Some(p) = place(worker) {
                    v.facts.push(("In", p));
                }
                if let Some(t) = a.and_then(|a| self.tasks.get(&a.task)) {
                    task_facts(&mut v.facts, t);
                }
                v.keys = vec![("y", "Allow"), ("n", "Deny"), ("a", "Allow for this task")];
            }
            Row::Review { label, note, when, .. } => {
                let task = self.tasks.values().filter(|t| &t.branch == label).max_by_key(|t| t.updated);
                v.body = task.map(|t| t.result.trim().to_string()).unwrap_or_default();
                v.facts.push(("From", if note.starts_with("worktree") { "a worktree".into() } else if note.starts_with("branch") { "a branch".into() } else { note.clone() }));
                if *when > 0 {
                    v.facts.push(("Last commit", ago_words(cx.now - when)));
                }
                if let Some(t) = task {
                    v.facts.push(("By", t.worker.clone()));
                    task_facts(&mut v.facts, t);
                }
                v.keys = vec![("Enter", "Open the review")];
            }
            Row::Task { id, worker, .. } => {
                let t = self.tasks.get(id);
                let finished = t.is_some_and(Task::finished);
                v.body = match t {
                    Some(t) if finished => t.result.trim().to_string(),
                    _ => self.doing.get(id).map(|d| format!("Now: {d}")).unwrap_or_default(),
                };
                if let Some(p) = place(worker) {
                    v.facts.push(("In", p));
                }
                if let Some(t) = t {
                    task_facts(&mut v.facts, t);
                    if !t.check.trim().is_empty() {
                        v.facts.push(("Check", t.check.trim().to_string()));
                    }
                }
                v.keys = vec![if finished { ("Enter", "Open the full result") } else { ("Enter", "Watch its screen") }];
            }
            Row::Header(..) | Row::Note(_) => {}
        }
        v
    }
}

fn canon_path(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

/// A worker's final text in one line: its `NOT DONE:` reason when it gave one (why it
/// failed), else its first line that says something (not a code fence).
fn summary(s: &str) -> String {
    let lines = s.lines().map(str::trim);
    if let Some(why) = lines.clone().find(|l| l.starts_with("NOT DONE:")) {
        return why.to_string();
    }
    lines.filter(|l| !l.is_empty() && !l.starts_with("```")).map(|l| l.trim_start_matches('#').trim()).find(|l| !l.is_empty()).unwrap_or_default().to_string()
}

fn first_line(s: &str) -> String {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default().to_string()
}

/// Where the failed tasks already opened are kept, so they stay out of "Needs you" after a
/// restart.
fn seen_file() -> PathBuf {
    crate::config::dir().join("inbox-seen")
}

fn load_seen() -> HashSet<String> {
    std::fs::read_to_string(seen_file()).map(|s| s.lines().map(str::to_string).filter(|l| !l.is_empty()).collect()).unwrap_or_default()
}

/// Writes the seen tasks, the newest 500 (task ids are UUIDv7, so they sort by age).
fn save_seen(seen: &HashSet<String>) {
    let mut ids: Vec<&String> = seen.iter().collect();
    ids.sort();
    let keep = ids.len().saturating_sub(500);
    let text: String = ids[keep..].iter().map(|id| format!("{id}\n")).collect();
    let path = seen_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, text);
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
        self.attention.seen = load_seen();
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
        self.attention.rows(&Ctx { now, decided: &decided })
    }

    /// How many rows wait on the person, for the status bar.
    pub fn attention_needed(&self) -> usize {
        match self.attention_rows().first() {
            Some(Row::Header(_, n)) => *n,
            _ => 0,
        }
    }

    /// Space P: opens the Inbox over the editor, or closes it.
    pub fn toggle_attention(&mut self) {
        self.attention.open = !self.attention.open;
        self.attention.shown = None;
        self.attention.space = false;
    }

    fn attention_select(&mut self, rows: &[Row], i: Option<usize>) {
        if let Some(i) = i {
            self.attention.selected = rows[i].key();
            self.attention.selected_at = i;
        }
    }

    /// Every key while the Inbox is open: it floats over everything.
    pub fn attention_key(&mut self, chord: Chord) {
        let rows = self.attention_rows();
        let at = self.attention.place(&rows);
        let selectable: Vec<usize> = (0..rows.len()).filter(|&i| rows[i].key().is_some()).collect();
        let pos = at.and_then(|i| selectable.iter().position(|&s| s == i));
        let space = std::mem::take(&mut self.attention.space);
        if chord.mods & !SHIFT != 0 {
            return;
        }
        // Capitals arrive as the small letter with Shift (see Chord::from_event).
        let shift = chord.mods == SHIFT;
        match chord.key {
            KeyCode::Char('j') | KeyCode::Down => {
                let next = pos.map_or(selectable.first(), |p| selectable.get(p + 1).or(selectable.last())).copied();
                self.attention_select(&rows, next);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                let prev = pos.map_or(selectable.first(), |p| selectable.get(p.saturating_sub(1))).copied();
                self.attention_select(&rows, prev);
            }
            KeyCode::Char('g') if shift => self.attention_select(&rows, selectable.last().copied()),
            KeyCode::End => self.attention_select(&rows, selectable.last().copied()),
            KeyCode::Char('g') | KeyCode::Home => self.attention_select(&rows, selectable.first().copied()),
            KeyCode::Esc | KeyCode::Char('q') => self.attention.open = false,
            // Space P, the key that opened it, closes it too.
            KeyCode::Char(' ') => self.attention.space = true,
            KeyCode::Char('p') if shift && space => self.attention.open = false,
            KeyCode::Char(c @ ('y' | 'n' | 'a')) if !shift => {
                if let Some(Row::Approve { id, .. }) = at.map(|i| &rows[i])
                    && let Some(fleet) = &self.attention.fleet
                {
                    fleet.approve(id, c != 'n', c == 'a');
                    self.attention.said = Some("Sending your answer…".into());
                }
            }
            KeyCode::Enter => {
                if let Some(row) = at.map(|i| rows[i].clone()) {
                    self.attention_open(row);
                }
            }
            _ => {}
        }
    }

    /// Every mouse event while the Inbox is open: the wheel moves the selection, a click on
    /// an item selects it (and opens nothing).
    pub fn attention_mouse(&mut self, ev: MouseEvent) {
        let rows = self.attention_rows();
        let selectable: Vec<usize> = (0..rows.len()).filter(|&i| rows[i].key().is_some()).collect();
        let at = self.attention.place(&rows);
        let pos = at.and_then(|i| selectable.iter().position(|&s| s == i));
        match ev.kind {
            MouseEventKind::ScrollDown => {
                let next = pos.map_or(selectable.first(), |p| selectable.get(p + 1).or(selectable.last())).copied();
                self.attention_select(&rows, next);
            }
            MouseEventKind::ScrollUp => {
                let prev = pos.map_or(selectable.first(), |p| selectable.get(p.saturating_sub(1))).copied();
                self.attention_select(&rows, prev);
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let list = self.attention.list_area;
                if list.contains(ratatui::layout::Position::new(ev.column, ev.row)) {
                    let i = self.attention.scroll + (ev.row - list.y) as usize;
                    if rows.get(i).is_some_and(|r| r.key().is_some()) {
                        self.attention_select(&rows, Some(i));
                    }
                }
            }
            _ => {}
        }
    }

    /// Enter on an item: the Inbox closes and what it names opens.
    fn attention_open(&mut self, row: Row) {
        match row {
            Row::Review { label, .. } => {
                let Some(top) = self.git.top.clone() else { return };
                self.review_sources = crate::review::sources(&top);
                self.attention.open = false;
                match self.review_sources.iter().position(|s| s.label == label) {
                    Some(i) => self.open_review(i),
                    None => self.message = Some(format!("{label} is gone")),
                }
            }
            Row::Task { worker, state, .. } if !matches!(state.as_str(), "done" | "cancelled" | "failed") => {
                self.attention.open = false;
                self.attach_worker(&worker);
            }
            Row::Task { id, .. } => {
                self.attention.open = false;
                self.attention.seen.insert(id.clone());
                save_seen(&self.attention.seen);
                self.show_task(&id);
            }
            Row::Approve { .. } | Row::Header(..) | Row::Note(_) => {}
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

/// The Inbox, floating over the editor.
pub fn draw(frame: &mut Frame, app: &mut App) {
    // Everything behind it is blanked, not only its own cells: a wide glyph behind its edge
    // (a file icon) would otherwise push its border out of line.
    let full = frame.area();
    let behind = Rect { height: full.height.saturating_sub(1), ..full };
    frame.render_widget(Clear, behind);
    let area = crate::lazygit::float_rect(behind);
    let rows = app.attention_rows();
    let needed = match rows.first() {
        Some(Row::Header(_, n)) => *n,
        _ => 0,
    };
    let title = match needed {
        0 => " Inbox ".to_string(),
        n => format!(" Inbox · {} ", needs_you(n)),
    };
    let block = card(Line::from(title).bold(), true).title(Line::from(" every project ").right_aligned().fg(DIM));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 4 || inner.width < 30 {
        return;
    }
    let [body, footer] = ratatui::layout::Layout::vertical([ratatui::layout::Constraint::Min(1), ratatui::layout::Constraint::Length(2)]).areas(inner);
    use ratatui::layout::{Constraint, Layout};
    // Side by side when there is room for whole sentences on the left; else the list on top
    // and the item under it, each the full width.
    let (list, gap, right, side) = if body.width >= 110 {
        let list_w = (body.width * 45 / 100).clamp(40, 70);
        let [l, g, r] = Layout::horizontal([Constraint::Length(list_w), Constraint::Length(3), Constraint::Min(1)]).areas(body);
        (l, g, r, true)
    } else {
        // The list as tall as its rows, leaving the item at least 8 rows; past that it scrolls.
        let list_h = (rows.len() as u16).max(4).min(body.height.saturating_sub(9));
        let [l, g, r] = Layout::vertical([Constraint::Length(list_h), Constraint::Length(1), Constraint::Min(1)]).areas(body);
        (l, g, Rect { x: r.x + 1, width: r.width.saturating_sub(1), ..r }, false)
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let at = app.attention.place(&rows);
    if let Some(i) = at {
        app.attention.selected_at = i;
        if app.attention.selected.is_none() {
            app.attention.selected = rows[i].key();
        }
    }
    // The list. When it does not fit, one line says how much is out of sight: at the top when
    // all of it is above, else at the bottom.
    let overflow = rows.len() > list.height as usize && list.height > 2;
    let height = list.height as usize - overflow as usize;
    let a = &mut app.attention;
    follow(&mut a.scroll, &mut a.shown, at.unwrap_or(0), height);
    a.scroll = a.scroll.min(rows.len().saturating_sub(height));
    let above = a.scroll;
    let below = rows.len().saturating_sub(a.scroll + height);
    let hint_on_top = overflow && below == 0;
    let items = Rect { y: list.y + hint_on_top as u16, height: height as u16, ..list };
    let width = list.width as usize;
    let mut lines = Vec::with_capacity(height + 1);
    for (i, row) in rows.iter().enumerate().skip(a.scroll).take(height) {
        lines.push(list_line(row, &app.attention.repo_of_row(row, &app.root), Some(i) == at, now, width));
    }
    if overflow {
        let say = match (above, below) {
            (0, b) => format!("{b} more below"),
            (a, 0) => format!("{a} more above"),
            (a, b) => format!("{a} more above, {b} more below"),
        };
        let hint = Line::styled(format!("   {say}"), Style::default().fg(DIM).italic());
        if hint_on_top {
            lines.insert(0, hint);
        } else {
            lines.push(hint);
        }
    }
    app.attention.list_area = items;
    frame.render_widget(Paragraph::new(lines), list);
    // A rule between the list and the item.
    let rule: Vec<Line> = if side {
        (0..gap.height).map(|_| Line::styled(" │", Style::default().fg(DIM))).collect()
    } else {
        vec![Line::styled("─".repeat(gap.width as usize), Style::default().fg(DIM))]
    };
    frame.render_widget(Paragraph::new(rule), gap);
    // The item.
    let decided = app.attention_decided();
    let view = at.map(|i| app.attention.view(&rows[i], &Ctx { now, decided: &decided })).unwrap_or_default();
    draw_view(frame, &view, right);
    // The keys that work on it, in words; moving and closing always work.
    let key = |k: &'static str| Span::styled(format!(" {k} "), Style::default().fg(Color::Black).bg(crate::theme::theme().accent).bold());
    let mut spans = Vec::new();
    for (n, (k, what)) in view.keys.iter().enumerate() {
        spans.push(key(k));
        spans.push(Span::raw(if n + 1 < view.keys.len() { format!(" {what}  ") } else { format!(" {what} ") }));
    }
    // Moving and closing, as far as they fit; closing always shows.
    let left_w: usize = spans.iter().map(|s| s.content.width()).sum();
    let tiers: [Vec<Span>; 2] = [vec![key("j k"), Span::raw(" Move  "), key("Esc"), Span::raw(" Close ")], vec![key("Esc"), Span::raw(" Close ")]];
    let width_of = |v: &Vec<Span>| v.iter().map(|s| s.content.width()).sum::<usize>();
    let mut right_spans = tiers.iter().find(|t| left_w + width_of(t) <= footer.width as usize).cloned().unwrap_or_else(|| tiers[1].clone());
    let right_w = width_of(&right_spans);
    let pad = (footer.width as usize).saturating_sub(left_w + right_w);
    spans.push(Span::raw(" ".repeat(pad)));
    spans.append(&mut right_spans);
    let said = app.attention.said.clone().map(|s| Line::styled(format!(" {s}"), Style::default().fg(Color::Yellow))).unwrap_or_default();
    frame.render_widget(Paragraph::new(vec![said, Line::from(spans)]), footer);
}

/// One line of the list: a section title, a note, or an item as a sentence with its time.
/// One line of the list: a section title, a note, or an item as a sentence with its repo
/// and time at the right.
fn list_line(row: &Row, repo: &str, selected: bool, now: i64, width: usize) -> Line<'static> {
    let (text, time) = sentence(row, now);
    let time = match (repo.is_empty(), time.is_empty()) {
        (true, _) => time,
        (false, true) => String::new(),
        (false, false) => format!("  {time}"),
    };
    let repo = repo.to_string();
    match row {
        Row::Header(..) => Line::styled(format!(" {text}"), Style::default().fg(DIM).bold()),
        Row::Note(_) => Line::styled(format!("   {}", fit(&text, width.saturating_sub(3))), Style::default().fg(DIM)),
        _ => {
            let right = repo.width() + time.width();
            let room = width.saturating_sub(4 + right + 1);
            let text = fit(&text, room);
            let pad = width.saturating_sub(4 + text.width() + right + 1);
            let mark = if selected { " › " } else { "   " };
            let strong = Style::default().fg(crate::theme::theme().strong);
            let mut line = Line::from(vec![
                Span::styled(mark, Style::default().fg(crate::theme::theme().accent).bold()),
                Span::styled(text, if selected { strong.bold() } else { strong }),
                Span::raw(" ".repeat(pad + 1)),
                Span::styled(repo, Style::default().fg(crate::theme::theme().accent)),
                Span::styled(time, Style::default().fg(DIM)),
                Span::raw(" "),
            ]);
            if selected {
                line = line.style(Style::default().bg(crate::theme::row()));
            }
            line
        }
    }
}

/// `s` cut to `w` columns, with … when cut.
fn fit(s: &str, w: usize) -> String {
    let s: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let s = s.as_str();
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
}

/// The selected item: its sentence, the text that decides it, then the short facts.
fn draw_view(frame: &mut Frame, v: &View, area: Rect) {
    let width = area.width.saturating_sub(1) as usize;
    let strong = Style::default().fg(crate::theme::theme().strong);
    let mut lines: Vec<Line> = Vec::new();
    if v.title.is_empty() {
        lines.push(Line::styled("Nothing is selected.", Style::default().fg(DIM)));
        frame.render_widget(Paragraph::new(lines), area);
        return;
    }
    lines.extend(wrap(&v.title, width).into_iter().map(|l| Line::styled(l, strong.bold())));
    lines.push(Line::raw(""));
    let height = area.height as usize;
    // The text that decides it comes first and gets the room it needs; the facts get what
    // is left, at least one line each when they can.
    let fact_lines: Vec<(usize, Vec<String>)> = v.facts.iter().enumerate().map(|(k, (_, f))| (k, wrap(f, width.saturating_sub(13)))).collect();
    let facts_min = v.facts.len().min(3);
    if !v.body.trim().is_empty() {
        let body: Vec<String> = wrap(v.body.trim(), width.saturating_sub(2));
        // At least 4 lines of it even when the facts then get less room.
        let room = height.saturating_sub(lines.len() + 1 + facts_min).max(4);
        let shown = if body.len() > room { room.saturating_sub(1) } else { body.len() };
        lines.extend(body.iter().take(shown).map(|l| Line::styled(format!("  {l}"), Style::default().fg(Color::Yellow))));
        if body.len() > shown {
            lines.push(Line::styled(format!("  … {} more lines", body.len() - shown), Style::default().fg(DIM)));
        }
        lines.push(Line::raw(""));
    }
    for (k, wrapped) in fact_lines {
        let left = height.saturating_sub(lines.len());
        if left == 0 {
            break;
        }
        let label = v.facts[k].0;
        let take = wrapped.len().min(4).min(left);
        for (n, l) in wrapped.iter().take(take).enumerate() {
            let head = if n == 0 { format!("{label:<12} ") } else { " ".repeat(13) };
            let more = if n + 1 == take && wrapped.len() > take { "…" } else { "" };
            lines.push(Line::from(vec![Span::styled(head, Style::default().fg(DIM)), Span::styled(format!("{l}{more}"), strong)]));
        }
    }
    frame.render_widget(Paragraph::new(lines), area);
}

/// `text` in lines of at most `width` columns, broken between words (a word too long for a
/// line is broken where it must be).
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(4);
    let mut out = Vec::new();
    // A carriage return or other control character would move the terminal's cursor and
    // break the box around the text: \r ends a line, a tab is a space, the rest go.
    let text: String = text.chars().filter_map(|c| match c {
        '\r' => Some('\n'),
        '\t' => Some(' '),
        c if c.is_control() && c != '\n' => None,
        c => Some(c),
    }).collect();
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
                // A path breaks after a slash, not inside a name.
                let cut = match cut.rfind('/') {
                    Some(i) if i > 0 && i + 1 < cut.len() => cut[..=i].to_string(),
                    _ => cut,
                };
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
        a.rows(&Ctx { now, decided: &HashMap::new() })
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
    fn items_read_as_sentences() {
        let ask = Row::Approve { id: "q".into(), worker: "claude.x".into(), tool: "request_approval".into(), detail: "Deploy now?".into() };
        assert_eq!(sentence(&ask, 0).0, "claude.x asks you something");
        let call = Row::Approve { id: "q".into(), worker: "claude.x".into(), tool: "Bash".into(), detail: "git push".into() };
        assert_eq!(sentence(&call, 0).0, "claude.x wants to run a command");
        let review = Row::Review { label: "agent/receipts".into(), hunks: 1, note: String::new(), when: 0 };
        assert_eq!(sentence(&review, 0).0, "agent/receipts has 1 change to review");
        let running = Row::Task { id: "t".into(), worker: "w".into(), state: "running".into(), note: String::new(), when: 100 };
        assert_eq!(sentence(&running, 100 + 12 * 60), ("w is working".to_string(), "12 min".to_string()));
        let failed = Row::Task { id: "t".into(), worker: "w".into(), state: "failed".into(), note: String::new(), when: 100 };
        assert_eq!(sentence(&failed, 100 + 3 * 3600), ("w failed".to_string(), "3 h ago".to_string()));
        // Two failures of one worker tell apart by why.
        let why = Row::Task { id: "t".into(), worker: "w".into(), state: "failed".into(), note: "NOT DONE: the tag needs confirmation".into(), when: 100 };
        assert_eq!(sentence(&why, 100).0, "w failed: the tag needs confirmation");
    }

    #[test]
    fn a_tool_request_reads_as_its_command_or_change() {
        let (body, facts) = request_text(r#"{"command":"printf '1.0.0\\n' > VERSION","description":"Write 1.0.0 to the VERSION file"}"#);
        assert_eq!(body, r"printf '1.0.0\n' > VERSION");
        assert_eq!(facts, [("Why", "Write 1.0.0 to the VERSION file".to_string())]);
        let (body, facts) = request_text(r#"{"file_path":"/p/a.rs","old_string":"let a = 1;","new_string":"let a = 2;"}"#);
        assert_eq!(body, "- let a = 1;\n+ let a = 2;\n");
        assert_eq!(facts, [("File", "/p/a.rs".to_string())]);
        assert_eq!(request_text("Deploy now?").0, "Deploy now?");
    }

    #[test]
    fn the_view_says_enough_to_answer() {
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
        let v = a.view(&r[1], &Ctx { now, decided: &HashMap::new() });
        assert_eq!(v.title, "here wants to run a command");
        assert_eq!(v.body, "git push origin feat/x --force-with-lease", "the whole command, not the cut one");
        let fact = |k: &str| v.facts.iter().find(|(l, _)| *l == k).map(|(_, f)| f.as_str());
        assert_eq!((fact("In"), fact("For"), fact("Branch")), (Some("/p/codeos"), Some("Release CodeOS 0.4.52"), Some("feat/x")));
        assert_eq!(v.keys, [("y", "Allow"), ("n", "Deny"), ("a", "Allow for this task")]);
        // A review offers only what works on it.
        a.branches.push(Branch { label: "agent/r".into(), worktree: true, hunks: vec![1], when: now });
        let r = rows(&a, now);
        let review = r.iter().find(|r| matches!(r, Row::Review { .. })).unwrap();
        assert_eq!(a.view(review, &Ctx { now, decided: &HashMap::new() }).keys, [("Enter", "Open the review")]);
    }

    #[test]
    fn control_characters_never_reach_the_screen() {
        assert_eq!(wrap("printf '1.0.0\r' > V\tX\u{1b}[2J", 40), ["printf '1.0.0", "' > V X[2J"]);
        assert_eq!(fit("a\nb", 10), "a b");
        assert_eq!(wrap("/private/tmp/scratchpad/attn-demo2/shop", 30), ["/private/tmp/scratchpad/", "attn-demo2/shop"]);
    }

    #[test]
    fn long_text_wraps_between_words_with_long_words_broken() {
        assert_eq!(wrap("git push origin feat/attention-pane", 16), ["git push origin", "feat/", "attention-pane"]);
        assert_eq!(wrap("abcdefghijklmnopqrstu", 10), ["abcdefghij", "klmnopqrst", "u"]);
        assert_eq!(wrap("one two\n\nthree", 20), ["one two", "", "three"]);
    }

    #[test]
    fn a_result_is_summed_up_by_its_reason_or_first_words() {
        assert_eq!(summary("```\nfcf3702 receipt\n```\n\nNOT DONE: --all shows no branches"), "NOT DONE: --all shows no branches");
        assert_eq!(summary("```\nfcf3702 receipt printer\n```"), "fcf3702 receipt printer");
        assert_eq!(summary("## Done\nAll good"), "Done");
        assert_eq!(summary(""), "");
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
        // Every project's items show, each named by its repo.
        assert_eq!(keys(&r), ["Needs you 2", "a:q1", "t:f", "Working now 2", "t:o", "t:r", "Finished today 1", "t:d"]);
        assert_eq!(a.repo_of_row(&r[1], Path::new("/p/codeos")), "other");
        assert_eq!(a.repo_of_row(&r[5], Path::new("/p/codeos")), "codeos");
        assert!(matches!(&r[2], Row::Task { note, .. } if note == "NOT DONE: no Slack token"));
        assert!(matches!(&r[5], Row::Task { note, .. } if note == "Bash: cargo test"));
        // A failed task looked at moves to done.
        a.seen.insert("f".into());
        assert_eq!(keys(&rows(&a, now)), ["Needs you 1", "a:q1", "Working now 2", "t:o", "t:r", "Finished today 2", "t:f", "t:d"]);
    }

    #[test]
    fn a_task_and_its_branch_are_one_row() {
        let now = 100_000;
        let mut a = pane();
        a.tasks.insert("t".into(), Task { branch: "feat/x".into(), ..task("t", "here", "running", now - 60) });
        a.branches.push(Branch { label: "feat/x".into(), worktree: true, hunks: vec![1, 2, 3], when: now - 60 });
        assert_eq!(keys(&rows(&a, now)), ["Needs you 0", "· Nothing needs you right now.", "Working now 1", "t:t"]);
        // Once it ends, the branch is the row, and the task leaves done.
        a.tasks.get_mut("t").unwrap().state = "done".into();
        let r = rows(&a, now);
        assert_eq!(keys(&r), ["Needs you 1", "r:feat/x", "Working now 0", "· No agent is working."]);
        assert!(matches!(&r[1], Row::Review { hunks: 3, note, .. } if note.starts_with("task done")));
        // Hunks decided in its review tab drop out; with none left it is done.
        let decided = HashMap::from([("feat/x".to_string(), HashSet::from([1, 2]))]);
        let r = a.rows(&Ctx { now, decided: &decided });
        assert!(matches!(&r[1], Row::Review { hunks: 1, .. }));
        let decided = HashMap::from([("feat/x".to_string(), HashSet::from([1, 2, 3]))]);
        let r = a.rows(&Ctx { now, decided: &decided });
        assert_eq!(keys(&r), ["Needs you 0", "· Nothing needs you right now.", "Working now 0", "· No agent is working.", "Finished today 1", "t:t"]);
    }

    #[test]
    fn old_branches_without_a_task_are_not_news() {
        let now = 100 * DAY;
        let mut a = pane();
        a.branches.push(Branch { label: "old".into(), worktree: false, hunks: vec![1], when: now - 30 * DAY });
        a.branches.push(Branch { label: "fresh".into(), worktree: false, hunks: vec![1], when: now - DAY });
        a.branches.push(Branch { label: "wt".into(), worktree: true, hunks: vec![1], when: now - 30 * DAY });
        assert_eq!(keys(&rows(&a, now))[..3], ["Needs you 2", "r:fresh", "r:wt"]);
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
        assert_eq!(a.take(Msg::Answered(Err("only a person may answer (human_only)".into()))).unwrap(), "FleetOS did not take the answer from here (only a person may answer (human_only)). Answer it in fleetos console.");
        a.take(Msg::Down("FleetOS is not running".into(), None));
        assert_eq!(keys(&rows(&a, 100))[2..4], ["Working now 0", "· FleetOS is not running, so agent tasks can't be shown."]);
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

    #[test]
    fn the_inbox_draws_side_by_side_when_wide_and_stacked_when_narrow() {
        let dir = std::env::temp_dir().join(format!("codeos-inbox-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(dir.clone(), None, crate::keymap::Keymap::defaults(), Vec::new(), crate::config::Config::for_tests());
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        app.attention.tasks.insert("t".into(), Task { prompt: "Write the version file".into(), ..task("t", "claude.shop", "awaiting_approval", now) });
        app.attention.approvals.push(Approval {
            request_id: "q".into(),
            worker: "claude.shop".into(),
            task: "t".into(),
            tool: "Bash".into(),
            detail: String::new(),
            full: r#"{"command":"printf '1.0.0' > VERSION","description":"Write the version"}"#.into(),
            approvals: "human".into(),
        });
        app.attention.open = true;
        let screen = |app: &mut App, w: u16, h: u16| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            term.draw(|f| crate::ui::draw(f, app)).unwrap();
            let buf = term.backend().buffer().clone();
            (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>().join("\n")
        };
        let wide = screen(&mut app, 160, 30);
        println!("{wide}");
        let row = wide.lines().find(|l| l.contains("wants to run a command")).unwrap();
        assert!(row.contains("│ claude.shop wants to run a command"), "the item beside the list: {row}");
        assert!(wide.contains("printf '1.0.0' > VERSION") && wide.contains("Allow for this task") && wide.contains("j k  Move"));
        let narrow = screen(&mut app, 80, 30);
        println!("{narrow}");
        assert_eq!(narrow.matches("wants to run a command").count(), 2, "list, then the item under it");
        assert!(narrow.contains("j k  Move") && narrow.contains("1 needs you · Space P"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
