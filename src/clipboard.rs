//! Copy and paste through the system clipboard, with OSC 52 when there is none (over SSH).

use std::io::Write;

pub struct Clipboard {
    system: Option<arboard::Clipboard>,
    /// The last text CodeOS copied, and whether it was a whole line.
    last: String,
    last_whole_line: bool,
    /// Off in tests, which must not touch the terminal or the system clipboard.
    osc52: bool,
    /// Vim's "a: the register the next copy or paste uses instead of the clipboard. `+`
    /// and `*` are the clipboard itself, `_` drops what is copied.
    pub register: Option<char>,
    registers: std::collections::HashMap<char, (String, bool)>,
}

impl Clipboard {
    pub fn new() -> Clipboard {
        Clipboard {
            system: arboard::Clipboard::new().ok(),
            last: String::new(),
            last_whole_line: false,
            osc52: true,
            register: None,
            registers: Default::default(),
        }
    }

    /// A clipboard that only lives in memory.
    #[cfg(test)]
    pub fn memory() -> Clipboard {
        Clipboard {
            system: None,
            last: String::new(),
            last_whole_line: false,
            osc52: false,
            register: None,
            registers: Default::default(),
        }
    }

    pub fn copy(&mut self, text: String, whole_line: bool) {
        match self.register {
            Some('_') => return,
            // "A appends to "a.
            Some(r) if r.is_ascii_uppercase() => {
                let slot = self.registers.entry(r.to_ascii_lowercase()).or_default();
                slot.0.push_str(&text);
                slot.1 |= whole_line;
                return;
            }
            Some(r) if r.is_ascii_alphanumeric() => {
                self.registers.insert(r, (text, whole_line));
                return;
            }
            _ => {}
        }
        let copied = self.system.as_mut().is_some_and(|c| c.set_text(text.clone()).is_ok());
        if !copied && self.osc52 {
            // OSC 52 asks the terminal itself to put the text on the clipboard.
            let mut out = std::io::stdout();
            let _ = write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()));
            let _ = out.flush();
        }
        self.last = text;
        self.last_whole_line = whole_line;
    }

    /// The named registers with text, by name: their text and whether it is whole lines.
    pub fn named(&self) -> Vec<(char, String, bool)> {
        let mut out: Vec<(char, String, bool)> = self.registers.iter().filter(|(_, v)| !v.0.is_empty()).map(|(c, v)| (*c, v.0.clone(), v.1)).collect();
        out.sort_by_key(|r| r.0);
        out
    }

    /// The clipboard's text, and whether it is a whole line CodeOS copied.
    pub fn paste(&mut self) -> (String, bool) {
        if let Some(r) = self.register.filter(|r| r.is_ascii_alphanumeric()) {
            return self.registers.get(&r.to_ascii_lowercase()).cloned().unwrap_or_default();
        }
        match self.system.as_mut().and_then(|c| c.get_text().ok()) {
            Some(text) => {
                let whole = self.last_whole_line && text == self.last;
                (text, whole)
            }
            None => (self.last.clone(), self.last_whole_line),
        }
    }
}

fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | (*b as u32) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_matches_known_values() {
        assert_eq!(super::base64(b"Man"), "TWFu");
        assert_eq!(super::base64(b"Ma"), "TWE=");
        assert_eq!(super::base64(b"M"), "TQ==");
        assert_eq!(super::base64(b""), "");
    }
}
