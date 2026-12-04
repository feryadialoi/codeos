//! Pull request review like octo.nvim. Git: Pull Requests lists the repository's open pull
//! requests; one opens in a tab with its description, its checks, the reviews so far and its
//! diff, with the review comments under the lines they are on. `c` writes a comment on the
//! line under the cursor (kept here until the review is sent), `S` sends the review: a
//! comment, an approval or a change request, with a summary and those comments.
//!
//! Every gh call runs on a thread of its own (`App::spawn_git`): the editor keeps taking keys
//! while GitHub answers, and opening another pull request meanwhile drops the first answer.
//!
//! Where pull requests come from is a `Source`: GitHub through the gh command today; another
//! host (Bitbucket) is one more implementation of the same few calls.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::app::App;
use crate::gitview::{Done as GitDone, Entry, Side, View, diff_location, hunk_starts};
use crate::palette::{Item, Mode, Palette, Target};

/// One open pull request, as the list shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub author: String,
    /// "approved", "changes requested", "review required" or "".
    pub review: String,
    pub draft: bool,
    pub branch: String,
}

/// A review comment on a line of the diff. `line` is None when the line is no longer in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub path: String,
    pub side: Side,
    pub line: Option<u64>,
    pub body: String,
    pub author: String,
}

/// Everything a pull request's tab shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Detail {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub author: String,
    pub state: String,
    pub base: String,
    pub head: String,
    pub url: String,
    /// The commit the review is about.
    pub head_oid: String,
    pub review: String,
    /// Each check's name and how it ended (or where it is).
    pub checks: Vec<(String, String)>,
    /// Each review so far: author, state, summary.
    pub reviews: Vec<(String, String, String)>,
    pub diff: String,
    pub notes: Vec<Note>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Comment,
    Approve,
    RequestChanges,
}

impl Verdict {
    pub const ALL: [Verdict; 3] = [Verdict::Comment, Verdict::Approve, Verdict::RequestChanges];

    pub fn label(self) -> &'static str {
        match self {
            Verdict::Comment => "Comment",
            Verdict::Approve => "Approve",
            Verdict::RequestChanges => "Request changes",
        }
    }

    /// The name GitHub's API gives it.
    pub fn event(self) -> &'static str {
        match self {
            Verdict::Comment => "COMMENT",
            Verdict::Approve => "APPROVE",
            Verdict::RequestChanges => "REQUEST_CHANGES",
        }
    }
}

/// A review to send: what it says overall, and the comments on lines.
#[derive(Clone, Debug, PartialEq)]
pub struct Review {
    pub verdict: Verdict,
    pub body: String,
    pub comments: Vec<Note>,
}

/// Where pull requests come from. Its calls run on other threads.
pub trait Source: Send + Sync {
    fn list(&self) -> Result<Vec<PullRequest>, String>;
    fn detail(&self, number: u64) -> Result<Detail, String>;
    /// Sends a review on `commit` of pull request `number`.
    fn submit(&self, number: u64, commit: &str, review: &Review) -> Result<(), String>;
    /// Checks the pull request's branch out in the working tree.
    fn checkout(&self, number: u64) -> Result<(), String>;
}

/// GitHub, through the gh command, for the repository in `dir`.
pub struct GitHub {
    pub dir: PathBuf,
}

fn gh(dir: &Path, args: &[&str], input: Option<&[u8]>) -> Result<String, String> {
    let mut child = Command::new("gh")
        .current_dir(dir)
        .args(args)
        .env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1")
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { "gh is not installed: brew install gh, then gh auth login".to_string() } else { e.to_string() })?;
    if let (Some(bytes), Some(mut stdin)) = (input, child.stdin.take()) {
        stdin.write_all(bytes).map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() { "gh failed".into() } else { err })
    }
}

/// "approved" for GitHub's APPROVED, and so on.
fn review_words(decision: &str) -> String {
    decision.to_lowercase().replace('_', " ")
}

/// `gh pr list --json number,title,author,reviewDecision,isDraft,headRefName`.
pub fn parse_list(out: &str) -> Result<Vec<PullRequest>, String> {
    let v: Value = serde_json::from_str(out).map_err(|e| e.to_string())?;
    let s = |p: &Value, k: &str| p[k].as_str().unwrap_or("").to_string();
    Ok(v.as_array()
        .map(|list| {
            list.iter()
                .map(|p| PullRequest {
                    number: p["number"].as_u64().unwrap_or(0),
                    title: s(p, "title"),
                    author: p["author"]["login"].as_str().unwrap_or("").to_string(),
                    review: review_words(&s(p, "reviewDecision")),
                    draft: p["isDraft"].as_bool().unwrap_or(false),
                    branch: s(p, "headRefName"),
                })
                .collect()
        })
        .unwrap_or_default())
}

/// How one entry of `statusCheckRollup` ended: a check run's conclusion (its status while it
/// runs), or a status context's state.
fn check_result(c: &Value) -> (String, String) {
    let name = c["name"].as_str().or(c["context"].as_str()).unwrap_or("check").to_string();
    let result = match c["conclusion"].as_str().filter(|s| !s.is_empty()) {
        Some(done) => done,
        None => c["state"].as_str().or(c["status"].as_str()).unwrap_or("PENDING"),
    };
    (name, result.to_string())
}

/// `gh pr view --json ...` and the diff and comments read beside it.
pub fn parse_detail(view: &str, diff: String, comments: &str) -> Result<Detail, String> {
    let v: Value = serde_json::from_str(view).map_err(|e| e.to_string())?;
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let checks = v["statusCheckRollup"].as_array().map(|a| a.iter().map(check_result).collect()).unwrap_or_default();
    let reviews = v["reviews"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|r| (r["author"]["login"].as_str().unwrap_or("").to_string(), review_words(r["state"].as_str().unwrap_or("")), r["body"].as_str().unwrap_or("").to_string()))
                .collect()
        })
        .unwrap_or_default();
    Ok(Detail {
        number: v["number"].as_u64().unwrap_or(0),
        title: s("title"),
        body: s("body"),
        author: v["author"]["login"].as_str().unwrap_or("").to_string(),
        state: s("state"),
        base: s("baseRefName"),
        head: s("headRefName"),
        url: s("url"),
        head_oid: s("headRefOid"),
        review: review_words(&s("reviewDecision")),
        checks,
        reviews,
        diff,
        notes: parse_notes(comments),
    })
}

/// Review comments, one JSON object a line (`gh api --paginate --jq '.[] | {...}'`).
pub fn parse_notes(out: &str) -> Vec<Note> {
    out.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .map(|c| Note {
            path: c["path"].as_str().unwrap_or("").to_string(),
            side: if c["side"].as_str() == Some("LEFT") { Side::Old } else { Side::New },
            line: c["line"].as_u64(),
            body: c["body"].as_str().unwrap_or("").to_string(),
            author: c["user"].as_str().unwrap_or("").to_string(),
        })
        .collect()
}

/// The body GitHub's "create a review" call takes.
pub fn review_payload(commit: &str, review: &Review) -> Value {
    let comments: Vec<Value> = review
        .comments
        .iter()
        .map(|n| json!({ "path": n.path, "line": n.line, "side": if n.side == Side::Old { "LEFT" } else { "RIGHT" }, "body": n.body }))
        .collect();
    json!({ "commit_id": commit, "body": review.body, "event": review.verdict.event(), "comments": comments })
}

impl Source for GitHub {
    fn list(&self) -> Result<Vec<PullRequest>, String> {
        parse_list(&gh(&self.dir, &["pr", "list", "--limit", "100", "--json", "number,title,author,reviewDecision,isDraft,headRefName"], None)?)
    }

    fn detail(&self, number: u64) -> Result<Detail, String> {
        let n = number.to_string();
        let fields = "number,title,body,author,state,headRefName,baseRefName,reviewDecision,statusCheckRollup,headRefOid,url,reviews";
        let path = format!("repos/{{owner}}/{{repo}}/pulls/{n}/comments");
        let jq = ".[] | {path, line, side, body, user: .user.login}";
        // Three calls, each a round trip to GitHub: side by side.
        let (view, diff, comments) = std::thread::scope(|s| {
            let view = s.spawn(|| gh(&self.dir, &["pr", "view", &n, "--json", fields], None));
            let diff = s.spawn(|| gh(&self.dir, &["pr", "diff", &n, "--color", "never"], None));
            let comments = s.spawn(|| gh(&self.dir, &["api", "--paginate", &path, "--jq", jq], None));
            let join = |h: std::thread::ScopedJoinHandle<'_, Result<String, String>>| h.join().unwrap_or_else(|_| Err("gh failed".into()));
            (join(view), join(diff), join(comments))
        });
        parse_detail(&view?, diff?, &comments.unwrap_or_default())
    }

    fn submit(&self, number: u64, commit: &str, review: &Review) -> Result<(), String> {
        let path = format!("repos/{{owner}}/{{repo}}/pulls/{number}/reviews");
        let body = review_payload(commit, review).to_string();
        gh(&self.dir, &["api", "--method", "POST", &path, "--input", "-"], Some(body.as_bytes())).map(|_| ())
    }

    fn checkout(&self, number: u64) -> Result<(), String> {
        gh(&self.dir, &["pr", "checkout", &number.to_string()], None).map(|_| ())
    }
}

/// A diff with lines put in under the lines they are about: `notes(file, side, line)` gives
/// what goes under each one.
pub fn annotate(diff: &str, mut notes: impl FnMut(&str, Side, usize) -> Vec<String>) -> String {
    let mut out = String::new();
    let mut rel = String::new();
    let (mut old, mut new) = (0, 0);
    for l in diff.lines() {
        out.push_str(l);
        out.push('\n');
        if let Some(r) = l.strip_prefix("diff --git ") {
            rel = r.split_once(" b/").map(|(_, b)| b.to_string()).unwrap_or_default();
            continue;
        }
        if l.starts_with("@@") {
            if let Some((o, n)) = hunk_starts(l) {
                (old, new) = (o, n);
            }
            continue;
        }
        if l.starts_with("+++") || l.starts_with("---") {
            continue;
        }
        let at = match l.chars().next() {
            Some('-') => {
                old += 1;
                Some((Side::Old, old - 1))
            }
            Some('+') => {
                new += 1;
                Some((Side::New, new - 1))
            }
            Some(' ') => {
                old += 1;
                new += 1;
                Some((Side::New, new - 1))
            }
            _ => None,
        };
        if let Some((side, n)) = at {
            for note in notes(&rel, side, n) {
                out.push_str(&note);
                out.push('\n');
            }
            // A context line is on both sides; a note on its old side shows too.
            if l.starts_with(' ') {
                for note in notes(&rel, Side::Old, old - 1) {
                    out.push_str(&note);
                    out.push('\n');
                }
            }
        }
    }
    out
}

/// A note as `#` lines under its line.
fn note_lines(n: &Note) -> Vec<String> {
    let mut out = Vec::new();
    for (i, l) in n.body.trim_end().lines().enumerate() {
        out.push(if i == 0 { format!("# ▸ {}: {l}", n.author) } else { format!("#   {l}") });
    }
    if out.is_empty() {
        out.push(format!("# ▸ {}", n.author));
    }
    out
}

/// The files a diff changes, with a letter each, as `git diff --name-status` would.
fn name_status(diff: &str) -> String {
    let mut out = String::new();
    for f in crate::review::split(diff) {
        let h = f.header.join("\n");
        let letter = if h.contains("\nnew file") {
            'A'
        } else if h.contains("\ndeleted file") {
            'D'
        } else if h.contains("\nrename from") {
            'R'
        } else {
            'M'
        };
        out.push_str(&format!("{letter}\t{}\n", f.rel));
    }
    out
}

/// The pull request's tab: what it is, its checks and reviews, then its diff with the
/// comments (and the ones waiting to be sent) under their lines.
pub fn render(d: &Detail, pending: &[Note]) -> String {
    let mut heading = vec![
        format!("PR #{}: {}", d.number, d.title),
        format!("{} wants to merge {} into {} · {}{}", d.author, d.head, d.base, d.state.to_lowercase(), if d.review.is_empty() { String::new() } else { format!(" · {}", d.review) }),
        d.url.clone(),
    ];
    if !d.body.trim().is_empty() {
        heading.push(String::new());
        heading.extend(d.body.trim().lines().map(|l| format!("  {}", l.trim_end())));
    }
    heading.push(String::new());
    let passed = d.checks.iter().filter(|(_, r)| matches!(r.as_str(), "SUCCESS" | "NEUTRAL" | "SKIPPED")).count();
    let failed: Vec<&(String, String)> = d.checks.iter().filter(|(_, r)| matches!(r.as_str(), "FAILURE" | "ERROR" | "CANCELLED" | "TIMED_OUT" | "ACTION_REQUIRED" | "STARTUP_FAILURE")).collect();
    let waiting = d.checks.len() - passed - failed.len();
    if d.checks.is_empty() {
        heading.push("Checks: none".into());
    } else {
        heading.push(format!("Checks: {passed} passed, {} failed, {waiting} pending", failed.len()));
        for (name, result) in &d.checks {
            let mark = match result.as_str() {
                "SUCCESS" | "NEUTRAL" | "SKIPPED" => continue,
                r if failed.iter().any(|(_, f)| f == r) => "✗",
                _ => "…",
            };
            heading.push(format!("  {mark} {name} ({})", review_words(result)));
        }
    }
    let reviews: Vec<&(String, String, String)> = d.reviews.iter().filter(|(_, s, b)| s != "commented" || !b.trim().is_empty()).collect();
    if !reviews.is_empty() {
        heading.push(String::new());
        heading.push("Reviews:".into());
        for (who, state, body) in reviews {
            let first = body.lines().find(|l| !l.trim().is_empty() && !l.trim_start().starts_with("<!--")).unwrap_or("");
            heading.push(if first.is_empty() { format!("  {who} {state}") } else { format!("  {who} {state}: {}", first.trim()) });
        }
    }
    let gone: Vec<&Note> = d.notes.iter().filter(|n| n.line.is_none()).collect();
    if !gone.is_empty() {
        heading.push(String::new());
        heading.push("Comments on lines no longer in the diff:".into());
        for n in gone {
            heading.push(format!("  ▸ {} on {}: {}", n.author, n.path, n.body.lines().next().unwrap_or("")));
        }
    }
    if !pending.is_empty() {
        heading.push(String::new());
        heading.push(format!("{} comments wait for your review (S sends them)", pending.len()));
    }
    let mut by_line: HashMap<(String, Side, u64), Vec<&Note>> = HashMap::new();
    for n in d.notes.iter().chain(pending) {
        if let Some(line) = n.line {
            by_line.entry((n.path.clone(), n.side, line)).or_default().push(n);
        }
    }
    let diff = annotate(&d.diff, |rel, side, n| {
        by_line.get(&(rel.to_string(), side, n as u64)).map(|list| list.iter().flat_map(|n| note_lines(n)).collect()).unwrap_or_default()
    });
    crate::gitview::view_text(&heading, &name_status(&d.diff), &diff, "c comment on a line · S submit review · r refresh · Enter on a file: its diff")
}

/// The pull request side of the git state: where they come from, the ones open in tabs,
/// and the comments written but not sent yet.
#[derive(Default)]
pub struct State {
    /// None: GitHub, made for the repository when first needed.
    pub source: Option<Arc<dyn Source>>,
    pub open: HashMap<u64, Detail>,
    pub pending: HashMap<u64, Vec<Note>>,
    /// The line a comment is being written for.
    commenting: Option<(u64, Note)>,
    /// The verdict picked for the review whose summary is being written.
    reviewing: Option<(u64, Verdict)>,
    /// The list was opened to check a pull request out.
    checking_out: bool,
}

/// What a gh call brings back.
pub enum Done {
    List(bool, Result<Vec<PullRequest>, String>),
    Detail(u64, Result<Box<Detail>, String>),
    /// The review sent, and how many of the waiting comments went with it.
    Submitted(u64, Verdict, usize, Result<(), String>),
    CheckedOut(u64, Result<(), String>),
}

/// The last line of gh's error, which says what went wrong.
fn last_line(e: &str) -> &str {
    e.lines().last().unwrap_or("")
}

impl App {
    fn pr_source(&mut self) -> Option<Arc<dyn Source>> {
        let top = self.git.top.clone()?;
        Some(self.gitv.pr.source.get_or_insert_with(|| Arc::new(GitHub { dir: top })).clone())
    }

    /// Git: Pull Requests (or, to check one out, Git: Check Out Pull Request).
    pub fn pull_requests(&mut self, checkout: bool) {
        // In a pull request's tab, checking out takes that one.
        if checkout && let Some(View::Pr(n)) = self.git_view_here() {
            self.pr_checkout(n);
            return;
        }
        let Some(source) = self.pr_source() else {
            self.message = Some("Not a Git repository".into());
            return;
        };
        self.spawn_git("view", Some("Loading pull requests…".into()), move || GitDone::Pr(Done::List(checkout, source.list())));
    }

    /// A gh call's answer arrived.
    pub(crate) fn apply_pr_done(&mut self, d: Done) {
        match d {
            Done::List(_, Err(e)) => self.message = Some(format!("Can't list pull requests: {}", last_line(&e))),
            Done::List(_, Ok(list)) if list.is_empty() => self.message = Some("No open pull requests".into()),
            Done::List(checkout, Ok(list)) => {
                let items = list
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let state = if p.draft { "draft".to_string() } else if p.review.is_empty() { "no review".into() } else { p.review.clone() };
                        Item { label: format!("#{} {}", p.number, p.title), detail: format!("{} · {state}", p.author), target: Target::Git(i) }
                    })
                    .collect();
                self.gitv.entries = list.into_iter().map(Entry::Pr).collect();
                self.gitv.forget_preview();
                self.gitv.pr.checking_out = checkout;
                self.palette = Some(Palette::new(Mode::PullRequests, items, String::new()));
            }
            Done::Detail(number, Err(e)) => self.message = Some(format!("Can't read #{number}: {}", last_line(&e))),
            Done::Detail(number, Ok(d)) => {
                self.gitv.pr.open.insert(number, *d);
                self.show_pr(number);
            }
            Done::Submitted(number, verdict, sent, result) => match result {
                Ok(()) => {
                    // Comments written while it was on its way still wait.
                    if let Some(list) = self.gitv.pr.pending.get_mut(&number) {
                        list.drain(..sent.min(list.len()));
                    }
                    self.open_pr(number, true);
                    self.message = Some(format!("Review sent to #{number}: {} with {sent} comments", verdict.label()));
                }
                Err(e) => self.message = Some(format!("Review not sent (your comments are kept): {}", last_line(&e))),
            },
            Done::CheckedOut(number, Ok(())) => {
                self.after_checkout();
                let branch = self.branch.clone().unwrap_or_default();
                self.tell(format!("Checked out #{number} on {branch}"));
            }
            Done::CheckedOut(_, Err(e)) => self.message = Some(crate::branches::refusal(&e, "checked out")),
        }
    }

    /// Enter in the pull request list: opens it, or checks it out.
    pub fn pr_list_accept(&mut self, target: Option<usize>) {
        let Some(Entry::Pr(p)) = target.and_then(|i| self.gitv.entries.get(i).cloned()) else { return };
        self.palette = None;
        if std::mem::take(&mut self.gitv.pr.checking_out) {
            self.pr_checkout(p.number);
        } else {
            self.open_pr(p.number, true);
        }
    }

    /// Reads a pull request (again, when `fetch`) and shows it in its tab.
    pub fn open_pr(&mut self, number: u64, fetch: bool) {
        if !fetch && self.gitv.pr.open.contains_key(&number) {
            self.show_pr(number);
            return;
        }
        let Some(source) = self.pr_source() else { return };
        self.spawn_git("view", Some(format!("Loading #{number}…")), move || GitDone::Pr(Done::Detail(number, source.detail(number).map(Box::new))));
    }

    /// The tab of a pull request already read.
    fn show_pr(&mut self, number: u64) {
        let Some(d) = self.gitv.pr.open.get(&number) else { return };
        let pending = self.gitv.pr.pending.get(&number).cloned().unwrap_or_default();
        let text = render(d, &pending);
        let title = format!("PR #{number}");
        let first = !self.tabs.iter().any(|e| e.file.title.as_deref() == Some(&title));
        self.show_view(&title, &text, View::Pr(number), first.then_some(0));
    }

    /// `c` in a pull request's tab: a comment on the line under the cursor.
    pub fn pr_comment_prompt(&mut self, number: u64) {
        let Some(e) = self.current() else { return };
        let Some((path, side, line)) = diff_location(&e.file.text.to_string(), e.line_of(e.cursor)) else {
            self.message = Some("Put the cursor on a line of the diff to comment on it".into());
            return;
        };
        let note = Note { path, side, line: Some(line as u64), body: String::new(), author: "you (pending)".into() };
        self.gitv.pr.commenting = Some((number, note));
        self.palette = Some(Palette::new(Mode::PrComment, Vec::new(), String::new()));
    }

    /// Enter in the comment prompt: the comment waits, shown under its line, for the review.
    pub fn pr_comment(&mut self, text: &str) {
        let Some((number, mut note)) = self.gitv.pr.commenting.take() else { return };
        if text.trim().is_empty() {
            self.message = Some("Empty comment: nothing kept".into());
            return;
        }
        note.body = text.trim().to_string();
        let at = format!("{}:{}", note.path, note.line.unwrap_or(0));
        let list = self.gitv.pr.pending.entry(number).or_default();
        list.push(note);
        let n = list.len();
        self.show_pr(number);
        self.message = Some(format!("Comment on {at} kept; S sends it with your review ({n} waiting)"));
    }

    /// `S` in a pull request's tab: what the review says (comment, approve, request changes).
    pub fn pr_verdict_picker(&mut self, number: u64) {
        let waiting = self.gitv.pr.pending.get(&number).map_or(0, Vec::len);
        let items = Verdict::ALL
            .iter()
            .enumerate()
            .map(|(i, v)| Item { label: v.label().to_string(), detail: if waiting > 0 { format!("with {waiting} comments") } else { String::new() }, target: Target::Git(i) })
            .collect();
        self.gitv.entries = Verdict::ALL.iter().map(|v| Entry::Verdict(number, *v)).collect();
        self.gitv.forget_preview();
        self.palette = Some(Palette::new(Mode::PrVerdict, items, String::new()));
    }

    /// Enter on a verdict: its summary next.
    pub fn pr_verdict_accept(&mut self, target: Option<usize>) {
        let Some(Entry::Verdict(number, v)) = target.and_then(|i| self.gitv.entries.get(i).cloned()) else { return };
        self.gitv.pr.reviewing = Some((number, v));
        self.palette = Some(Palette::new(Mode::PrReviewBody, Vec::new(), String::new()));
    }

    /// Enter on the summary: the review goes to the pull request with the waiting comments.
    pub fn pr_submit(&mut self, body: &str) {
        let Some((number, verdict)) = self.gitv.pr.reviewing.take() else { return };
        if self.gitv.running("submit") {
            self.message = Some("A review is still on its way: try again when it is sent".into());
            return;
        }
        let comments = self.gitv.pr.pending.get(&number).cloned().unwrap_or_default();
        let body = body.trim().to_string();
        // GitHub wants a summary with a comment or a change request; an approval may be bare.
        if body.is_empty() && verdict != Verdict::Approve {
            self.message = Some(format!("{} needs a summary: nothing sent", verdict.label()));
            return;
        }
        let Some(commit) = self.gitv.pr.open.get(&number).map(|d| d.head_oid.clone()) else { return };
        let Some(source) = self.pr_source() else { return };
        let sent = comments.len();
        let review = Review { verdict, body, comments };
        self.spawn_git("submit", Some(format!("Sending your review to #{number}…")), move || {
            GitDone::Pr(Done::Submitted(number, verdict, sent, source.submit(number, &commit, &review)))
        });
    }

    /// Git: Check Out Pull Request: its branch in the working tree, refused like a branch
    /// switch when changes would be overwritten.
    pub fn pr_checkout(&mut self, number: u64) {
        if self.gitv.running("checkout") {
            self.message = Some("A checkout is still running".into());
            return;
        }
        if !self.unsaved_guard("checking out a pull request") {
            return;
        }
        let Some(source) = self.pr_source() else { return };
        self.spawn_git("checkout", Some(format!("Checking out #{number}…")), move || GitDone::Pr(Done::CheckedOut(number, source.checkout(number))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitview::tests::{app_in, keys, repo, settle, text};
    use std::sync::{Arc, Mutex};

    const DIFF: &str = "diff --git a/a.rs b/a.rs\nindex 1..2 100644\n--- a/a.rs\n+++ b/a.rs\n@@ -3,3 +3,4 @@\n c\n-d\n+D\n+E\n e\ndiff --git a/b.rs b/b.rs\nnew file mode 100644\n--- /dev/null\n+++ b/b.rs\n@@ -0,0 +1 @@\n+b\n";

    #[test]
    fn annotate_puts_notes_under_their_lines_and_keeps_locations() {
        let text = annotate(DIFF, |rel, side, n| match (rel, side, n) {
            ("a.rs", Side::New, 5) => vec!["# ▸ on E".into()],
            ("a.rs", Side::Old, 4) => vec!["# ▸ on old d".into()],
            _ => Vec::new(),
        });
        assert!(text.contains("-d\n# ▸ on old d\n+D\n+E\n# ▸ on E\n e\n"), "{text}");
        // A line under a note still knows where it is.
        let e = text.lines().position(|l| l == " e").unwrap();
        assert_eq!(diff_location(&text, e), Some(("a.rs".into(), Side::New, 6)));
    }

    #[test]
    fn gh_output_parses() {
        let list = parse_list(r#"[{"author":{"login":"ana"},"headRefName":"fix","isDraft":false,"number":7,"reviewDecision":"CHANGES_REQUESTED","title":"Fix it"}]"#).unwrap();
        assert_eq!(list[0], PullRequest { number: 7, title: "Fix it".into(), author: "ana".into(), review: "changes requested".into(), draft: false, branch: "fix".into() });
        let view = r#"{"number":7,"title":"Fix it","body":"Why\nand how","author":{"login":"ana"},"state":"OPEN","headRefName":"fix","baseRefName":"main","reviewDecision":"","headRefOid":"abc","url":"https://x/7",
            "statusCheckRollup":[{"__typename":"CheckRun","name":"lint","status":"COMPLETED","conclusion":"FAILURE"},{"__typename":"CheckRun","name":"test","status":"IN_PROGRESS","conclusion":""},{"__typename":"StatusContext","context":"ci","state":"SUCCESS"}],
            "reviews":[{"author":{"login":"bo"},"state":"APPROVED","body":""}]}"#;
        let notes = "{\"body\":\"why D?\",\"line\":5,\"path\":\"a.rs\",\"side\":\"RIGHT\",\"user\":\"bo\"}\n{\"body\":\"old one\",\"line\":null,\"path\":\"a.rs\",\"side\":\"RIGHT\",\"user\":\"cy\"}\n";
        let d = parse_detail(view, DIFF.into(), notes).unwrap();
        assert_eq!(d.checks, vec![("lint".into(), "FAILURE".into()), ("test".into(), "IN_PROGRESS".into()), ("ci".into(), "SUCCESS".into())]);
        assert_eq!(d.notes[1].line, None);
        let t = render(&d, &[]);
        assert!(t.starts_with("# PR #7: Fix it\n# ana wants to merge fix into main · open\n# https://x/7\n#\n#   Why\n#   and how\n#\n# Checks: 1 passed, 1 failed, 1 pending\n#   ✗ lint (failure)\n#   … test (in progress)\n#\n# Reviews:\n#   bo approved\n#\n# Comments on lines no longer in the diff:\n#   ▸ cy on a.rs: old one\n"), "{t}");
        assert!(t.contains("#   M  a.rs\n#   A  b.rs\n"), "{t}");
        assert!(t.contains("+E\n# ▸ bo: why D?\n e\n"), "{t}");
    }

    #[test]
    fn review_payload_is_what_github_takes() {
        let review = Review {
            verdict: Verdict::RequestChanges,
            body: "Almost".into(),
            comments: vec![Note { path: "a.rs".into(), side: Side::Old, line: Some(4), body: "keep d".into(), author: "you".into() }],
        };
        assert_eq!(
            review_payload("abc", &review),
            json!({ "commit_id": "abc", "body": "Almost", "event": "REQUEST_CHANGES", "comments": [{ "path": "a.rs", "line": 4, "side": "LEFT", "body": "keep d" }] })
        );
    }

    /// A source with one pull request that keeps what is sent to it: nothing reaches GitHub.
    struct Fake {
        sent: Arc<Mutex<Vec<(u64, String, Review)>>>,
        checked_out: Arc<Mutex<Vec<u64>>>,
    }

    impl Source for Fake {
        fn list(&self) -> Result<Vec<PullRequest>, String> {
            Ok(vec![PullRequest { number: 7, title: "Fix it".into(), author: "ana".into(), review: "review required".into(), draft: false, branch: "fix".into() }])
        }
        fn detail(&self, number: u64) -> Result<Detail, String> {
            if number == 1 {
                std::thread::sleep(std::time::Duration::from_millis(400));
            }
            let notes = vec![Note { path: "a.rs".into(), side: Side::New, line: Some(5), body: "why E?".into(), author: "bo".into() }];
            let notes = if self.sent.lock().unwrap().is_empty() { notes } else { Vec::new() };
            Ok(Detail { number, title: "Fix it".into(), author: "ana".into(), state: "OPEN".into(), base: "main".into(), head: "fix".into(), head_oid: "abc123".into(), diff: DIFF.into(), notes, ..Default::default() })
        }
        fn submit(&self, number: u64, commit: &str, review: &Review) -> Result<(), String> {
            self.sent.lock().unwrap().push((number, commit.to_string(), review.clone()));
            Ok(())
        }
        fn checkout(&self, number: u64) -> Result<(), String> {
            self.checked_out.lock().unwrap().push(number);
            Ok(())
        }
    }

    #[test]
    fn a_review_with_line_comments_is_sent_through_the_source() {
        let dir = repo();
        let mut a = app_in(&dir, "a.txt");
        let sent = Arc::new(Mutex::new(Vec::new()));
        let checked_out = Arc::new(Mutex::new(Vec::new()));
        a.gitv.pr.source = Some(Arc::new(Fake { sent: sent.clone(), checked_out: checked_out.clone() }));
        a.run(crate::keymap::Action::PullRequests);
        settle(&mut a);
        let p = a.palette.as_ref().unwrap();
        assert_eq!(p.items[0].label, "#7 Fix it");
        assert_eq!(p.items[0].detail, "ana · review required");
        keys(&mut a, "<cr>");
        let t = text(&a);
        assert!(t.contains("+E\n# ▸ bo: why E?\n"), "{t}");
        // c on -d: a comment on the old side's line 4, kept until the review is sent.
        let d = t.lines().position(|l| l == "-d").unwrap();
        a.editor().unwrap().go_to_line(d, 0);
        keys(&mut a, "c");
        assert_eq!(a.palette.as_ref().unwrap().mode, Mode::PrComment);
        keys(&mut a, "keep d<cr>");
        assert!(text(&a).contains("-d\n# ▸ you (pending): keep d\n"), "{}", text(&a));
        assert!(sent.lock().unwrap().is_empty());
        // S: request changes, with a summary.
        keys(&mut a, "S");
        assert_eq!(a.palette.as_ref().unwrap().mode, Mode::PrVerdict);
        assert_eq!(a.palette.as_ref().unwrap().items[2].detail, "with 1 comments");
        keys(&mut a, "<c-n><c-n><cr>");
        assert_eq!(a.palette.as_ref().unwrap().mode, Mode::PrReviewBody);
        keys(&mut a, "<cr>");
        assert!(a.message.as_deref().unwrap().contains("needs a summary"), "{:?}", a.message);
        assert!(sent.lock().unwrap().is_empty());
        keys(&mut a, "S<c-n><c-n><cr>Almost there<cr>");
        let sent_now = sent.lock().unwrap().clone();
        assert_eq!(sent_now.len(), 1);
        let (n, commit, review) = &sent_now[0];
        assert_eq!((*n, commit.as_str()), (7, "abc123"));
        assert_eq!(review.verdict, Verdict::RequestChanges);
        assert_eq!(review.body, "Almost there");
        assert_eq!(review.comments, vec![Note { path: "a.rs".into(), side: Side::Old, line: Some(4), body: "keep d".into(), author: "you (pending)".into() }]);
        assert!(a.message.as_deref().unwrap().starts_with("Review sent to #7: Request changes with 1 comments"), "{:?}", a.message);
        assert!(!text(&a).contains("pending"), "{}", text(&a));
        // Checking out from the tab takes this pull request.
        a.run(crate::keymap::Action::CheckoutPullRequest);
        settle(&mut a);
        assert_eq!(*checked_out.lock().unwrap(), vec![7]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn gh_calls_do_not_hold_up_the_editor_and_a_newer_request_wins() {
        let dir = repo();
        let mut a = app_in(&dir, "a.txt");
        let fake = Fake { sent: Arc::new(Mutex::new(Vec::new())), checked_out: Arc::new(Mutex::new(Vec::new())) };
        a.gitv.pr.source = Some(Arc::new(fake));
        let started = std::time::Instant::now();
        a.open_pr(1, true);
        // #1 takes 400 ms; the call returned at once, saying what it waits for.
        assert!(started.elapsed() < std::time::Duration::from_millis(200));
        assert_eq!(a.message.as_deref(), Some("Loading #1…"));
        // Keys still work meanwhile, and the status comes back after them.
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        a.key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        a.message = None;
        a.git_jobs_poll();
        assert_eq!(a.message.as_deref(), Some("Loading #1…"));
        // Opening #7 meanwhile: #1's answer is dropped when it comes.
        a.open_pr(7, true);
        settle(&mut a);
        std::thread::sleep(std::time::Duration::from_millis(450));
        a.git_jobs_poll();
        assert_eq!(a.current().unwrap().file.title.as_deref(), Some("PR #7"));
        assert!(!a.tabs.iter().any(|e| e.file.title.as_deref() == Some("PR #1")));
        assert!(!a.gitv.pr.open.contains_key(&1));
        std::fs::remove_dir_all(&dir).ok();
    }
}
