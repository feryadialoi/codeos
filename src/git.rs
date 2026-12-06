//! Git in the editor: which files changed (Explorer colors and letters) and which lines
//! changed since the last commit (gutter bars). Read with the git command.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Status {
    Untracked,
    Added,
    Modified,
    Deleted,
    Conflict,
}

impl Status {
    pub fn letter(self) -> &'static str {
        match self {
            Status::Untracked => "U",
            Status::Added => "A",
            Status::Modified => "M",
            Status::Deleted => "D",
            Status::Conflict => "!",
        }
    }
}

/// How a line differs from the last commit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    Added,
    Modified,
    /// Lines were deleted just above this one.
    DeletedAbove,
}

/// One changed region of a file against its base (the index): 0-based line ranges.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Hunk {
    pub old_start: usize,
    pub old_len: usize,
    pub new_start: usize,
    pub new_len: usize,
}

impl Hunk {
    /// Whether `line` of the new text belongs to the hunk (a pure deletion sits on the line below it).
    pub fn contains(&self, line: usize) -> bool {
        line >= self.new_start && line < self.new_start + self.new_len.max(1)
    }

    /// `@@ -10,3 +10,4 @@`, 1-based like git (a start is the line before when a side is empty).
    pub fn header(&self) -> String {
        let side = |start: usize, len: usize| {
            let first = if len == 0 { start } else { start + 1 };
            if len == 1 { format!("{first}") } else { format!("{first},{len}") }
        };
        format!("@@ -{} +{} @@", side(self.old_start, self.old_len), side(self.new_start, self.new_len))
    }
}

/// The changed hunks of `text` against `base`, in order.
pub fn hunks(base: &str, text: &str) -> Vec<Hunk> {
    use similar::{DiffOp, TextDiff};
    TextDiff::from_lines(base, text)
        .ops()
        .iter()
        .filter_map(|op| match *op {
            DiffOp::Equal { .. } => None,
            DiffOp::Insert { old_index, new_index, new_len } => Some(Hunk { old_start: old_index, old_len: 0, new_start: new_index, new_len }),
            DiffOp::Delete { old_index, old_len, new_index } => Some(Hunk { old_start: old_index, old_len, new_start: new_index, new_len: 0 }),
            DiffOp::Replace { old_index, old_len, new_index, new_len } => Some(Hunk { old_start: old_index, old_len, new_start: new_index, new_len }),
        })
        .collect()
}

/// The removed and added lines of a hunk with their `-` and `+`.
pub fn hunk_lines(base: &str, text: &str, h: &Hunk) -> Vec<String> {
    let old = base.split_inclusive('\n').skip(h.old_start).take(h.old_len);
    let new = text.split_inclusive('\n').skip(h.new_start).take(h.new_len);
    let mut out = Vec::new();
    for (sign, lines) in [('-', old.collect::<Vec<_>>()), ('+', new.collect())] {
        for l in lines {
            out.push(if l.ends_with('\n') { format!("{sign}{l}") } else { format!("{sign}{l}\n\\ No newline at end of file\n") });
        }
    }
    out
}

/// A patch of one hunk, for `git apply --cached --unidiff-zero`.
pub fn hunk_patch_of(rel: &str, base: &str, text: &str, h: &Hunk) -> String {
    format!("diff --git a/{rel} b/{rel}\n--- a/{rel}\n+++ b/{rel}\n{}\n{}", h.header(), hunk_lines(base, text, h).concat())
}

pub struct Git {
    /// The repository's top folder; None outside a repository.
    pub top: Option<PathBuf>,
    files: HashMap<PathBuf, Status>,
    /// Folders with changes inside, with the strongest status.
    folders: HashMap<PathBuf, Status>,
    untracked_dirs: Vec<PathBuf>,
    head: Option<String>,
    /// Each file's text at HEAD (None: not in HEAD).
    base: HashMap<PathBuf, Option<String>>,
    marks: HashMap<PathBuf, (u64, Vec<Option<Mark>>)>,
    checked: Instant,
    /// The index file and its last modified time: staging elsewhere changes the base text.
    index: Option<(PathBuf, Option<std::time::SystemTime>)>,
}

fn git(top: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("git").arg("-C").arg(top).args(args).output().ok()?;
    out.status.success().then_some(out.stdout)
}

/// Parses `git status --porcelain=v1 -z`: paths relative to the top, with their status.
pub fn parse_status(out: &[u8]) -> Vec<(String, Status)> {
    let mut list = Vec::new();
    let mut parts = out.split(|b| *b == 0).filter(|p| p.len() > 3);
    while let Some(entry) = parts.next() {
        let (x, y) = (entry[0] as char, entry[1] as char);
        let path = String::from_utf8_lossy(&entry[3..]).into_owned();
        let status = match (x, y) {
            ('?', '?') => Status::Untracked,
            ('U', _) | (_, 'U') | ('A', 'A') | ('D', 'D') => Status::Conflict,
            ('D', _) | (_, 'D') => Status::Deleted,
            ('A', _) => Status::Added,
            _ => Status::Modified,
        };
        // A rename lists the old path next; it is gone.
        if x == 'R' || x == 'C' {
            parts.next();
        }
        list.push((path, status));
    }
    list
}

/// Line marks for `text` compared with `base`, one per line of `text`.
pub fn line_marks(base: &str, text: &str) -> Vec<Option<Mark>> {
    use similar::{DiffOp, TextDiff};
    let lines = text.lines().count().max(1);
    let mut marks = vec![None; lines];
    let diff = TextDiff::from_lines(base, text);
    for op in diff.ops() {
        match *op {
            DiffOp::Equal { .. } => {}
            DiffOp::Insert { new_index, new_len, .. } => {
                for m in marks.iter_mut().skip(new_index).take(new_len) {
                    *m = Some(Mark::Added);
                }
            }
            DiffOp::Replace { new_index, new_len, .. } => {
                for m in marks.iter_mut().skip(new_index).take(new_len) {
                    *m = Some(Mark::Modified);
                }
            }
            DiffOp::Delete { new_index, .. } => {
                let at = new_index.min(lines - 1);
                if marks[at].is_none() {
                    marks[at] = Some(Mark::DeletedAbove);
                }
            }
        }
    }
    marks
}

impl Git {
    pub fn new(root: &Path) -> Git {
        let top = git(root, &["rev-parse", "--show-toplevel"])
            .map(|o| PathBuf::from(String::from_utf8_lossy(&o).trim()))
            .map(|p| std::fs::canonicalize(&p).unwrap_or(p));
        let mut g = Git {
            top,
            files: HashMap::new(),
            folders: HashMap::new(),
            untracked_dirs: Vec::new(),
            head: None,
            base: HashMap::new(),
            marks: HashMap::new(),
            checked: Instant::now() - Duration::from_secs(60),
            index: None,
        };
        if let Some(top) = &g.top
            && let Some(out) = git(top, &["rev-parse", "--git-path", "index"])
        {
            let path = PathBuf::from(String::from_utf8_lossy(&out).trim());
            let path = if path.is_absolute() { path } else { top.join(path) };
            let stamp = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            g.index = Some((path, stamp));
        }
        g.refresh(true);
        g
    }

    /// The folder holding git's index (.git, or a worktree's folder in it): staging, a commit
    /// or a checkout rewrites the index there.
    pub fn index_dir(&self) -> Option<PathBuf> {
        Some(self.index.as_ref()?.0.parent()?.to_path_buf())
    }

    /// Reads the status again, at most every 2 s unless `now`. Returns whether it changed.
    pub fn refresh(&mut self, now: bool) -> bool {
        let Some(top) = self.top.clone() else { return false };
        if !now && self.checked.elapsed() < Duration::from_secs(2) {
            return false;
        }
        self.checked = Instant::now();
        let head = git(&top, &["rev-parse", "HEAD"]).map(|o| String::from_utf8_lossy(&o).trim().to_string());
        let mut changed = false;
        if head != self.head {
            // A commit, checkout or reset: every file's base text is new.
            self.head = head;
            self.base.clear();
            self.marks.clear();
            changed = true;
        }
        // --no-optional-locks: reading the status does not rewrite the index, which the file
        // watcher would see as staging and read the status again for.
        let Some(out) = git(&top, &["--no-optional-locks", "status", "--porcelain=v1", "-z"]) else { return changed };
        let mut files = HashMap::new();
        let mut folders: HashMap<PathBuf, Status> = HashMap::new();
        let mut untracked_dirs = Vec::new();
        for (rel, status) in parse_status(&out) {
            let path = top.join(rel.trim_end_matches('/'));
            if rel.ends_with('/') {
                untracked_dirs.push(path.clone());
            }
            let mut dir = path.parent();
            while let Some(d) = dir {
                if !d.starts_with(&top) {
                    break;
                }
                let e = folders.entry(d.to_path_buf()).or_insert(status);
                *e = (*e).max(status);
                dir = d.parent();
            }
            files.insert(path, status);
        }
        // Staging (here or in a terminal) rewrites the index: the base texts are new.
        if let Some((path, stamp)) = self.index.as_mut() {
            let now = std::fs::metadata(&*path).and_then(|m| m.modified()).ok();
            if now != *stamp {
                *stamp = now;
                self.base.clear();
                self.marks.clear();
                changed = true;
            }
        }
        if files != self.files {
            changed = true;
        }
        self.files = files;
        self.folders = folders;
        self.untracked_dirs = untracked_dirs;
        changed
    }

    pub fn status(&self, path: &Path, dir: bool) -> Option<Status> {
        if let Some(s) = self.files.get(path) {
            return Some(*s);
        }
        if dir && let Some(s) = self.folders.get(path) {
            return Some(*s);
        }
        self.untracked_dirs.iter().any(|d| path.starts_with(d)).then_some(Status::Untracked)
    }

    /// The text of an open file in the index (what the gutter compares with); None when git
    /// does not track it.
    pub fn base_text(&mut self, path: &Path) -> Option<&str> {
        let top = self.top.clone()?;
        let rel = path.strip_prefix(&top).ok()?.to_string_lossy().replace('\\', "/");
        if !self.base.contains_key(path) {
            let base = git(&top, &["show", &format!(":{rel}")]).and_then(|o| String::from_utf8(o).ok());
            self.base.insert(path.to_path_buf(), base);
            self.marks.remove(path);
        }
        self.base.get(path)?.as_deref()
    }

    /// Forgets a file's base text and marks (after staging), so they are read again.
    pub fn invalidate(&mut self, path: &Path) {
        self.base.remove(path);
        self.marks.remove(path);
    }

    /// The line marks of an open file, computed again only when its text changed.
    pub fn marks(&mut self, path: &Path, revision: u64, text: &ropey::Rope) -> Option<&[Option<Mark>]> {
        self.base_text(path)?;
        let fresh = self.marks.get(path).is_some_and(|(r, _)| *r == revision);
        if !fresh {
            let marks = line_marks(self.base.get(path)?.as_ref()?, &text.to_string());
            self.marks.insert(path.to_path_buf(), (revision, marks));
        }
        self.marks.get(path).map(|(_, m)| m.as_slice())
    }

    /// After a save the text on disk changed but HEAD did not: marks stay valid by revision.
    pub fn saved(&mut self) {
        self.checked = Instant::now() - Duration::from_secs(60);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_porcelain_status() {
        let out = b" M src/a.rs\0?? new/\0A  b.rs\0R  c.rs\0old.rs\0UU d.rs\0 D e.rs\0";
        let list = parse_status(out);
        assert_eq!(
            list,
            vec![
                ("src/a.rs".to_string(), Status::Modified),
                ("new/".to_string(), Status::Untracked),
                ("b.rs".to_string(), Status::Added),
                ("c.rs".to_string(), Status::Modified),
                ("d.rs".to_string(), Status::Conflict),
                ("e.rs".to_string(), Status::Deleted),
            ]
        );
    }

    #[test]
    fn marks_added_changed_and_deleted_lines() {
        let base = "a\nb\nc\nd\n";
        let text = "a\nB\nc\nnew\n";
        // b changed, d replaced by new.
        assert_eq!(line_marks(base, text), vec![None, Some(Mark::Modified), None, Some(Mark::Modified)]);
        assert_eq!(line_marks(base, "a\nb\nx\nc\nd\n")[2], Some(Mark::Added));
        assert_eq!(line_marks(base, "a\nc\nd\n"), vec![None, Some(Mark::DeletedAbove), None]);
    }
}
