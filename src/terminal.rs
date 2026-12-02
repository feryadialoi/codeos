//! The Terminal panel: the user's shell in a pseudo terminal, its screen kept by vt100.

use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

/// Lines kept above the screen.
const SCROLLBACK: usize = 5000;

pub struct Terminal {
    pub parser: Arc<Mutex<vt100::Parser>>,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    /// A message per chunk of output; disconnected when the shell exits.
    output: Receiver<()>,
    pub size: (u16, u16),
    pub exited: bool,
}

fn nz(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n.max(1)).unwrap_or(NonZeroU16::MIN)
}

impl Terminal {
    /// Starts the login shell in `cwd`, `rows` by `cols`.
    pub fn start(cwd: &Path, rows: u16, cols: u16) -> Result<Terminal, String> {
        let size = PtySize { rows: rows.max(1), cols: cols.max(1), pixel_width: 0, pixel_height: 0 };
        let pair = native_pty_system().openpty(size).map_err(|e| e.to_string())?;
        let mut cmd = CommandBuilder::new_default_prog();
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        let parser = Arc::new(Mutex::new(vt100::Parser::new(nz(rows), nz(cols), SCROLLBACK)));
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
        Ok(Terminal { parser, master: pair.master, writer, child, output, size: (rows, cols), exited: false })
    }

    /// Whether new output arrived since the last call; marks the shell exited when it ended.
    pub fn poll(&mut self) -> bool {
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
    /// ⌃` : opens the panel and focuses it; from the panel, hides it.
    pub fn toggle_terminal(&mut self) {
        use crate::app::Focus;
        if self.terminal_open && self.focus == Focus::Terminal {
            self.terminal_open = false;
            self.focus = Focus::Editor;
            return;
        }
        if self.terminal.as_ref().is_none_or(|t| t.exited) {
            let (rows, cols) = self.terminal_size();
            match Terminal::start(&self.root, rows, cols) {
                Ok(t) => self.terminal = Some(t),
                Err(e) => {
                    self.message = Some(format!("Can't start the shell: {e}"));
                    return;
                }
            }
        }
        self.terminal_open = true;
        self.focus = Focus::Terminal;
    }

    /// The panel's last drawn size, or a guess before the first draw.
    fn terminal_size(&self) -> (u16, u16) {
        let r = self.layout.terminal;
        if r.height > 0 && r.width > 0 { (r.height, r.width) } else { (12, 100) }
    }

    /// Output to draw, or the shell ended (the panel closes).
    pub fn terminal_poll(&mut self) -> bool {
        let Some(t) = self.terminal.as_mut() else { return false };
        let changed = t.poll();
        if t.exited {
            self.terminal = None;
            self.terminal_open = false;
            if self.focus == crate::app::Focus::Terminal {
                self.focus = crate::app::Focus::Editor;
            }
            self.message = Some("The terminal's shell exited".into());
        }
        changed
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn k(code: KeyCode, m: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, m)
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
