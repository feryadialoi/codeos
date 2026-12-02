//! The UI's own colors for dark and light terminals. Syntax colors come from the terminal's
//! palette, so they follow its theme already; these are the fixed shades CodeOS draws
//! (selection, current row, indent guides, accent).

use std::io::{Read, Write};
use std::sync::atomic::{AtomicU8, Ordering};

use ratatui::style::Color;

pub struct Theme {
    pub accent: Color,
    pub selection: Color,
    pub row: Color,
    pub guides: [Color; 6],
    /// The line the debugger stopped on.
    pub exec: Color,
    /// Text that stands out: titles, the active tab, the cursor's line number.
    pub strong: Color,
    /// Merge conflict rows: yours, the base, theirs; each plain and with the cursor in it.
    pub conflict: [(Color, Color); 3],
}

pub const DARK: Theme = Theme {
    accent: Color::Cyan,
    selection: Color::Rgb(38, 79, 120),
    row: Color::Rgb(44, 49, 58),
    guides: [
        Color::Rgb(92, 84, 52),
        Color::Rgb(56, 86, 64),
        Color::Rgb(54, 78, 104),
        Color::Rgb(88, 64, 100),
        Color::Rgb(46, 88, 92),
        Color::Rgb(100, 64, 70),
    ],
    exec: Color::Rgb(62, 54, 20),
    strong: Color::White,
    conflict: [
        (Color::Rgb(28, 56, 38), Color::Rgb(42, 96, 58)),
        (Color::Rgb(44, 44, 50), Color::Rgb(74, 74, 84)),
        (Color::Rgb(28, 44, 76), Color::Rgb(42, 68, 122)),
    ],
};

pub const LIGHT: Theme = Theme {
    accent: Color::Blue,
    selection: Color::Rgb(173, 214, 255),
    row: Color::Rgb(232, 236, 242),
    guides: [
        Color::Rgb(214, 196, 120),
        Color::Rgb(150, 198, 160),
        Color::Rgb(150, 180, 220),
        Color::Rgb(196, 164, 214),
        Color::Rgb(140, 200, 206),
        Color::Rgb(222, 160, 166),
    ],
    exec: Color::Rgb(250, 236, 170),
    strong: Color::Black,
    conflict: [
        (Color::Rgb(218, 242, 222), Color::Rgb(168, 226, 180)),
        (Color::Rgb(234, 234, 236), Color::Rgb(206, 206, 214)),
        (Color::Rgb(218, 230, 250), Color::Rgb(168, 198, 242)),
    ],
};

/// The theme in use: 1 light, else dark. AUTO: what "auto" found at startup (0 not asked,
/// 1 dark, 2 light), so switching back to auto needs no new question to the terminal.
static LIGHT_ON: AtomicU8 = AtomicU8::new(0);
static AUTO: AtomicU8 = AtomicU8::new(0);

/// The theme in use (dark until one is chosen).
pub fn theme() -> &'static Theme {
    if LIGHT_ON.load(Ordering::Relaxed) == 1 { &LIGHT_THEME } else { &DARK }
}

const LIGHT_THEME: Theme = LIGHT;

/// Changes the theme while running: "dark", "light", or "auto" (what startup found).
pub fn set(setting: &str) {
    let light = match setting {
        "light" => true,
        "dark" => false,
        _ => AUTO.load(Ordering::Relaxed) == 2,
    };
    LIGHT_ON.store(light as u8, Ordering::Relaxed);
}

/// Whether startup asked the terminal, so "auto" is known now.
pub fn auto_known() -> bool {
    AUTO.load(Ordering::Relaxed) != 0
}

/// Chooses the theme once at startup: "dark", "light", or "auto" (the terminal's background).
pub fn choose(setting: &str) {
    let light = match setting {
        "light" => true,
        "dark" => false,
        _ => {
            let light = terminal_background().is_some_and(|(r, g, b)| luminance(r, g, b) > 0.5);
            AUTO.store(if light { 2 } else { 1 }, Ordering::Relaxed);
            light
        }
    };
    LIGHT_ON.store(light as u8, Ordering::Relaxed);
}

fn luminance(r: u16, g: u16, b: u16) -> f64 {
    (0.2126 * r as f64 + 0.7152 * g as f64 + 0.0722 * b as f64) / 65535.0
}

/// Parses an OSC 11 answer, `ESC ] 11 ; rgb:RRRR/GGGG/BBBB` (2 to 4 hex digits each).
pub fn parse_background(answer: &str) -> Option<(u16, u16, u16)> {
    let rgb = &answer[answer.find("rgb:")? + 4..];
    let mut parts = rgb.split('/').map(|p| {
        let hex: String = p.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
        let v = u16::from_str_radix(&hex, 16).ok()?;
        // Scale to 16 bits.
        Some(match hex.len() {
            1 => v * 0x1111,
            2 => v * 0x101,
            3 => (v << 4) | (v >> 8),
            _ => v,
        })
    });
    Some((parts.next()??, parts.next()??, parts.next()??))
}

/// Asks the terminal for its background color. A Device Attributes query follows, which
/// every terminal answers, so a terminal that ignores the first is not waited on.
fn terminal_background() -> Option<(u16, u16, u16)> {
    use ratatui::crossterm::terminal;
    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        return None;
    }
    terminal::enable_raw_mode().ok()?;
    let mut out = std::io::stdout();
    let _ = out.write_all(b"\x1b]11;?\x1b\\\x1b[c");
    let _ = out.flush();
    let mut answer = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(300);
    let mut stdin = std::io::stdin();
    while std::time::Instant::now() < deadline {
        let mut fds = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd for stdin, which outlives the call.
        let ready = unsafe { libc::poll(&mut fds, 1, 50) };
        if ready <= 0 {
            continue;
        }
        let mut buf = [0u8; 256];
        match stdin.read(&mut buf) {
            Ok(n) if n > 0 => answer.extend_from_slice(&buf[..n]),
            _ => break,
        }
        // The Device Attributes answer, ESC [ ? ... c, comes last.
        let text = String::from_utf8_lossy(&answer);
        if let Some(i) = text.rfind("\x1b[?")
            && text[i..].contains('c')
        {
            break;
        }
    }
    let _ = terminal::disable_raw_mode();
    parse_background(&String::from_utf8_lossy(&answer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_background_answer() {
        assert_eq!(parse_background("\x1b]11;rgb:ffff/ffff/ffff\x1b\\\x1b[?62;c"), Some((0xffff, 0xffff, 0xffff)));
        assert_eq!(parse_background("\x1b]11;rgb:1e/1e/2e\x07"), Some((0x1e1e, 0x1e1e, 0x2e2e)));
        assert_eq!(parse_background("\x1b[?62;c"), None);
        assert!(luminance(0xffff, 0xffff, 0xffff) > 0.5);
        assert!(luminance(0x1e1e, 0x1e1e, 0x2e2e) < 0.5);
    }
}
