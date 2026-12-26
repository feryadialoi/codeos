//! The two versions as plain folders, and the merge itself. The repository's own checkout,
//! index and branches are not touched until `merge`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

pub(crate) use crate::testcli::git;

/// A temporary folder, removed when dropped.
pub struct Temp(PathBuf);

impl Temp {
    pub fn new() -> Result<Temp, String> {
        static N: AtomicUsize = AtomicUsize::new(0);
        let base = std::fs::canonicalize(std::env::temp_dir()).map_err(|e| e.to_string())?;
        let dir = base.join(format!("codeos-gate-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Temp(dir))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        // Go's module cache is read-only, but the gate does not put it here.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn commit(top: &Path, name: &str) -> Result<String, String> {
    git(top, &["rev-parse", "--verify", "--end-of-options", &format!("{name}^{{commit}}")]).map(|s| s.trim().to_string()).map_err(|_| format!("{name} is not a commit in this repository"))
}

/// main, else master: the branch agents' work is merged into.
pub fn default_base(top: &Path) -> Result<String, String> {
    ["main", "master", "origin/HEAD"].iter().find(|b| commit(top, b).is_ok()).map(|b| b.to_string()).ok_or_else(|| "no main or master branch: give --base".into())
}

/// The messages of the branch's commits, oldest first: what was asked, when nothing else says.
pub fn messages(top: &Path, base: &str, head: &str) -> String {
    git(top, &["log", "--reverse", "--format=%B", &format!("{base}..{head}")]).unwrap_or_default().trim().to_string()
}

/// The tree of `head` merged into `base`, or None when they conflict.
pub fn merge_tree(top: &Path, base: &str, head: &str) -> Result<Option<String>, String> {
    let fork = git(top, &["merge-base", base, head]).map(|s| s.trim().to_string());
    if fork.as_deref() == Ok(base) {
        return git(top, &["rev-parse", &format!("{head}^{{tree}}")]).map(|s| Some(s.trim().to_string()));
    }
    let out = Command::new("git").arg("-C").arg(top).args(["merge-tree", "--write-tree", base, head]).output().map_err(|e| format!("could not run git: {e}"))?;
    match out.status.code() {
        Some(0) => Ok(String::from_utf8_lossy(&out.stdout).lines().next().map(str::to_string)),
        Some(1) => Ok(None),
        _ => Err(format!("git merge-tree: {}", String::from_utf8_lossy(&out.stderr).trim())),
    }
}

/// Writes a commit or tree to the new folder `to`, through an index of its own (`git archive`
/// would leave out what .gitattributes marks export-ignore, often the tests).
pub fn write(top: &Path, tree: &str, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    let index = to.with_extension("index");
    let git_dir = PathBuf::from(git(top, &["rev-parse", "--absolute-git-dir"])?.trim());
    let run = |args: &[&str]| -> Result<(), String> {
        let out = Command::new("git")
            .env("GIT_INDEX_FILE", &index)
            .env("GIT_LFS_SKIP_SMUDGE", "1")
            .arg("--git-dir")
            .arg(&git_dir)
            .arg("--work-tree")
            .arg(to)
            .args(["-c", "core.bare=false"])
            .args(args)
            .current_dir(to)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("could not run git: {e}"))?;
        if out.status.success() { Ok(()) } else { Err(format!("git {}: {}", args[0], String::from_utf8_lossy(&out.stderr).trim())) }
    };
    run(&["read-tree", tree])?;
    run(&["checkout-index", "-a", "-f"])?;
    let _ = std::fs::remove_file(&index);
    Ok(())
}

/// Copies the modules a build made in the checkout (`_version.py`, compiled extensions) to
/// `to`: git ignores them, and without them the package may not import.
pub fn built(top: &Path, to: &Path) {
    let list = git(top, &["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--", "*.py", "*.so"]).unwrap_or_default();
    let elsewhere = |f: &str| f.split('/').any(|d| matches!(d, "build" | "dist" | "node_modules" | "site-packages" | "__pycache__" | ".tox" | ".nox" | ".venv" | "venv" | ".claude"));
    for f in list.split('\0').filter(|f| !f.is_empty() && !elsewhere(f)).take(500) {
        if !to.join(f).exists() {
            copy(top, to, f);
        }
    }
}

/// When this gate started, in seconds: the time every test of every run is told it is.
pub fn now() -> u64 {
    static NOW: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *NOW.get_or_init(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()))
}

/// Gives every file the same age. The two trees are written seconds apart, and servers put a
/// file's time in their answers (Last-Modified, ETag).
pub fn same_age(tree: &Path) {
    let then = std::time::UNIX_EPOCH + std::time::Duration::from_secs(now().saturating_sub(3600));
    for e in ignore::WalkBuilder::new(tree).standard_filters(false).build().flatten() {
        if e.file_type().is_some_and(|t| t.is_file() || t.is_dir()) {
            let _ = std::fs::File::open(e.path()).and_then(|f| f.set_modified(then));
        }
    }
}

/// Copies one file between the folders; a file the new version deleted is deleted.
pub fn copy(from: &Path, to: &Path, rel: &str) {
    let (a, b) = (from.join(rel), to.join(rel));
    if a.is_file() {
        if let Some(d) = b.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::copy(&a, &b);
    } else {
        let _ = std::fs::remove_file(&b);
    }
}

/// Puts the tested tree on the base branch. The branch must still be where it was when the
/// tests ran, so that what is merged is what was run.
pub fn merge(top: &Path, base_ref: &str, base: &str, head: &str, tree: &str) -> Result<String, String> {
    let branch = format!("refs/heads/{base_ref}");
    git(top, &["show-ref", "--verify", &branch]).map_err(|_| format!("--merge needs --base to be a local branch, not {base_ref}"))?;
    let forward = git(top, &["merge-base", base, head]).is_ok_and(|m| m.trim() == base);
    let commit = if forward {
        head.to_string()
    } else {
        git(top, &["commit-tree", tree, "-p", base, "-p", head, "-m", &format!("Merge {} into {base_ref} (codeos gate)", &head[..10.min(head.len())])])?.trim().to_string()
    };
    if git(top, &["symbolic-ref", "-q", "HEAD"]).is_ok_and(|h| h.trim() == branch) {
        // Checked out here: git moves the files too, and refuses to lose uncommitted work.
        if git(top, &["rev-parse", "HEAD"])?.trim() != base {
            return Err(format!("{base_ref} moved while the gate ran; run it again"));
        }
        git(top, &["merge", "--ff-only", "-q", &commit])?;
    } else {
        git(top, &["update-ref", "-m", "codeos gate", &branch, &commit, base]).map_err(|_| format!("{base_ref} moved while the gate ran; run it again"))?;
    }
    Ok(commit)
}
