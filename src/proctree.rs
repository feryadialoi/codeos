//! Stopping a test run and everything it started. A test command is a tree: sh, pnpm, node,
//! Playwright, and the web servers Playwright starts in their own session (so they are not in
//! the run's process group). Killing only the group leaves those running, holding their
//! ports, and the next run fails. So the whole tree is found by parent links first, then
//! asked to stop (SIGTERM), then killed (SIGKILL) if still there after a grace period.
//!
//! The test runs are in their own process group, so a Ctrl-C or a closed terminal (SIGHUP)
//! reaches codeos and not them: while a run is going, codeos catches SIGINT, SIGTERM and
//! SIGHUP, stops the tree, then exits.

use std::process::{Child, Command};
use std::sync::Once;
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Runs going now; the signal that came in while one was (0: none).
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
static SIGNALED: AtomicI32 = AtomicI32::new(0);
static INSTALL: Once = Once::new();

/// How long a stopped tree has to exit before it is killed.
const GRACE: Duration = Duration::from_secs(5);

extern "C" fn on_signal(sig: libc::c_int) {
    if ACTIVE.load(Ordering::SeqCst) > 0 {
        // The run's loop sees it, stops the tree and exits.
        SIGNALED.store(sig, Ordering::SeqCst);
    } else {
        // SAFETY: signal and raise are async-signal-safe.
        unsafe {
            libc::signal(sig, libc::SIG_DFL);
            libc::raise(sig);
        }
    }
}

/// Marks a run as going while it lives; catches the stop signals from the first one on.
pub struct Running;

impl Running {
    pub fn start() -> Running {
        INSTALL.call_once(|| {
            for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
                // SAFETY: the handler only touches atomics, or restores the default and re-raises.
                unsafe {
                    libc::signal(sig, on_signal as *const () as libc::sighandler_t);
                }
            }
        });
        ACTIVE.fetch_add(1, Ordering::SeqCst);
        Running
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The stop signal codeos got during a run, if any.
pub fn signaled() -> Option<i32> {
    match SIGNALED.load(Ordering::SeqCst) {
        0 => None,
        s => Some(s),
    }
}

/// Every process under `pid` (children, their children...), from `ps`.
fn descendants(pid: u32) -> Vec<u32> {
    let Ok(out) = Command::new("ps").args(["-A", "-o", "pid=,ppid="]).output() else { return Vec::new() };
    let pairs: Vec<(u32, u32)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
        })
        .collect();
    let mut found = vec![pid];
    let mut i = 0;
    while i < found.len() {
        let parent = found[i];
        for (p, pp) in &pairs {
            if *pp == parent && !found.contains(p) {
                found.push(*p);
            }
        }
        i += 1;
    }
    found.remove(0);
    found
}

fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks the process exists.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

fn send(pids: &[u32], group: u32, sig: libc::c_int) {
    // SAFETY: plain kill(2) calls on processes this run started.
    unsafe {
        libc::kill(-(group as libc::pid_t), sig);
        for p in pids {
            libc::kill(*p as libc::pid_t, sig);
        }
    }
}

/// Stops `child` (the leader of its own process group) and every process under it: SIGTERM,
/// up to GRACE to exit, then SIGKILL for what is left. Reaps `child`.
pub fn stop(child: &mut Child) {
    let id = child.id();
    // The tree before anything exits: an orphan's parent link points to launchd afterwards.
    let tree = descendants(id);
    send(&tree, id, libc::SIGTERM);
    let until = Instant::now() + GRACE;
    loop {
        let leader_done = matches!(child.try_wait(), Ok(Some(_)) | Err(_));
        if leader_done && !tree.iter().any(|p| alive(*p)) {
            return;
        }
        if Instant::now() >= until {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let left: Vec<u32> = tree.into_iter().filter(|p| alive(*p)).collect();
    send(&left, id, libc::SIGKILL);
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;

    #[test]
    fn stop_kills_a_child_in_its_own_session() {
        // Like Playwright's web server: started detached (setsid), outside the run's group.
        let mut child = Command::new("sh")
            .arg("-c")
            .arg("perl -e 'use POSIX; POSIX::setsid(); sleep 60' & sleep 60")
            .process_group(0)
            .spawn()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        let mut tree = descendants(child.id());
        while tree.len() < 2 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
            tree = descendants(child.id());
        }
        assert_eq!(tree.len(), 2, "{tree:?}");
        stop(&mut child);
        std::thread::sleep(Duration::from_millis(200));
        assert!(tree.iter().all(|p| !alive(*p)), "left running: {:?}", tree.iter().filter(|p| alive(**p)).collect::<Vec<_>>());
    }
}
