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
        };
        g.refresh(true);
        g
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
        let Some(out) = git(&top, &["status", "--porcelain=v1", "-z"]) else { return changed };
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

    /// The line marks of an open file, computed again only when its text changed.
    pub fn marks(&mut self, path: &Path, revision: u64, text: &ropey::Rope) -> Option<&[Option<Mark>]> {
        let top = self.top.clone()?;
        let rel = path.strip_prefix(&top).ok()?.to_string_lossy().replace('\\', "/");
        if !self.base.contains_key(path) {
            let base = git(&top, &["show", &format!("HEAD:{rel}")]).and_then(|o| String::from_utf8(o).ok());
            self.base.insert(path.to_path_buf(), base);
            self.marks.remove(path);
        }
        let base = self.base.get(path)?.as_ref()?;
        let fresh = self.marks.get(path).is_some_and(|(r, _)| *r == revision);
        if !fresh {
            let marks = line_marks(base, &text.to_string());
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
