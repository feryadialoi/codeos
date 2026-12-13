//! Agent review: what another worktree or an unmerged branch changed, as one diff in a tab,
//! with each hunk accepted into this checkout or rejected. Agents (Claude Code, Codex, ComOS
//! workers) work in their own worktrees; this is where their work comes home.
//!
//! The diff runs from where the work split off (`git merge-base HEAD <its HEAD>`) to its
//! files now, uncommitted and untracked ones included. Accepting a hunk applies it to this
//! checkout's files (nothing is staged or committed); rejecting one only hides it here. The
//! agent's own tree is never touched.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

use ropey::Rope;

use crate::app::{App, Focus};
use crate::comments::{self, Comment};
use crate::editor::Editor;
use crate::file::File;
use crate::palette::{Item, Mode, Palette, Target};
use crate::scm::git_stdin;

/// Work to review: another worktree, or a branch with no worktree.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    /// The branch name, or the worktree's folder name when it is detached.
    pub label: String,
    pub worktree: Option<PathBuf>,
    /// The commit the work is on (a worktree's HEAD, or the branch).
    pub head: String,
}

/// A source's review: what it is and the hunks already accepted or rejected.
pub struct State {
    pub source: Source,
    pub decided: HashSet<u64>,
}

/// One file of a diff: its header lines, and its hunks with the line each starts on.
#[derive(Debug, PartialEq)]
pub struct FileDiff {
    pub rel: String,
    pub start: usize,
    pub header: Vec<String>,
    pub hunks: Vec<(usize, Vec<String>)>,
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(a) == canon(b)
}

/// `git worktree list --porcelain`: (path, HEAD, branch) for each worktree.
pub fn parse_worktrees(out: &str) -> Vec<(PathBuf, String, Option<String>)> {
    let mut list = Vec::new();
    for block in out.split("\n\n") {
        let mut path = None;
        let mut head = None;
        let mut branch = None;
        for line in block.lines() {
            if let Some(p) = line.strip_prefix("worktree ") {
                path = Some(PathBuf::from(p));
            } else if let Some(h) = line.strip_prefix("HEAD ") {
                head = Some(h.to_string());
            } else if let Some(b) = line.strip_prefix("branch ") {
                branch = Some(b.trim_start_matches("refs/heads/").to_string());
            }
        }
        if let (Some(p), Some(h)) = (path, head) {
            list.push((p, h, branch));
        }
    }
    list
}

/// The other worktrees, then the local branches not merged into HEAD that no worktree has.
pub fn sources(top: &Path) -> Vec<Source> {
    let mut out = Vec::new();
    let mut taken = HashSet::new();
    let worktrees = git(top, &["worktree", "list", "--porcelain"]).map(|o| parse_worktrees(&o)).unwrap_or_default();
    for (path, head, branch) in worktrees {
        if let Some(b) = &branch {
            taken.insert(b.clone());
        }
        if same_dir(&path, top) || !path.is_dir() {
            continue;
        }
        let label = branch.unwrap_or_else(|| path.file_name().unwrap_or_default().to_string_lossy().into_owned());
        out.push(Source { label, worktree: Some(path), head });
    }
    let branches = git(top, &["for-each-ref", "--format=%(refname:short)", "--no-merged", "HEAD", "refs/heads"]).unwrap_or_default();
    for b in branches.lines().map(str::trim).filter(|b| !b.is_empty()) {
        if !taken.contains(b) {
            out.push(Source { label: b.to_string(), worktree: None, head: b.to_string() });
        }
    }
    out
}

/// What the work split off from: the merge base of HEAD and its HEAD.
fn base_of(top: &Path, source: &Source) -> Option<String> {
    git(top, &["merge-base", "HEAD", &source.head]).map(|s| s.trim().to_string())
}

/// A new, untracked file as a patch git can apply.
pub fn new_file_patch(rel: &str, bytes: &[u8]) -> String {
    let mut patch = format!("diff --git a/{rel} b/{rel}\nnew file mode 100644\n");
    let Ok(text) = std::str::from_utf8(bytes) else {
        patch.push_str(&format!("Binary files /dev/null and b/{rel} differ\n"));
        return patch;
    };
    if text.is_empty() {
        return patch;
    }
    let lines: Vec<&str> = text.lines().collect();
    patch.push_str(&format!("--- /dev/null\n+++ b/{rel}\n@@ -0,0 +1,{} @@\n", lines.len()));
    for l in &lines {
        patch.push('+');
        patch.push_str(l);
        patch.push('\n');
    }
    if !text.ends_with('\n') {
        patch.push_str("\\ No newline at end of file\n");
    }
    patch
}

/// The whole diff of a source against its base.
fn raw_diff(top: &Path, source: &Source, base: &str) -> String {
    let args = ["diff", "--no-color", "--no-ext-diff", "--no-renames", base];
    match &source.worktree {
        Some(wt) => {
            let mut diff = git(wt, &args).unwrap_or_default();
            let untracked = git(wt, &["ls-files", "--others", "--exclude-standard", "-z"]).unwrap_or_default();
            for rel in untracked.split('\0').filter(|r| !r.is_empty()) {
                if let Ok(bytes) = std::fs::read(wt.join(rel)) {
                    diff.push_str(&new_file_patch(rel, &bytes));
                }
            }
            diff
        }
        None => git(top, &["diff", "--no-color", "--no-ext-diff", "--no-renames", base, &source.head]).unwrap_or_default(),
    }
}

/// The keys of a source's hunks (`hunk_key`), for counting what is left to review.
pub fn hunks_of(top: &Path, source: &Source) -> Vec<u64> {
    let Some(base) = base_of(top, source) else { return Vec::new() };
    let mut out = Vec::new();
    for f in split(&raw_diff(top, source, &base)) {
        // A file with no hunks (binary, or only made) is decided as one, by its header.
        if f.hunks.is_empty() {
            out.push(header_key(&f));
        }
        out.extend(f.hunks.iter().map(|(_, h)| hunk_key(&f.rel, h)));
    }
    out
}

/// Splits a multi-file diff into files and hunks, with the line each starts on. Lines before
/// the first `diff --git` (the review's heading) belong to no file.
pub fn split(text: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let rel = rest.split_once(" b/").map(|(_, b)| b.to_string()).unwrap_or_else(|| rest.to_string());
            files.push(FileDiff { rel, start: i, header: vec![line.to_string()], hunks: Vec::new() });
            continue;
        }
        let Some(f) = files.last_mut() else { continue };
        // A review comment shown under a hunk: no diff line starts with #.
        if line.starts_with('#') {
            continue;
        }
        if line.starts_with("@@") {
            f.hunks.push((i, vec![line.to_string()]));
        } else if let Some((_, h)) = f.hunks.last_mut() {
            h.push(line.to_string());
        } else {
            f.header.push(line.to_string());
        }
    }
    files
}

/// A hunk's identity that survives line numbers moving: its file and its lines without the
/// `@@` line.
pub fn hunk_key(rel: &str, hunk: &[String]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    rel.hash(&mut h);
    hunk[1..].hash(&mut h);
    h.finish()
}

/// A file's key when it has no hunks (a binary or empty file): its header.
fn header_key(f: &FileDiff) -> u64 {
    hunk_key(&f.rel, &f.header)
}

fn patch_of(f: &FileDiff, hunks: &[&Vec<String>]) -> String {
    let mut patch: String = f.header.iter().map(|l| format!("{l}\n")).collect();
    for h in hunks {
        for l in h.iter() {
            patch.push_str(l);
            patch.push('\n');
        }
    }
    patch
}

/// A comment as lines under its hunk (or in the heading), each starting with `#`.
fn comment_lines(c: &Comment, place: bool) -> String {
    let state = if c.done { "done" } else { "open" };
    let at = if place { format!(" {}:{}", c.file, c.line) } else { String::new() };
    let mut out = String::new();
    for (i, l) in c.text.lines().enumerate() {
        if i == 0 {
            out.push_str(&format!("# ▸ #{}{at} {state}: {l}\n", c.id));
        } else {
            out.push_str(&format!("#   {l}\n"));
        }
    }
    if let Some(r) = &c.reply {
        out.push_str(&format!("#   agent: {r}\n"));
    }
    out
}

/// The review's text: a heading, then every file with the hunks not decided yet, each with
/// the comments made on it.
pub fn render(label: &str, what: &str, base: &str, diff: &str, decided: &HashSet<u64>, comments: &[Comment]) -> String {
    let mut body = String::new();
    let mut files = 0;
    let mut left = 0;
    let mut shown: HashSet<u32> = HashSet::new();
    for f in split(diff) {
        let hunks: Vec<&Vec<String>> = f.hunks.iter().map(|(_, h)| h).filter(|h| !decided.contains(&hunk_key(&f.rel, h))).collect();
        let open = if f.hunks.is_empty() { !decided.contains(&header_key(&f)) } else { !hunks.is_empty() };
        if !open {
            continue;
        }
        files += 1;
        left += hunks.len().max(1);
        body.push_str(&patch_of(&f, &[]));
        for h in &hunks {
            for l in h.iter() {
                body.push_str(l);
                body.push('\n');
            }
            let key = hunk_key(&f.rel, h);
            for c in comments.iter().filter(|c| c.key == key) {
                body.push_str(&comment_lines(c, false));
                shown.insert(c.id);
            }
        }
    }
    let short = &base[..base.len().min(8)];
    let mut text = format!("# Review: {label} ({what}), since {short}\n");
    if left == 0 {
        text.push_str("# Nothing left to review. r reads it again.\n");
    } else {
        text.push_str(&format!("# {left} hunks in {files} files. a accept · x reject · c comment · A X the whole file · ]c [c move · r refresh\n"));
    }
    // Comments whose hunk changed since (the agent's fix) or was decided: their place.
    let elsewhere: Vec<&Comment> = comments.iter().filter(|c| !shown.contains(&c.id) && (!c.done || c.reply.is_some())).collect();
    if !elsewhere.is_empty() {
        text.push_str("#\n# Comments on hunks that changed since:\n");
        for c in elsewhere {
            text.push_str(&comment_lines(c, true));
        }
    }
    text.push('\n');
    text.push_str(&body);
    text
}

/// What a key in the review acts on: the hunk under `line`, or its whole file.
pub struct Pick {
    pub rel: String,
    pub patch: String,
    pub keys: Vec<u64>,
    /// The one hunk picked (empty for a whole file).
    pub hunk: Vec<String>,
}

pub fn pick(text: &str, line: usize, whole_file: bool) -> Option<Pick> {
    let files = split(text);
    let f = files.iter().rev().find(|f| f.start <= line)?;
    if whole_file || f.hunks.is_empty() {
        let hunks: Vec<&Vec<String>> = f.hunks.iter().map(|(_, h)| h).collect();
        let keys = if f.hunks.is_empty() { vec![header_key(f)] } else { hunks.iter().map(|h| hunk_key(&f.rel, h)).collect() };
        return Some(Pick { rel: f.rel.clone(), patch: patch_of(f, &hunks), keys, hunk: Vec::new() });
    }
    let (_, h) = f.hunks.iter().rev().find(|(start, _)| *start <= line)?;
    Some(Pick { rel: f.rel.clone(), patch: patch_of(f, &[h]), keys: vec![hunk_key(&f.rel, h)], hunk: h.clone() })
}

impl App {
    /// The palette rows for Review Agent Work.
    pub fn review_items(&mut self) -> Vec<Item> {
        let Some(top) = self.git.top.clone() else { return Vec::new() };
        self.review_sources = sources(&top);
        self.review_sources
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let ahead = git(&top, &["rev-list", "--count", &format!("HEAD..{}", s.head)]).map(|n| n.trim().to_string()).unwrap_or_default();
                let mut detail = match &s.worktree {
                    Some(wt) => {
                        let shown = wt.strip_prefix(&top).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| wt.to_string_lossy().into_owned());
                        let dirty = git(wt, &["status", "--porcelain"]).map(|o| o.lines().count()).unwrap_or(0);
                        let mut d = format!("worktree {shown}");
                        if dirty > 0 {
                            d.push_str(&format!(" · {dirty} uncommitted"));
                        }
                        d
                    }
                    None => "branch".to_string(),
                };
                if !ahead.is_empty() && ahead != "0" {
                    detail.push_str(&format!(" · {ahead} commits"));
                }
                let open = comments::dir_of(&top).map(|d| comments::load(&d, &s.label).iter().filter(|c| !c.done).count()).unwrap_or(0);
                if open > 0 {
                    detail.push_str(&format!(" · {open} comments open"));
                }
                Item { label: s.label.clone(), detail, target: Target::Review(i) }
            })
            .collect()
    }

    /// Opens the review tab of the `i`th source.
    pub fn open_review(&mut self, i: usize) {
        let Some(source) = self.review_sources.get(i).cloned() else { return };
        let key = source.label.clone();
        let decided = self.reviews.remove(&key).map(|s| s.decided).unwrap_or_default();
        self.reviews.insert(key.clone(), State { source, decided });
        self.show_review(&key);
        self.focus = Focus::Editor;
    }

    /// Builds (or rebuilds) the review tab of `key`, keeping its cursor line.
    fn show_review(&mut self, key: &str) {
        let Some(top) = self.git.top.clone() else { return };
        let Some(state) = self.reviews.get(key) else { return };
        let Some(base) = base_of(&top, &state.source) else {
            self.message = Some(format!("{key} shares no history with HEAD"));
            return;
        };
        let what = if state.source.worktree.is_some() { "worktree" } else { "branch" };
        let diff = raw_diff(&top, &state.source, &base);
        let notes = comments::dir_of(&top).map(|d| comments::load(&d, key)).unwrap_or_default();
        let text = render(key, what, &base, &diff, &state.decided, &notes);
        let title = format!("Review {key}");
        let mut file = File::view(title.clone(), Rope::from_str(&text), Some(crate::syntax::Language::Diff));
        file.review_of = Some(key.to_string());
        match self.tabs.iter().position(|e| e.file.review_of.as_deref() == Some(key)) {
            Some(i) => {
                // Stay where the decided hunk was: on the hunk that took its place.
                let line = self.tabs[i].line_of(self.tabs[i].cursor);
                let hunks: Vec<usize> = text.lines().enumerate().filter(|(_, l)| l.starts_with("@@")).map(|(n, _)| n).collect();
                let line = hunks.iter().copied().find(|&h| h >= line).or(hunks.last().copied()).unwrap_or(line);
                let mut e = Editor::new(file);
                e.go_to_line(line.min(e.line_count().saturating_sub(1)), 0);
                self.tabs[i] = e;
                self.active = i;
            }
            None => {
                let mut e = Editor::new(file);
                // Start on the first hunk.
                if let Some(l) = text.lines().position(|l| l.starts_with("@@")) {
                    e.go_to_line(l, 0);
                }
                self.tabs.push(e);
                self.active = self.tabs.len() - 1;
            }
        }
        self.follow_cursor = true;
    }

    /// Keys in a review tab: a x A X r. True when the key was one of them.
    pub fn review_key(&mut self, c: char) -> bool {
        let Some(e) = self.current() else { return false };
        let Some(key) = e.file.review_of.clone() else { return false };
        match c {
            'a' | 'A' => self.review_accept(&key, c == 'A'),
            'x' | 'X' => self.review_reject(&key, c == 'X'),
            'c' => self.review_comment_prompt(&key),
            'r' => {
                self.show_review(&key);
                self.message = Some("Read again".into());
            }
            _ => return false,
        }
        true
    }

    /// `c`: a prompt for a comment on the hunk under the cursor.
    fn review_comment_prompt(&mut self, key: &str) {
        let Some(p) = self.review_pick(false) else { return };
        if p.hunk.is_empty() {
            self.message = Some("Put the cursor in a hunk to comment on it".into());
            return;
        }
        self.review_commenting = Some((key.to_string(), p));
        self.palette = Some(Palette::new(Mode::ReviewComment, Vec::new(), String::new()));
    }

    /// Enter in the comment prompt: the comment is saved where the agent reads it.
    pub fn review_comment(&mut self, text: &str) {
        let Some((key, p)) = self.review_commenting.take() else { return };
        let text = text.trim();
        if text.is_empty() {
            self.message = Some("Empty comment: nothing saved".into());
            return;
        }
        let Some(dir) = self.git.top.clone().and_then(|t| comments::dir_of(&t)) else { return };
        self.message = Some(match comments::add(&dir, &key, &p.rel, &p.hunk, p.keys[0], text) {
            Ok(id) => format!("Comment #{id} saved: the agent reads it with codeos review comments"),
            Err(e) => format!("Comment not saved: {e}"),
        });
        self.show_review(&key);
    }

    fn review_pick(&mut self, whole_file: bool) -> Option<Pick> {
        let e = self.current()?;
        let found = pick(&e.file.text.to_string(), e.line_of(e.cursor), whole_file);
        if found.is_none() {
            self.message = Some("Put the cursor in a file's diff".into());
        }
        found
    }

    fn review_accept(&mut self, key: &str, whole_file: bool) {
        let Some(top) = self.git.top.clone() else { return };
        let Some(p) = self.review_pick(whole_file) else { return };
        let path = top.join(&p.rel);
        let canon = std::fs::canonicalize(&path).unwrap_or(path.clone());
        if self.tabs.iter().any(|e| e.file.is_dirty() && e.file.path.as_deref() == Some(canon.as_path())) {
            self.message = Some(format!("{} has unsaved edits open: save or close it first", p.rel));
            return;
        }
        if p.patch.contains("\nBinary files ") {
            self.message = Some(format!("{} is binary: copy it over yourself", p.rel));
            return;
        }
        if let Err(e) = git_stdin(&top, &["apply", "--whitespace=nowarn", "-"], p.patch.as_bytes()) {
            self.message = Some(format!("Can't apply to {}: {e}", p.rel));
            return;
        }
        let n = p.keys.len();
        if let Some(s) = self.reviews.get_mut(key) {
            s.decided.extend(p.keys);
        }
        self.message = Some(if whole_file { format!("Accepted {} ({n} hunks)", p.rel) } else { format!("Accepted a hunk of {}", p.rel) });
        // Open tabs of the file reload; the gutter and Explorer show the change.
        self.disk_dirty = true;
        self.explorer.refresh();
        self.scm_refresh();
        self.show_review(key);
    }

    fn review_reject(&mut self, key: &str, whole_file: bool) {
        let Some(p) = self.review_pick(whole_file) else { return };
        if let Some(s) = self.reviews.get_mut(key) {
            s.decided.extend(p.keys);
        }
        self.message = Some(if whole_file { format!("Rejected {}", p.rel) } else { format!("Rejected a hunk of {}", p.rel) });
        self.show_review(key);
    }

    /// ]c and [c in a diff or review tab: the next or previous `@@` line, wrapping.
    pub fn jump_diff_hunk(&mut self, forward: bool, n: usize) {
        let Some(e) = self.editor() else { return };
        let text = e.file.text.to_string();
        let starts: Vec<usize> = text.lines().enumerate().filter(|(_, l)| l.starts_with("@@")).map(|(i, _)| i).collect();
        if starts.is_empty() {
            self.message = Some("No hunks here".into());
            return;
        }
        let mut line = e.line_of(e.cursor);
        let mut index = 0;
        for _ in 0..n.max(1) {
            index = if forward {
                starts.iter().position(|&s| s > line).unwrap_or(0)
            } else {
                starts.iter().rposition(|&s| s < line).unwrap_or(starts.len() - 1)
            };
            line = starts[index];
        }
        e.go_to_line(line, 0);
        self.follow_cursor = true;
        self.message = Some(format!("Hunk {} of {}", index + 1, starts.len()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/a.rs b/a.rs\nindex 1..2 100644\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-one\n+ONE\n@@ -5 +5 @@\n-five\n+FIVE\ndiff --git a/b.rs b/b.rs\nnew file mode 100644\n--- /dev/null\n+++ b/b.rs\n@@ -0,0 +1 @@\n+b\n";

    #[test]
    fn worktrees_parse_with_and_without_a_branch() {
        let out = "worktree /r\nHEAD aaa\nbranch refs/heads/main\n\nworktree /r/.claude/w1\nHEAD bbb\nbranch refs/heads/agent-1\n\nworktree /r/w2\nHEAD ccc\ndetached\n";
        let list = parse_worktrees(out);
        assert_eq!(list.len(), 3);
        assert_eq!(list[1], (PathBuf::from("/r/.claude/w1"), "bbb".into(), Some("agent-1".into())));
        assert_eq!(list[2].2, None);
    }

    #[test]
    fn split_finds_files_and_hunks_with_their_lines() {
        let files = split(DIFF);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].rel, "a.rs");
        assert_eq!(files[0].hunks.iter().map(|(s, _)| *s).collect::<Vec<_>>(), vec![4, 7]);
        assert_eq!(files[1].rel, "b.rs");
        assert_eq!(files[1].header.len(), 4);
    }

    #[test]
    fn render_hides_decided_hunks_and_empty_files() {
        let files = split(DIFF);
        let mut decided = HashSet::new();
        decided.insert(hunk_key("a.rs", &files[0].hunks[0].1));
        decided.insert(hunk_key("b.rs", &files[1].hunks[0].1));
        let text = render("agent-1", "worktree", "0123456789", DIFF, &decided, &[]);
        assert!(text.starts_with("# Review: agent-1 (worktree), since 01234567\n# 1 hunks in 1 files."));
        assert!(!text.contains("+ONE"));
        assert!(text.contains("+FIVE"));
        assert!(!text.contains("b.rs"));
    }

    #[test]
    fn pick_takes_one_hunk_or_the_whole_file() {
        let text = render("w", "worktree", "base", DIFF, &HashSet::new(), &[]);
        let line = text.lines().position(|l| l == "+FIVE").unwrap();
        let one = pick(&text, line, false).unwrap();
        assert_eq!(one.rel, "a.rs");
        assert_eq!(one.patch, "diff --git a/a.rs b/a.rs\nindex 1..2 100644\n--- a/a.rs\n+++ b/a.rs\n@@ -5 +5 @@\n-five\n+FIVE\n");
        let all = pick(&text, line, true).unwrap();
        assert_eq!(all.keys.len(), 2);
        assert!(all.patch.contains("+ONE") && all.patch.contains("+FIVE"));
        // The heading picks nothing.
        assert!(pick(&text, 0, false).is_none());
    }

    #[test]
    fn comments_show_under_their_hunk_and_leave_patches_alone() {
        let files = split(DIFF);
        let five = &files[0].hunks[1].1;
        let note = |id, key, done, reply: Option<&str>| Comment {
            id,
            file: "a.rs".into(),
            line: 5,
            hunk: five.clone(),
            key,
            text: "use a constant".into(),
            done,
            reply: reply.map(String::from),
            at: 0,
            end: None,
            around: (None, None),
        };
        let on_five = note(1, hunk_key("a.rs", five), false, None);
        // The agent changed that hunk since: its comment moves to the heading, with the reply.
        let moved = note(2, 99, true, Some("done, see FIVE_C"));
        let text = render("w", "worktree", "base", DIFF, &HashSet::new(), &[on_five, moved]);
        assert!(text.contains("+FIVE\n# ▸ #1 open: use a constant\n"), "{text}");
        assert!(text.contains("# Comments on hunks that changed since:\n# ▸ #2 a.rs:5 done: use a constant\n#   agent: done, see FIVE_C\n"), "{text}");
        let line = text.lines().position(|l| l == "+FIVE").unwrap();
        let p = pick(&text, line, false).unwrap();
        assert_eq!(p.patch, "diff --git a/a.rs b/a.rs\nindex 1..2 100644\n--- a/a.rs\n+++ b/a.rs\n@@ -5 +5 @@\n-five\n+FIVE\n");
        assert_eq!(p.hunk, *five);
        // On the comment line itself, the hunk is still the one above it.
        assert_eq!(pick(&text, line + 1, false).unwrap().keys, p.keys);
    }

    #[test]
    fn new_file_patch_marks_a_missing_last_newline() {
        assert_eq!(new_file_patch("n.txt", b"a\nb"), "diff --git a/n.txt b/n.txt\nnew file mode 100644\n--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1,2 @@\n+a\n+b\n\\ No newline at end of file\n");
        assert!(new_file_patch("x.bin", &[0xff, 0xfe]).contains("Binary files"));
    }
}
