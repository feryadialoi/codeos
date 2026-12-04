//! Changes on disk, told by the operating system (FSEvents on macOS, inotify on Linux) through
//! the notify crate, so a file another program makes, changes or removes (a terminal, an
//! agent, git) shows at once without reading the disk on a timer.
//!
//! Two sets of folders are watched:
//! - the ones the Explorer shows and the ones holding open files, so the Explorer and the
//!   tabs follow the disk;
//! - every folder of the project that git does not ignore, collapsed or not, so the language
//!   servers hear about a file an agent changed anywhere in it. An ignored folder (a large
//!   target/ or node_modules/) costs nothing unless the Explorer shows it.
//!
//! On macOS the project is one recursive FSEvents stream on its top folder, and events from
//! ignored folders are dropped; inotify watches each folder by itself, so on Linux every
//! project folder gets its own watch. Files are not watched themselves: an editor saving
//! through a rename replaces the file, and a watch on the old file would stop there; the
//! folder sees both.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use notify::{EventKind, RecursiveMode, Watcher as _};

/// Whether the system watches a folder tree as cheaply as one folder (FSEvents).
const RECURSIVE_IS_CHEAP: bool = cfg!(target_os = "macos");

pub struct Watcher {
    inner: Option<notify::RecommendedWatcher>,
    rx: Receiver<notify::Result<notify::Event>>,
    /// What is watched now, and how.
    watched: HashMap<PathBuf, RecursiveMode>,
    /// The folders shown and holding open files, as last given, and as the system names them.
    shown_given: HashSet<PathBuf>,
    shown: HashSet<PathBuf>,
    /// The project's top folder, as the system names it, and its folders git does not ignore.
    root: Option<PathBuf>,
    project: HashSet<PathBuf>,
    /// Folders made in the project since the last listing: their files count as the
    /// project's until the next listing says whether git ignores them.
    made: HashSet<PathBuf>,
    /// The project's folders being listed on another thread.
    walking: Option<Receiver<HashSet<PathBuf>>>,
    /// A listing is wanted again once the one running ends (a folder was made meanwhile).
    walk_again: bool,
    /// Why there is no watcher, or why some folders are not watched; said once.
    pub error: Option<String>,
    warned: bool,
}

impl Watcher {
    pub fn new() -> Watcher {
        let (tx, rx) = channel();
        let made = notify::recommended_watcher(move |r| {
            let _ = tx.send(r);
        });
        let (inner, error) = match made {
            Ok(w) => (Some(w), None),
            Err(e) => (None, Some(format!("Changes made outside CodeOS will not show: {e}"))),
        };
        Watcher {
            inner,
            rx,
            watched: HashMap::new(),
            shown_given: HashSet::new(),
            shown: HashSet::new(),
            root: None,
            project: HashSet::new(),
            made: HashSet::new(),
            walking: None,
            walk_again: false,
            error,
            warned: false,
        }
    }

    /// Watches `dirs` (each one level deep): the folders shown and holding open files.
    pub fn set_dirs(&mut self, dirs: HashSet<PathBuf>) {
        if dirs == self.shown_given {
            return;
        }
        self.shown = dirs.iter().map(|d| real(d)).collect();
        self.shown_given = dirs;
        self.sync();
    }

    /// Watches the project under `root`: every folder git does not ignore. Listing them runs
    /// on another thread; until it ends only the shown folders are watched.
    pub fn set_project(&mut self, root: &Path) {
        let root = real(root);
        if self.root.as_ref() == Some(&root) {
            return;
        }
        self.root = Some(root);
        self.project.clear();
        self.walking = None;
        self.walk();
        self.sync();
    }

    fn walk(&mut self) {
        let (Some(root), None) = (self.root.clone(), self.walking.as_ref()) else {
            self.walk_again = true;
            return;
        };
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(project_dirs(&root));
        });
        self.walking = Some(rx);
    }

    /// Starts and stops watches so exactly the wanted folders are watched.
    fn sync(&mut self) {
        let Some(w) = self.inner.as_mut() else { return };
        let mut wanted: HashMap<PathBuf, RecursiveMode> = HashMap::new();
        match &self.root {
            Some(root) if RECURSIVE_IS_CHEAP => {
                wanted.insert(root.clone(), RecursiveMode::Recursive);
                wanted.extend(self.shown.iter().filter(|d| !d.starts_with(root)).map(|d| (d.clone(), RecursiveMode::NonRecursive)));
            }
            _ => wanted.extend(self.shown.iter().chain(&self.project).map(|d| (d.clone(), RecursiveMode::NonRecursive))),
        }
        self.watched.retain(|d, mode| {
            let keep = wanted.get(d) == Some(mode);
            if !keep {
                let _ = w.unwatch(d);
            }
            keep
        });
        let mut failed = 0;
        let mut why = String::new();
        for (d, mode) in wanted {
            if self.watched.contains_key(&d) {
                continue;
            }
            // A folder that cannot be watched (removed meanwhile, no permission, the system's
            // limit on watches) is tried again on the next change.
            match w.watch(&d, mode) {
                Ok(()) => {
                    self.watched.insert(d, mode);
                }
                Err(e) => {
                    failed += 1;
                    why = e.to_string();
                }
            }
        }
        if failed > 0 && !self.warned && !self.project.is_empty() {
            self.warned = true;
            self.error = Some(format!(
                "{failed} folders are not watched, so changes in them reach the language servers only when opened: {why} (on Linux, raise fs.inotify.max_user_watches)"
            ));
        }
    }

    /// The paths changed since the last call: made, changed, renamed or removed (reads and
    /// opens are left out), in the shown folders and the project's folders git does not
    /// ignore. An empty path means events were lost, so everything counts as changed.
    pub fn changes(&mut self) -> Vec<PathBuf> {
        if let Some(done) = self.walking.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.project = done;
            self.made.clear();
            self.walking = None;
            if std::mem::take(&mut self.walk_again) {
                self.walk();
            }
            self.sync();
        }
        let mut out = Vec::new();
        let mut folders_changed = false;
        while let Ok(r) = self.rx.try_recv() {
            let ev = match r {
                Ok(ev) if !matches!(ev.kind, EventKind::Access(_)) => ev,
                Ok(_) => continue,
                // An overflow or a lost watch.
                Err(_) => {
                    out.push(PathBuf::new());
                    continue;
                }
            };
            for p in ev.paths {
                let Some(parent) = p.parent() else { continue };
                let in_project = self.project.contains(parent) || self.made.contains(parent);
                // Before the first listing ends, the whole top folder counts.
                let listing = self.project.is_empty() && self.walking.is_some() && self.under_root(&p);
                if !in_project && !listing && !self.shown.contains(parent) {
                    continue;
                }
                // A folder made or removed in the project: list the project again.
                if in_project && (self.project.contains(&p) || p.is_dir()) {
                    folders_changed = true;
                    if p.is_dir() {
                        self.made.insert(p.clone());
                    }
                }
                out.push(p);
            }
        }
        if folders_changed {
            self.walk();
        }
        out
    }

    fn under_root(&self, p: &Path) -> bool {
        self.root.as_ref().is_some_and(|r| p.starts_with(r))
    }
}

/// The path as the system names it (/tmp is /private/tmp on macOS), which is how events name it.
fn real(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

/// The folders under `root` that git does not ignore, `root` included, .git left out.
fn project_dirs(root: &Path) -> HashSet<PathBuf> {
    ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .filter_entry(|e| e.file_name() != ".git")
        .build()
        .flatten()
        .filter(|e| e.file_type().is_some_and(|t| t.is_dir()))
        .map(ignore::DirEntry::into_path)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Changes as they arrive, for up to two seconds.
    fn wait_for(w: &mut Watcher, want: impl Fn(&[PathBuf]) -> bool) -> bool {
        let start = Instant::now();
        let mut seen = Vec::new();
        while start.elapsed() < Duration::from_secs(2) {
            seen.extend(w.changes());
            if want(&seen) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("codeos-watch-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn a_new_file_in_a_watched_folder_is_told() {
        let dir = temp("shown");
        std::fs::create_dir_all(dir.join("closed")).unwrap();
        let mut w = Watcher::new();
        assert!(w.error.is_none(), "{:?}", w.error);
        w.set_dirs([dir.clone()].into());
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(dir.join("main.py"), "").unwrap();
        assert!(wait_for(&mut w, |p| p.iter().any(|p| p.ends_with("main.py"))));
        // Not watched without a project: a folder one level further down.
        std::fs::write(dir.join("closed/x.py"), "").unwrap();
        assert!(!wait_for(&mut w, |p| p.iter().any(|p| p.ends_with("x.py"))));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn the_project_is_watched_in_every_folder_git_does_not_ignore() {
        let dir = temp("project");
        std::fs::create_dir_all(dir.join("pkg/deep")).unwrap();
        std::fs::create_dir_all(dir.join("target/debug")).unwrap();
        std::fs::write(dir.join(".gitignore"), "target/\n").unwrap();
        let mut w = Watcher::new();
        w.set_project(&dir);
        // The listing runs on another thread: wait for it.
        let start = Instant::now();
        while w.project.is_empty() && start.elapsed() < Duration::from_secs(2) {
            w.changes();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(w.project.contains(&dir.join("pkg/deep")) && !w.project.contains(&dir.join("target")), "{:?}", w.project);
        std::thread::sleep(Duration::from_millis(200));

        std::fs::write(dir.join("pkg/deep/a.go"), "").unwrap();
        assert!(wait_for(&mut w, |p| p.iter().any(|p| p.ends_with("pkg/deep/a.go"))));
        std::fs::write(dir.join("target/debug/out.o"), "").unwrap();
        assert!(!wait_for(&mut w, |p| p.iter().any(|p| p.ends_with("out.o"))));

        // A folder made later is watched too.
        std::fs::create_dir_all(dir.join("newpkg")).unwrap();
        assert!(wait_for(&mut w, |p| p.iter().any(|p| p.ends_with("newpkg"))));
        let start = Instant::now();
        while !w.project.contains(&dir.join("newpkg")) && start.elapsed() < Duration::from_secs(2) {
            w.changes();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(w.made.is_empty(), "the listing took the new folder in");
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(dir.join("newpkg/b.go"), "").unwrap();
        assert!(wait_for(&mut w, |p| p.iter().any(|p| p.ends_with("newpkg/b.go"))));
        std::fs::remove_dir_all(dir).ok();
    }
}
