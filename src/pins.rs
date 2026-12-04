//! Pinned files, as harpoon has them: a short list per project of the files you go back and
//! forth between. `Space M` pins or unpins the current file, `Space 1` to `Space 9` open pin 1
//! to 9, and `Space '` lists them to open, reorder (J / K) or remove (dd). Saved with the
//! session in state.json.

use std::path::PathBuf;

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::App;
use crate::keymap::{ALT, CMD, CTRL, Chord};
use crate::palette::{Item, Mode, Palette, Target};

#[derive(Default)]
pub struct Pins {
    /// The pinned files, pin 1 first.
    pub list: Vec<PathBuf>,
    /// A `d` typed in the list, waiting for the second.
    pending_d: bool,
}

impl Pins {
    /// Pins `path` at the end, or unpins it. Returns its number when pinned now.
    pub fn toggle(&mut self, path: PathBuf) -> Option<usize> {
        match self.list.iter().position(|p| *p == path) {
            Some(i) => {
                self.list.remove(i);
                None
            }
            None => {
                self.list.push(path);
                Some(self.list.len())
            }
        }
    }

    /// Swaps pin `i` with its neighbor above (`up`) or below. Returns where it went.
    pub fn shift(&mut self, i: usize, up: bool) -> usize {
        let j = if up { i.checked_sub(1) } else { Some(i + 1).filter(|&j| j < self.list.len()) };
        match j {
            Some(j) if i < self.list.len() => {
                self.list.swap(i, j);
                j
            }
            _ => i,
        }
    }
}

impl App {
    /// Space M: pins the current file, or unpins it.
    pub fn toggle_pin(&mut self) {
        let Some(path) = self.current().and_then(|e| e.file.path.clone()) else {
            self.message = Some("Save the file first to pin it".into());
            return;
        };
        let name = self.relative(&path);
        self.message = Some(match self.pins.toggle(path) {
            Some(n) if n <= 9 => format!("Pinned {name} as {n} (Space {n} opens it, Space ' lists the pins)"),
            Some(n) => format!("Pinned {name} as {n} (Space ' lists the pins)"),
            None => format!("Unpinned {name}"),
        });
    }

    /// Space 1 to Space 9: opens pin `n` (from 1).
    pub fn open_pin(&mut self, n: usize) {
        let Some(path) = n.checked_sub(1).and_then(|i| self.pins.list.get(i)).cloned() else {
            self.message = Some(format!("No pin {n} (Space M pins the current file)"));
            return;
        };
        if !path.exists() {
            self.message = Some(format!("Pin {n}, {}, is no longer on disk (Space ' and dd removes it)", self.relative(&path)));
            return;
        }
        self.open(&path);
    }

    pub(crate) fn pin_items(&self) -> Vec<Item> {
        self.pins
            .list
            .iter()
            .enumerate()
            .map(|(i, p)| {
                // The folder (the list shows the name first), then the key that opens it.
                let rel = self.relative(p);
                let dir = std::path::Path::new(&rel).parent().map(|d| d.to_string_lossy().into_owned()).filter(|d| !d.is_empty());
                let key = (i < 9).then(|| format!("Space {}", i + 1));
                let detail = [dir, key].into_iter().flatten().collect::<Vec<_>>().join(" · ");
                Item { label: rel, detail, target: Target::File(p.clone()) }
            })
            .collect()
    }

    /// Space ': the pins in a list that starts in its Normal mode, as harpoon's menu.
    pub fn show_pins(&mut self) {
        if self.pins.list.is_empty() {
            self.message = Some("No pinned files yet (Space M pins the current file)".into());
            return;
        }
        let mut p = Palette::new(Mode::Pins, self.pin_items(), String::new());
        // The current file's pin selected, when it has one.
        let here = self.current().and_then(|e| e.file.path.clone());
        if let Some(i) = self.pins.list.iter().position(|p| Some(p) == here.as_ref()) {
            p.selected = i;
        }
        p.normal = true;
        self.pins.pending_d = false;
        self.palette = Some(p);
    }

    /// The list's own keys in its Normal mode: J / K move the selected pin, dd removes it.
    pub(crate) fn pins_key(&mut self, chord: Chord, ev: &KeyEvent) -> bool {
        let Some(p) = self.palette.as_ref() else { return false };
        if p.mode != Mode::Pins || !p.normal || chord.mods & (CMD | CTRL | ALT) != 0 {
            return false;
        }
        let KeyCode::Char(c) = ev.code else {
            self.pins.pending_d = false;
            return false;
        };
        let pending = std::mem::take(&mut self.pins.pending_d);
        let filtered = !p.input.is_empty();
        let Some(i) = p.matches.get(p.selected).map(|m| m.item) else { return matches!(c, 'J' | 'K' | 'd') };
        let selected = match c {
            'J' | 'K' if filtered => {
                self.message = Some("Clear the filter to reorder the pins".into());
                return true;
            }
            'J' | 'K' => self.pins.shift(i, c == 'K'),
            'd' if !pending => {
                self.pins.pending_d = true;
                return true;
            }
            'd' => {
                let gone = self.pins.list.remove(i);
                self.message = Some(format!("Unpinned {}", self.relative(&gone)));
                i
            }
            _ => return false,
        };
        let input = p.input.clone();
        let mut p = Palette::new(Mode::Pins, self.pin_items(), input);
        p.normal = true;
        p.selected = selected.min(p.matches.len().saturating_sub(1));
        self.palette = Some(p);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(files: &[&str]) -> App {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("codeos-pins-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        for f in files {
            std::fs::write(dir.join(f), "x\n").unwrap();
        }
        let dir = dir.canonicalize().unwrap();
        let first = dir.join(files[0]);
        let mut a = App::new(dir, Some(first), crate::keymap::Keymap::defaults(), Vec::new(), crate::config::Config::for_tests());
        a.clipboard = crate::clipboard::Clipboard::memory();
        a
    }

    fn name(a: &App) -> String {
        a.current().unwrap().file.name()
    }

    fn names(a: &App) -> Vec<String> {
        a.pins.list.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn space_keys_pin_open_and_unpin() {
        let mut a = app(&["a.go", "b.go", "c.go"]);
        a.vim_feed(" M");
        a.ex_command("e b.go");
        a.vim_feed(" M");
        assert_eq!(names(&a), ["a.go", "b.go"]);
        a.vim_feed(" 1");
        assert_eq!(name(&a), "a.go");
        a.vim_feed(" 2");
        assert_eq!(name(&a), "b.go");
        a.vim_feed(" 3");
        assert_eq!(a.message.as_deref(), Some("No pin 3 (Space M pins the current file)"));
        // Space M again unpins.
        a.vim_feed(" M");
        assert_eq!(names(&a), ["a.go"]);
    }

    #[test]
    fn the_list_reorders_removes_and_opens() {
        let mut a = app(&["a.go", "b.go", "c.go"]);
        for f in ["a.go", "b.go", "c.go"] {
            a.ex_command(&format!("e {f}"));
            a.toggle_pin();
        }
        a.show_pins();
        // The current file's pin is selected: c.go, third.
        assert_eq!(a.palette.as_ref().unwrap().selected, 2);
        a.vim_feed("K");
        assert_eq!(names(&a), ["a.go", "c.go", "b.go"]);
        assert_eq!(a.palette.as_ref().unwrap().selected, 1);
        a.vim_feed("gg");
        a.vim_feed("dd");
        assert_eq!(names(&a), ["c.go", "b.go"]);
        a.vim_feed("J");
        assert_eq!(names(&a), ["b.go", "c.go"]);
        a.vim_feed("k\r");
        assert!(a.palette.is_none());
        assert_eq!(name(&a), "b.go");
    }

    #[test]
    fn shift_stays_inside_the_list() {
        let mut p = Pins { list: vec!["a".into(), "b".into()], pending_d: false };
        assert_eq!(p.shift(0, true), 0);
        assert_eq!(p.shift(1, false), 1);
        assert_eq!(p.shift(0, false), 1);
        assert_eq!(p.list, [PathBuf::from("b"), PathBuf::from("a")]);
    }
}
