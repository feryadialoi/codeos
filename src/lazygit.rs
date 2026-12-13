//! lazygit in a floating window over the editor, like lazygit.nvim (Space J). It runs in a
//! pseudo terminal of its own (src/terminal.rs) in the project's top folder and takes every
//! key; when it quits the window closes, git's state is read again and changed files reload.

use std::path::{Path, PathBuf};

use ratatui::layout::Rect;

use crate::app::App;
use crate::terminal::Terminal;

/// The floating window over `area`: large and centered, its border included.
pub fn float_rect(area: Rect) -> Rect {
    let width = (area.width * 9 / 10).max(area.width.min(20));
    let height = (area.height * 9 / 10).max(area.height.min(8));
    Rect::new(area.x + (area.width - width) / 2, area.y + (area.height - height) / 2, width, height)
}

/// Where `name` is on the PATH.
pub fn find_program(name: &str, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    std::env::split_paths(path?).map(|d| d.join(name)).find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

impl App {
    /// Space J: lazygit in the floating window, or how to install it.
    pub fn open_lazygit(&mut self) {
        if self.gitv.float.is_some() {
            return;
        }
        let Some(program) = find_program("lazygit", std::env::var_os("PATH").as_deref()) else {
            self.message = Some("lazygit is not installed: brew install lazygit (then Space J again)".into());
            return;
        };
        let dir = self.git.top.clone().unwrap_or_else(|| self.root.clone());
        let (cols, rows) = ratatui::crossterm::terminal::size().unwrap_or((120, 40));
        let inner = float_rect(Rect::new(0, 0, cols, rows.saturating_sub(1)));
        match Terminal::spawn(&dir, inner.height.saturating_sub(2), inner.width.saturating_sub(2), Some((&program, &[]))) {
            Ok(t) => self.gitv.float = Some(t),
            Err(e) => self.message = Some(format!("Can't start lazygit: {e}")),
        }
    }

    /// Output to draw, or lazygit quit: the window closes and the editor catches up with
    /// what it did (commits, checkouts, stashes).
    pub fn float_poll(&mut self) -> bool {
        let Some(t) = self.gitv.float.as_mut() else { return false };
        let changed = t.poll();
        if t.exited {
            self.gitv.float = None;
            let title = std::mem::take(&mut self.gitv.float_title);
            self.after_checkout();
            self.tell(format!("Back from {}", if title.is_empty() { "lazygit" } else { &title }));
            return true;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_is_large_and_centered() {
        assert_eq!(float_rect(Rect::new(0, 0, 100, 40)), Rect::new(5, 2, 90, 36));
        assert_eq!(float_rect(Rect::new(0, 0, 10, 5)), Rect::new(0, 0, 10, 5));
    }

    #[test]
    fn programs_are_found_on_the_path_only_when_executable() {
        let dir = std::env::temp_dir().join(format!("codeos-lazygit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tool = dir.join("tool");
        std::fs::write(&tool, "#!/bin/sh\n").unwrap();
        let path = std::env::join_paths([Path::new("/nonexistent"), &dir]).unwrap();
        assert_eq!(find_program("tool", Some(&path)), None);
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(find_program("tool", Some(&path)), Some(tool));
        assert_eq!(find_program("tool", None), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_float_closes_and_refreshes_when_its_program_ends() {
        let dir = crate::gitview::tests::repo();
        let mut a = crate::gitview::tests::app_in(&dir, "a.txt");
        // A program that commits a change, as lazygit would, then quits.
        let script = "printf 'x\\n' > a.txt && git commit -qam outside";
        a.gitv.float = Some(Terminal::spawn(&dir, 10, 40, Some((Path::new("/bin/sh"), &["-c", script]))).unwrap());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while a.gitv.float.is_some() {
            a.float_poll();
            assert!(std::time::Instant::now() < deadline, "the program did not end");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(a.message.as_deref().unwrap().starts_with("Back from lazygit · Reloaded a.txt"), "{:?}", a.message);
        assert_eq!(crate::gitview::tests::text(&a), "x\n");
        std::fs::remove_dir_all(&dir).ok();
    }
}
