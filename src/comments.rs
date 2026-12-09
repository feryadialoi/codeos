//! Review comments: what the person says about an agent's hunk in Review Agent Work (`c`),
//! kept where the agent can read it and answer.
//!
//! They live in the repository's shared git folder, `<git common dir>/codeos/review/<branch>.json`,
//! which every worktree of the repository sees. So the agent's worktree is never written to,
//! and comments never show up in a diff. The agent reads them with `codeos review comments`
//! (or the `review_comments` MCP tool) from its own worktree and answers with `codeos review
//! done <id> [reply]`; the reply shows in the review.
//!
//! Annotations are the same comments written on lines of any file in the editor (Space N),
//! on the branch the person has checked out: an agent working in that checkout reads them
//! the same way, and its reply shows after the lines.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq)]
pub struct Comment {
    pub id: u32,
    /// The file, relative to the repository.
    pub file: String,
    /// The hunk's first line in the agent's version of the file (from 1).
    pub line: usize,
    /// The hunk as it was when commented on, its `@@` line first.
    pub hunk: Vec<String>,
    /// `review::hunk_key` of the hunk, to show the comment under it while it is unchanged.
    pub key: u64,
    pub text: String,
    /// Done once the agent says so.
    pub done: bool,
    pub reply: Option<String>,
    /// Seconds since 1970.
    pub at: u64,
    /// An annotation, written on lines in the editor (Space N) rather than on a hunk in a
    /// review: its last line. `hunk` then holds the lines themselves, `line` the first.
    pub end: Option<usize>,
    /// An annotation's neighbors when written: the line above its first and the line below
    /// its last, to find its place again once the agent has rewritten its own lines.
    pub around: (Option<String>, Option<String>),
}

impl Comment {
    /// Where it is: `file:line`, or `file:first-last` for an annotation on several lines.
    pub fn place(&self) -> String {
        match self.end.filter(|&e| e > self.line) {
            Some(end) => format!("{}:{}-{end}", self.file, self.line),
            None => format!("{}:{}", self.file, self.line),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id, "file": self.file, "line": self.line, "end": self.end, "hunk": self.hunk,
            // As a string: JSON numbers lose a u64's last digits in some readers.
            "key": self.key.to_string(), "text": self.text, "done": self.done, "reply": self.reply, "at": self.at,
            "above": self.around.0, "below": self.around.1,
        })
    }

    fn from_json(v: &Value) -> Option<Comment> {
        Some(Comment {
            id: v["id"].as_u64()? as u32,
            file: v["file"].as_str()?.to_string(),
            line: v["line"].as_u64().unwrap_or(1) as usize,
            hunk: v["hunk"].as_array().into_iter().flatten().filter_map(|l| l.as_str().map(String::from)).collect(),
            key: v["key"].as_str().and_then(|k| k.parse().ok()).unwrap_or(0),
            text: v["text"].as_str().unwrap_or("").to_string(),
            done: v["done"].as_bool().unwrap_or(false),
            reply: v["reply"].as_str().map(String::from),
            at: v["at"].as_u64().unwrap_or(0),
            end: v["end"].as_u64().map(|e| e as usize),
            around: (v["above"].as_str().map(String::from), v["below"].as_str().map(String::from)),
        })
    }
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The folder holding a repository's review comments, from any of its worktrees.
pub fn dir_of(worktree: &Path) -> Option<PathBuf> {
    let common = git(worktree, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
    Some(PathBuf::from(common).join("codeos").join("review"))
}

/// A branch name as a file name: `/` and other unsafe characters escaped, reversibly enough
/// to keep two branches apart.
fn file_name(label: &str) -> String {
    let mut out = String::new();
    for c in label.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
            out.push(c);
        } else {
            out.push_str(&format!("%{:02X}", c as u32));
        }
    }
    format!("{out}.json")
}

pub fn load(dir: &Path, label: &str) -> Vec<Comment> {
    let Some(v) = std::fs::read_to_string(dir.join(file_name(label))).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return Vec::new() };
    v.as_array().into_iter().flatten().filter_map(Comment::from_json).collect()
}

pub fn save(dir: &Path, label: &str, comments: &[Comment]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(file_name(label));
    let tmp = path.with_extension(format!("json.{}", std::process::id()));
    let list: Vec<Value> = comments.iter().map(Comment::to_json).collect();
    std::fs::write(&tmp, serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".into()) + "\n")?;
    std::fs::rename(&tmp, &path)
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The first line of the hunk in the new file, from its `@@ -a,b +c,d @@` line.
pub fn new_line(header: &str) -> usize {
    header.split_whitespace().find_map(|p| p.strip_prefix('+')).and_then(|p| p.split(',').next()).and_then(|n| n.parse().ok()).unwrap_or(1)
}

/// Adds a comment; its id.
pub fn add(dir: &Path, label: &str, file: &str, hunk: &[String], key: u64, text: &str) -> std::io::Result<u32> {
    let mut all = load(dir, label);
    let id = all.iter().map(|c| c.id).max().unwrap_or(0) + 1;
    let line = hunk.first().map_or(1, |h| new_line(h));
    all.push(Comment { id, file: file.to_string(), line, hunk: hunk.to_vec(), key, text: text.to_string(), done: false, reply: None, at: now(), end: None, around: (None, None) });
    save(dir, label, &all)?;
    Ok(id)
}

/// Adds an annotation on lines `first..=first + lines.len() - 1` (from 1) of `file`, with the
/// lines above and below them (`around`); its id.
pub fn annotate(dir: &Path, label: &str, file: &str, first: usize, lines: &[String], around: (Option<String>, Option<String>), text: &str) -> std::io::Result<u32> {
    let mut all = load(dir, label);
    let id = all.iter().map(|c| c.id).max().unwrap_or(0) + 1;
    let end = first + lines.len().max(1) - 1;
    all.push(Comment {
        id,
        file: file.to_string(),
        line: first,
        hunk: lines.to_vec(),
        key: 0,
        text: text.to_string(),
        done: false,
        reply: None,
        at: now(),
        end: Some(end),
        around,
    });
    save(dir, label, &all)?;
    Ok(id)
}

/// Removes the comments `remove` picks; how many went.
pub fn remove(dir: &Path, label: &str, remove: impl Fn(&Comment) -> bool) -> std::io::Result<usize> {
    let all = load(dir, label);
    let kept: Vec<Comment> = all.iter().filter(|c| !remove(c)).cloned().collect();
    let gone = all.len() - kept.len();
    if gone > 0 {
        save(dir, label, &kept)?;
    }
    Ok(gone)
}

/// The line (from 0) an annotation is on now, `line` giving the file's lines: where its lines
/// still are, else the nearest copy of them (the file moved them), else under the nearest copy
/// of the line that was above them, or over the line that was below them (the agent rewrote
/// them), else where they were written.
pub fn annotation_line(c: &Comment, count: usize, line: impl Fn(usize) -> String) -> usize {
    let at = c.line.saturating_sub(1);
    let last = count.saturating_sub(1);
    let same = |i: usize, l: &str| i < count && line(i).trim_end() == l.trim_end();
    let matches = |start: usize| c.hunk.iter().enumerate().all(|(i, l)| same(start + i, l));
    if c.hunk.is_empty() || matches(at) {
        return at.min(last);
    }
    // Starts to try, nearest to where it was written first.
    let near = || std::iter::once(Some(at)).chain((1..count).flat_map(|d| [at.checked_sub(d), Some(at + d)])).flatten().filter(|&s| s < count);
    if let Some(s) = near().find(|&s| matches(s)) {
        return s;
    }
    if let Some(above) = c.around.0.as_deref().filter(|l| !l.trim().is_empty())
        && let Some(s) = near().find(|&s| s > 0 && same(s - 1, above))
    {
        return s;
    }
    let n = c.hunk.len().max(1);
    if let Some(below) = c.around.1.as_deref().filter(|l| !l.trim().is_empty())
        && let Some(s) = near().find(|&s| same(s + n, below))
    {
        return s;
    }
    at.min(last)
}

/// The label Review Agent Work gives the work in `worktree`: its branch, or the folder's name
/// when it is detached.
pub fn label_of(worktree: &Path) -> Option<String> {
    let branch = git(worktree, &["branch", "--show-current"]).filter(|b| !b.is_empty());
    branch.or_else(|| {
        let top = git(worktree, &["rev-parse", "--show-toplevel"])?;
        Path::new(&top).file_name().map(|n| n.to_string_lossy().into_owned())
    })
}

/// The comments as the agent reads them: each with its place, the hunk it is about, and the
/// reply if done.
pub fn text(label: &str, list: &[&Comment]) -> String {
    if list.is_empty() {
        return format!("No open review comments on {label}.\n");
    }
    let mut out = String::new();
    for c in list {
        let state = if c.done { "done" } else { "open" };
        out.push_str(&format!("#{} {} ({state})\n", c.id, c.place()));
        for l in c.text.lines() {
            out.push_str(&format!("  {l}\n"));
        }
        if let Some(r) = &c.reply {
            out.push_str(&format!("  reply: {r}\n"));
        }
        out.push_str(if c.end.is_some() { "  on these lines:\n" } else { "  on this hunk:\n" });
        for l in c.hunk.iter().take(40) {
            out.push_str(&format!("    {l}\n"));
        }
        if c.hunk.len() > 40 {
            out.push_str(&format!("    ... {} more lines\n", c.hunk.len() - 40));
        }
        out.push('\n');
    }
    out
}

const USAGE: &str = "\
Usage (from the agent's worktree or branch checkout):
  codeos review comments [--all] [--json]     The person's open review comments on this branch
                                              (--all: done ones too)
  codeos review done <id> [reply...]          Mark a comment done, with an optional reply the
                                              person sees in the review
  Options: --branch <name> for another branch, -C <dir> to run as if in <dir>

The person writes them in CodeOS's Review Agent Work (Space A, then c on a hunk), or as
annotations on lines of any file (Space N, on a line or a Visual selection), which list as
file:first-last with the lines they are about.";

pub struct Where {
    dir: PathBuf,
    label: String,
}

fn locate(cwd: &Path, branch: Option<&str>) -> Result<Where, String> {
    let dir = dir_of(cwd).ok_or_else(|| format!("{}: not in a git repository", cwd.display()))?;
    let label = match branch {
        Some(b) => b.to_string(),
        None => label_of(cwd).ok_or("no branch here: give --branch <name>")?,
    };
    Ok(Where { dir, label })
}

/// The open comments (or all), as text and JSON.
pub fn list(cwd: &Path, branch: Option<&str>, all: bool) -> Result<(String, serde_json::Value), String> {
    let w = locate(cwd, branch)?;
    let comments = load(&w.dir, &w.label);
    let shown: Vec<&Comment> = comments.iter().filter(|c| all || !c.done).collect();
    let json = json!({ "ok": true, "branch": w.label, "comments": shown.iter().map(|c| c.to_json()).collect::<Vec<_>>() });
    Ok((text(&w.label, &shown), json))
}

/// Marks a comment done, with an optional reply; what was done.
pub fn done(cwd: &Path, branch: Option<&str>, id: u32, reply: Option<&str>) -> Result<String, String> {
    let w = locate(cwd, branch)?;
    let mut comments = load(&w.dir, &w.label);
    let c = comments.iter_mut().find(|c| c.id == id).ok_or_else(|| format!("no comment #{id} on {}", w.label))?;
    c.done = true;
    if let Some(r) = reply.map(str::trim).filter(|r| !r.is_empty()) {
        c.reply = Some(r.to_string());
    }
    save(&w.dir, &w.label, &comments).map_err(|e| e.to_string())?;
    let open = comments.iter().filter(|c| !c.done).count();
    Ok(format!("#{id} done; {open} open left on {}", w.label))
}

/// `codeos review ...`; the exit code.
pub fn cli(args: &[String]) -> i32 {
    let mut json = false;
    let mut all = false;
    let mut branch: Option<String> = None;
    let mut cwd = std::env::current_dir().unwrap_or_default();
    let mut rest: Vec<String> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => json = true,
            "--all" => all = true,
            "--branch" | "-C" => {
                let Some(v) = it.next() else {
                    eprintln!("codeos review: {a} needs a value\n\n{USAGE}");
                    return 2;
                };
                if a == "-C" {
                    cwd = PathBuf::from(v);
                } else {
                    branch = Some(v.clone());
                }
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return 0;
            }
            _ => rest.push(a.clone()),
        }
    }
    let result = match rest.first().map(String::as_str) {
        Some("comments") => list(&cwd, branch.as_deref(), all).map(|(t, j)| if json { j.to_string() + "\n" } else { t }),
        Some("done") => match rest.get(1).and_then(|n| n.trim_start_matches('#').parse::<u32>().ok()) {
            Some(id) => {
                let reply = rest[2..].join(" ");
                done(&cwd, branch.as_deref(), id, Some(&reply)).map(|t| if json { json!({ "ok": true, "message": t }).to_string() + "\n" } else { t + "\n" })
            }
            None => Err("give the comment's number: codeos review done <id> [reply]".into()),
        },
        _ => {
            eprintln!("{USAGE}");
            return 2;
        }
    };
    match result {
        Ok(out) => {
            print!("{out}");
            0
        }
        Err(e) => {
            if json {
                println!("{}", json!({ "ok": false, "error": e }));
            } else {
                eprintln!("codeos review: {e}");
            }
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_names_become_distinct_file_names() {
        assert_eq!(file_name("fix/login"), "fix%2Flogin.json");
        assert_ne!(file_name("a/b"), file_name("a_b"));
        assert_eq!(new_line("@@ -10,3 +12,5 @@ fn x"), 12);
        assert_eq!(new_line("@@ -0,0 +1 @@"), 1);
    }

    #[test]
    fn comments_round_trip_and_get_done_with_a_reply() {
        let dir = std::env::temp_dir().join(format!("codeos-comments-{}", std::process::id()));
        let hunk = vec!["@@ -4 +4,2 @@".to_string(), "-a".into(), "+b".into(), "+c".into()];
        assert_eq!(add(&dir, "fix/x", "src/a.rs", &hunk, 7, "why two lines?").unwrap(), 1);
        assert_eq!(add(&dir, "fix/x", "src/b.rs", &hunk, 8, "rename this").unwrap(), 2);
        let all = load(&dir, "fix/x");
        assert_eq!((all[0].line, all[0].key, all[1].id), (4, 7, 2));
        assert!(load(&dir, "other").is_empty());
        let mut all = all;
        all[0].done = true;
        all[0].reply = Some("merged them".into());
        save(&dir, "fix/x", &all).unwrap();
        let loaded = load(&dir, "fix/x");
        assert_eq!(loaded[0].reply.as_deref(), Some("merged them"));
        let open: Vec<&Comment> = loaded.iter().filter(|c| !c.done).collect();
        assert_eq!(open.len(), 1);
        let t = text("fix/x", &open);
        assert!(t.starts_with("#2 src/b.rs:4 (open)\n  rename this\n  on this hunk:\n    @@ -4 +4,2 @@\n"), "{t}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn annotations_list_their_lines_and_follow_them_when_they_move() {
        let dir = std::env::temp_dir().join(format!("codeos-annotations-{}", std::process::id()));
        let lines = vec!["let a = 1;".to_string(), "let b = 2;".into()];
        let around = (Some("fn f() {".to_string()), Some("}".to_string()));
        assert_eq!(annotate(&dir, "main", "src/a.rs", 3, &lines, around, "use one let").unwrap(), 1);
        assert_eq!(annotate(&dir, "main", "src/a.rs", 7, &lines[..1], (None, None), "why 1?").unwrap(), 2);
        let all = load(&dir, "main");
        assert_eq!((all[0].place(), all[1].place()), ("src/a.rs:3-4".to_string(), "src/a.rs:7".to_string()));
        let t = text("main", &all.iter().collect::<Vec<_>>());
        assert!(t.starts_with("#1 src/a.rs:3-4 (open)\n  use one let\n  on these lines:\n    let a = 1;\n    let b = 2;\n"), "{t}");
        // The lines moved down two: the annotation follows; gone: it stays where it was.
        let file = ["x", "y", "z", "w", "let a = 1;", "let b = 2;", "v"];
        assert_eq!(annotation_line(&all[0], file.len(), |i| file[i].to_string()), 4);
        // Rewritten by the agent, with a line added above: under the line that was above.
        let rewritten = ["x", "// f", "fn f() {", "let (a, b) = (1, 2);", "}"];
        assert_eq!(annotation_line(&all[0], rewritten.len(), |i| rewritten[i].to_string()), 3);
        // Nothing to go by: where it was written.
        let other = ["x", "y", "z", "w", "q"];
        assert_eq!(annotation_line(&all[0], other.len(), |i| other[i].to_string()), 2);
        assert_eq!(annotation_line(&all[1], other.len(), |i| other[i].to_string()), 4);
        assert_eq!(remove(&dir, "main", |c| c.id == 1).unwrap(), 1);
        assert_eq!(load(&dir, "main").len(), 1);
        std::fs::remove_dir_all(dir).ok();
    }
}
