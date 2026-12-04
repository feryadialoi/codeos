//! The Terminal panel: the user's shells in pseudo terminals, one per tab, each screen
//! kept by vt100.

use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

/// Lines kept above the screen.
const SCROLLBACK: usize = 5000;

/// Keeps the title the shell sets (OSC 0 or 2), which names the terminal's tab.
#[derive(Default)]
pub struct Titles {
    pub title: String,
}

impl vt100::Callbacks for Titles {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.title = String::from_utf8_lossy(title).into_owned();
    }
    fn set_window_icon_name(&mut self, _: &mut vt100::Screen, name: &[u8]) {
        if self.title.is_empty() {
            self.title = String::from_utf8_lossy(name).into_owned();
        }
    }
}

pub struct Terminal {
    pub parser: Arc<Mutex<vt100::Parser<Titles>>>,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    /// A message per chunk of output; disconnected when the shell exits.
    output: Receiver<()>,
    pub size: (u16, u16),
    pub exited: bool,
    /// A task (Task: Run Task) this terminal runs instead of a shell; its tab stays open
    /// with the output after it ends.
    pub task: Option<crate::tasks::Run>,
}

fn nz(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n.max(1)).unwrap_or(NonZeroU16::MIN)
}

impl Terminal {
    /// Starts the login shell in `cwd`, `rows` by `cols`.
    pub fn start(cwd: &Path, rows: u16, cols: u16) -> Result<Terminal, String> {
        Terminal::spawn(cwd, rows, cols, None)
    }

    /// Runs a task's shell command in `cwd` instead of a shell.
    pub fn start_task(run: crate::tasks::Run, rows: u16, cols: u16) -> Result<Terminal, String> {
        let mut t = Terminal::spawn(&run.cwd.clone(), rows, cols, Some((Path::new("sh"), &["-c", &run.cmd])))?;
        t.task = Some(run);
        Ok(t)
    }

    /// Starts `program` with its arguments (the login shell when None) in `cwd`.
    pub fn spawn(cwd: &Path, rows: u16, cols: u16, program: Option<(&Path, &[&str])>) -> Result<Terminal, String> {
        let size = PtySize { rows: rows.max(1), cols: cols.max(1), pixel_width: 0, pixel_height: 0 };
        let pair = native_pty_system().openpty(size).map_err(|e| e.to_string())?;
        let mut cmd = match program {
            Some((program, args)) => {
                let mut c = CommandBuilder::new(program);
                c.args(args);
                c
            }
            None => CommandBuilder::new_default_prog(),
        };
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        // A Python project starts with its environment activated (python, pip, pytest from .venv).
        let python = crate::python::is_python_project(cwd).then(|| crate::python::project_env(cwd));
        for (key, value) in python.iter().flat_map(|env| env.activate_env()) {
            cmd.env(key, value);
        }
        let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let mut writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        // The shell's startup files (.zshrc, .zprofile) put their folders before ours on PATH,
        // so an interactive shell also sources the environment's activate script once it has
        // started, as VS Code does. The leading space keeps it out of the shell's history.
        if program.is_none()
            && let Some(line) = python.as_ref().and_then(activate_line)
        {
            let _ = writer.write_all(line.as_bytes());
        }
        let parser = Arc::new(Mutex::new(vt100::Parser::new_with_callbacks(nz(rows), nz(cols), SCROLLBACK, Titles::default())));
        let (tx, output) = channel();
        let p = parser.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => {
                        if let Ok(mut parser) = p.lock() {
                            parser.process(&buf[..n]);
                        }
                        if tx.send(()).is_err() {
                            return;
                        }
                    }
                }
            }
        });
        Ok(Terminal { parser, master: pair.master, writer, child, output, size: (rows, cols), exited: false, task: None })
    }

    /// Whether the shell is waiting at its prompt: nothing it started (vim, fzf, less, a
    /// REPL) is running in front. Then Esc leaves the panel; otherwise Esc goes to the program.
    pub fn at_prompt(&self) -> bool {
        if self.exited {
            return true;
        }
        match (self.master.process_group_leader(), self.child.process_id()) {
            (Some(front), Some(shell)) => front as u32 == shell,
            _ => false,
        }
    }

    /// Whether new output arrived since the last call; marks the shell exited when it ended.
    pub fn poll(&mut self) -> bool {
        // Only a task's tab stays after its process ended; there is nothing more to read.
        if self.exited {
            return false;
        }
        let mut any = false;
        loop {
            match self.output.try_recv() {
                Ok(()) => any = true,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.exited = true;
                    return true;
                }
            }
        }
        if !any && let Ok(Some(_)) = self.child.try_wait() {
            self.exited = true;
            return true;
        }
        any
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        if (rows, cols) == self.size || rows == 0 || cols == 0 {
            return;
        }
        self.size = (rows, cols);
        let _ = self.master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
        if let Ok(mut p) = self.parser.lock() {
            p.set_size(nz(rows), nz(cols));
        }
    }

    pub fn write(&mut self, bytes: &[u8]) {
        // Typing returns the view to the bottom.
        if let Ok(mut p) = self.parser.lock() {
            p.screen_mut().set_scrollback(0);
        }
        let _ = self.writer.write_all(bytes);
        let _ = self.writer.flush();
    }

    pub fn paste(&mut self, text: &str) {
        let bracketed = self.parser.lock().map(|p| p.screen().bracketed_paste()).unwrap_or(false);
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if bracketed {
            self.write(format!("\x1b[200~{text}\x1b[201~").as_bytes());
        } else {
            self.write(text.as_bytes());
        }
    }

    /// Scrolls the view into the scrollback (positive: up).
    pub fn scroll(&mut self, lines: isize) {
        if let Ok(mut p) = self.parser.lock() {
            let now = p.screen().scrollback() as isize;
            p.screen_mut().set_scrollback((now + lines).max(0) as usize);
        }
    }

    /// A task that ended: its exit code and time, written under its output. True when it
    /// ended since the last call.
    pub fn task_poll(&mut self) -> bool {
        let Some(run) = self.task.as_mut().filter(|r| r.ended.is_none()) else { return false };
        let Ok(Some(status)) = self.child.try_wait() else { return false };
        let code = status.exit_code() as i32;
        let took = run.started.elapsed();
        run.ended = Some((code, took));
        let line = format!("\r\n\x1b[2m[{} exited {code} after {}]\x1b[0m\r\n", run.name, crate::tasks::duration(took));
        if let Ok(mut p) = self.parser.lock() {
            p.process(line.as_bytes());
        }
        true
    }

    /// The tab's name: a task's name, the shell's title, else the shell's own name.
    pub fn name(&self) -> String {
        if let Some(run) = &self.task {
            return run.name.clone();
        }
        let title = self.parser.lock().map(|p| tab_name(&p.callbacks().title)).unwrap_or_default();
        if !title.is_empty() {
            return title;
        }
        let shell = std::env::var("SHELL").unwrap_or_default();
        Path::new(&shell).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "shell".into())
    }

    pub fn key(&mut self, ev: KeyEvent) {
        let app_cursor = self.parser.lock().map(|p| p.screen().application_cursor()).unwrap_or(false);
        let bytes = key_bytes(ev, app_cursor);
        if !bytes.is_empty() {
            self.write(&bytes);
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

impl crate::app::App {
    /// The terminal on screen in the panel.
    pub fn terminal(&mut self) -> Option<&mut Terminal> {
        self.terminals.get_mut(self.terminal_active)
    }

    /// ⌃` : opens the panel and focuses it (starting a shell if none runs); from the
    /// panel, hides it. The shells keep running while it is hidden.
    pub fn toggle_terminal(&mut self) {
        use crate::app::Focus;
        if self.terminal_open && self.focus == Focus::Terminal {
            self.terminal_open = false;
            self.focus = Focus::Editor;
            return;
        }
        if self.terminals.is_empty() && !self.start_terminal() {
            return;
        }
        self.terminal_open = true;
        self.focus = Focus::Terminal;
    }

    /// ⌃⇧` : a new shell in a new tab of the panel.
    pub fn new_terminal(&mut self) {
        if self.start_terminal() {
            self.terminal_active = self.terminals.len() - 1;
            self.terminal_open = true;
            self.focus = crate::app::Focus::Terminal;
        }
    }

    fn start_terminal(&mut self) -> bool {
        let (rows, cols) = self.terminal_size();
        match Terminal::start(&self.root, rows, cols) {
            Ok(t) => {
                self.terminals.push(t);
                true
            }
            Err(e) => {
                self.message = Some(format!("Can't start the shell: {e}"));
                false
            }
        }
    }

    /// The next (or previous) terminal tab, wrapping around.
    pub fn switch_terminal(&mut self, forward: bool) {
        let n = self.terminals.len();
        if n > 1 {
            self.terminal_active = if forward { (self.terminal_active + 1) % n } else { (self.terminal_active + n - 1) % n };
        }
    }

    /// Terminal: Kill: ends the shell on screen and closes its tab.
    pub fn kill_terminal(&mut self) {
        if self.terminal_active < self.terminals.len() {
            self.close_terminal(self.terminal_active);
        }
    }

    /// Removes a terminal's tab (its shell is killed when dropped); the panel closes with
    /// the last one.
    pub(crate) fn close_terminal(&mut self, i: usize) {
        self.terminals.remove(i);
        if self.terminal_active > i || self.terminal_active >= self.terminals.len() {
            self.terminal_active = self.terminal_active.saturating_sub(1);
        }
        if self.terminals.is_empty() {
            self.terminal_open = false;
            if self.focus == crate::app::Focus::Terminal {
                self.focus = crate::app::Focus::Editor;
            }
        }
    }

    /// The panel's last drawn size, or a guess before the first draw.
    pub(crate) fn terminal_size(&self) -> (u16, u16) {
        let r = self.layout.terminal;
        if r.height > 0 && r.width > 0 { (r.height, r.width) } else { (12, 100) }
    }

    /// Output to draw, or a shell ended (its tab closes).
    pub fn terminal_poll(&mut self) -> bool {
        let mut changed = false;
        let mut i = 0;
        while i < self.terminals.len() {
            changed |= self.terminals[i].poll();
            changed |= self.terminals[i].task_poll();
            // A task's tab stays, with its output, after it ends.
            if self.terminals[i].exited && self.terminals[i].task.is_none() {
                self.close_terminal(i);
                self.message = Some(if self.terminals.is_empty() {
                    "The terminal's shell exited".into()
                } else {
                    format!("A terminal's shell exited; {} left", self.terminals.len())
                });
                continue;
            }
            i += 1;
        }
        changed
    }
}

/// A shell title as a short tab name: without a leading "user@host:" (zsh and bash put
/// it there), and cut from the left past 24 characters so the folder or command shows.
pub fn tab_name(title: &str) -> String {
    let mut name = title.trim();
    if let Some((head, rest)) = name.split_once(':')
        && head.contains('@')
        && !head.contains(' ')
    {
        name = rest.trim();
    }
    let n = name.chars().count();
    if n > 24 { format!("…{}", name.chars().skip(n - 23).collect::<String>()) } else { name.to_string() }
}

/// The bytes a terminal sends for a key.
pub fn key_bytes(ev: KeyEvent, app_cursor: bool) -> Vec<u8> {
    let ctrl = ev.modifiers.contains(KeyModifiers::CONTROL);
    let alt = ev.modifiers.contains(KeyModifiers::ALT);
    let shift = ev.modifiers.contains(KeyModifiers::SHIFT);
    let arrow = |c: char| -> Vec<u8> {
        let m = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);
        if m > 1 {
            format!("\x1b[1;{m}{c}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    let mut out = match ev.code {
        KeyCode::Char(c) if ctrl => {
            let l = c.to_ascii_lowercase();
            match l {
                'a'..='z' => vec![l as u8 - b'a' + 1],
                ' ' | '@' | '2' => vec![0],
                '[' | '3' => vec![0x1b],
                '\\' | '4' => vec![0x1c],
                ']' | '5' => vec![0x1d],
                '^' | '6' => vec![0x1e],
                '_' | '-' | '7' => vec![0x1f],
                _ => c.to_string().into_bytes(),
            }
        }
        KeyCode::Char(c) => c.to_string().into_bytes(),
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Backspace => vec![if ctrl { 0x08 } else { 0x7f }],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Esc => vec![0x1b],
        KeyCode::Up => arrow('A'),
        KeyCode::Down => arrow('B'),
        KeyCode::Right => arrow('C'),
        KeyCode::Left => arrow('D'),
        KeyCode::Home => arrow('H'),
        KeyCode::End => arrow('F'),
        KeyCode::PageUp => b"\x1b[5~".to_vec(),
        KeyCode::PageDown => b"\x1b[6~".to_vec(),
        KeyCode::Insert => b"\x1b[2~".to_vec(),
        KeyCode::Delete => b"\x1b[3~".to_vec(),
        KeyCode::F(n) => match n {
            1 => b"\x1bOP".to_vec(),
            2 => b"\x1bOQ".to_vec(),
            3 => b"\x1bOR".to_vec(),
            4 => b"\x1bOS".to_vec(),
            5 => b"\x1b[15~".to_vec(),
            6..=10 => format!("\x1b[{}~", n + 11).into_bytes(),
            11 | 12 => format!("\x1b[{}~", n + 12).into_bytes(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    // Alt (Option) prefixes Esc, as terminals do for meta.
    if alt && matches!(ev.code, KeyCode::Char(_) | KeyCode::Backspace) {
        out.insert(0, 0x1b);
    }
    out
}

/// A vt100 color as a ratatui color.
pub fn color(c: vt100::Color) -> ratatui::style::Color {
    match c {
        vt100::Color::Default => ratatui::style::Color::Reset,
        vt100::Color::Idx(i) => ratatui::style::Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => ratatui::style::Color::Rgb(r, g, b),
    }
}

/// The line that activates a Python environment in the user's shell: the activate script
/// for fish, csh or the POSIX shells. None without an environment or a script.
fn activate_line(env: &crate::python::Env) -> Option<String> {
    let bin = env.bin()?;
    let shell = std::env::var("SHELL").unwrap_or_default();
    let script = match shell.rsplit('/').next().unwrap_or("") {
        "fish" => "activate.fish",
        "csh" | "tcsh" => "activate.csh",
        "nu" | "nushell" => return None,
        _ => "activate",
    };
    let path = bin.join(script);
    path.is_file().then(|| format!(" source '{}'\n", path.display().to_string().replace('\'', "'\\''")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_prompt_only_while_no_program_runs_in_front() {
        let dir = std::env::temp_dir();
        let wait = |t: &mut Terminal, want: bool| {
            let start = std::time::Instant::now();
            while t.at_prompt() != want && start.elapsed() < std::time::Duration::from_secs(5) {
                t.poll();
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            t.at_prompt() == want
        };
        // An interactive shell (job control) puts what it runs in its own process group.
        let mut t = Terminal::spawn(&dir, 24, 80, Some((Path::new("/bin/sh"), &["-i"]))).unwrap();
        assert!(wait(&mut t, true), "the shell at its prompt");
        t.write(b"sleep 3\n");
        assert!(wait(&mut t, false), "sleep runs in front");
        t.write(&[3]); // Ctrl+C
        assert!(wait(&mut t, true), "back at the prompt");
    }

    fn k(code: KeyCode, m: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, m)
    }

    #[test]
    fn tab_names_drop_user_and_host() {
        assert_eq!(tab_name("feryadi@Mac: ~/Project/codeos"), "~/Project/codeos");
        assert_eq!(tab_name("cargo test"), "cargo test");
        assert_eq!(tab_name("vim a.rs: 12"), "vim a.rs: 12");
        let long = tab_name("~/a/very/long/path/to/some/project/dir");
        assert_eq!(long.chars().count(), 24);
        assert!(long.starts_with('…') && long.ends_with("/some/project/dir"), "{long}");
    }

    #[test]
    fn keys_become_terminal_bytes() {
        assert_eq!(key_bytes(k(KeyCode::Char('c'), KeyModifiers::CONTROL), false), vec![3]);
        assert_eq!(key_bytes(k(KeyCode::Up, KeyModifiers::NONE), false), b"\x1b[A");
        assert_eq!(key_bytes(k(KeyCode::Up, KeyModifiers::NONE), true), b"\x1bOA");
        assert_eq!(key_bytes(k(KeyCode::Left, KeyModifiers::ALT), false), b"\x1b[1;3D");
        assert_eq!(key_bytes(k(KeyCode::Char('b'), KeyModifiers::ALT), false), b"\x1bb");
        assert_eq!(key_bytes(k(KeyCode::Enter, KeyModifiers::NONE), false), b"\r");
    }

    #[test]
    fn runs_a_shell_command() {
        let dir = std::env::temp_dir();
        let mut t = Terminal::start(&dir, 10, 40).unwrap();
        t.write(b"echo codeos-$((40+2))\r");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            t.poll();
            let text = t.parser.lock().unwrap().screen().contents();
            if text.contains("codeos-42") {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "no output: {text:?}");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}
