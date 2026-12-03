//! Changes on disk, told by the operating system (FSEvents on macOS, inotify on Linux) through
//! the notify crate, so a file another program makes, changes or removes (a terminal, an
//! agent, git) shows at once without reading the disk on a timer.
//!
//! Folders are watched one level deep: the ones the Explorer shows and the ones holding open
//! files. A closed folder (a large target/ or node_modules/) costs nothing. Files are not
//! watched themselves: an editor saving through a rename replaces the file, and a watch on the
//! old file would stop there; the folder sees both.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

use notify::{EventKind, RecursiveMode, Watcher as _};

pub struct Watcher {
    inner: Option<notify::RecommendedWatcher>,
    rx: Receiver<notify::Result<notify::Event>>,
    dirs: HashSet<PathBuf>,
    /// Why there is no watcher, said once.
    pub error: Option<String>,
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
        Watcher { inner, rx, dirs: HashSet::new(), error }
    }

    /// Watches exactly `dirs` (each one level deep), starting and stopping watches as needed.
    pub fn set_dirs(&mut self, dirs: HashSet<PathBuf>) {
        let Some(w) = self.inner.as_mut() else { return };
        for gone in self.dirs.difference(&dirs) {
            let _ = w.unwatch(gone);
        }
        let mut watched = HashSet::new();
        for d in dirs {
            // A folder that cannot be watched (removed meanwhile, no permission) is tried again
            // on the next call.
            if self.dirs.contains(&d) || w.watch(&d, RecursiveMode::NonRecursive).is_ok() {
                watched.insert(d);
            }
        }
        self.dirs = watched;
    }

    /// The paths changed since the last call: made, changed, renamed or removed (reads and
    /// opens are left out).
    pub fn changes(&mut self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        while let Ok(r) = self.rx.try_recv() {
            match r {
                Ok(ev) if !matches!(ev.kind, EventKind::Access(_)) => out.extend(ev.paths),
                Ok(_) => {}
                // An overflow or a lost watch: say the root changed, so everything is read again.
                Err(_) => out.push(PathBuf::new()),
            }
        }
        out
    }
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

    #[test]
    fn a_new_file_in_a_watched_folder_is_told() {
        let dir = std::env::temp_dir().join(format!("codeos-watch-{}", std::process::id())).canonicalize_or_self();
        std::fs::create_dir_all(dir.join("closed")).unwrap();
        let mut w = Watcher::new();
        assert!(w.error.is_none(), "{:?}", w.error);
        w.set_dirs([dir.clone()].into());
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(dir.join("main.py"), "").unwrap();
        assert!(wait_for(&mut w, |p| p.iter().any(|p| p.ends_with("main.py"))));
        // Not watched: a folder one level further down.
        std::fs::write(dir.join("closed/x.py"), "").unwrap();
        assert!(!wait_for(&mut w, |p| p.iter().any(|p| p.ends_with("x.py"))));
        std::fs::remove_dir_all(dir).ok();
    }

    trait OrSelf {
        fn canonicalize_or_self(self) -> PathBuf;
    }
    impl OrSelf for PathBuf {
        fn canonicalize_or_self(self) -> PathBuf {
            std::fs::create_dir_all(&self).ok();
            self.canonicalize().unwrap_or(self)
        }
    }
}
