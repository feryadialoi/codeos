//! Merge conflicts in an open file: found from git's markers (with the base section of
//! diff3 and zdiff3), drawn with full-row colors, and resolved by keeping yours, theirs,
//! both or the base, one undo step each.

use ropey::Rope;

use crate::app::App;

/// One conflict, by line: `<<<<<<<` at `start`, `|||||||` at `base` (diff3/zdiff3 only),
/// `=======` at `sep`, `>>>>>>>` at `end`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Conflict {
    pub start: usize,
    pub base: Option<usize>,
    pub sep: usize,
    pub end: usize,
}

/// What a line of a conflict is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Yours,
    Base,
    Theirs,
    /// The `=======` line.
    Separator,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Choice {
    Yours,
    Theirs,
    Both,
    Base,
}

fn marker(line: &str, c: char) -> bool {
    let mut chars = line.chars();
    chars.by_ref().take(7).filter(|&x| x == c).count() == 7 && matches!(chars.next(), None | Some(' ' | '\n' | '\r'))
}

/// The conflicts in `text`. Markers out of order are skipped, so ordinary text such as a
/// lone `=======` underline is never taken for one.
pub fn find(text: &Rope) -> Vec<Conflict> {
    let mut out = Vec::new();
    let (mut start, mut base, mut sep) = (None, None, None);
    for (n, line) in text.lines().enumerate() {
        // Only lines starting with a marker character are looked at.
        let Some(first) = line.chars().next() else { continue };
        if !matches!(first, '<' | '|' | '=' | '>') {
            continue;
        }
        let line = line.to_string();
        if marker(&line, '<') {
            (start, base, sep) = (Some(n), None, None);
        } else if marker(&line, '|') && start.is_some() && sep.is_none() {
            base = Some(n);
        } else if marker(&line, '=') && start.is_some() && sep.is_none() {
            sep = Some(n);
        } else if marker(&line, '>')
            && let (Some(s), Some(m)) = (start, sep)
        {
            out.push(Conflict { start: s, base, sep: m, end: n });
            (start, base, sep) = (None, None, None);
        }
    }
    out
}

impl Conflict {
    pub fn contains(&self, line: usize) -> bool {
        line >= self.start && line <= self.end
    }

    /// The part a line is in; marker lines belong to the section they open or close.
    pub fn part(&self, line: usize) -> Part {
        if line == self.sep {
            Part::Separator
        } else if line > self.sep {
            Part::Theirs
        } else if self.base.is_some_and(|b| line >= b) {
            Part::Base
        } else {
            Part::Yours
        }
    }

    /// The lines of each part's text (markers excluded), as ranges.
    fn lines(&self, part: Part) -> std::ops::Range<usize> {
        match part {
            Part::Yours => self.start + 1..self.base.unwrap_or(self.sep),
            Part::Base => self.base.map_or(0..0, |b| b + 1..self.sep),
            Part::Theirs => self.sep + 1..self.end,
            Part::Separator => 0..0,
        }
    }

    /// The text that replaces the whole conflict for a choice.
    pub fn resolved(&self, text: &Rope, choice: Choice) -> String {
        let take = |r: std::ops::Range<usize>| r.map(|l| text.line(l).to_string()).collect::<String>();
        match choice {
            Choice::Yours => take(self.lines(Part::Yours)),
            Choice::Theirs => take(self.lines(Part::Theirs)),
            Choice::Base => take(self.lines(Part::Base)),
            Choice::Both => take(self.lines(Part::Yours)) + &take(self.lines(Part::Theirs)),
        }
    }
}

/// Whether a file's text on disk still has a conflict.
pub fn has_conflicts(path: &std::path::Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|t| !find(&Rope::from_str(&t)).is_empty())
}

impl App {
    /// The conflict keys, when they apply here; true when one was used.
    pub fn conflict_key(&mut self, chord: crate::keymap::Chord) -> bool {
        use crate::keymap::{ALT, SHIFT};
        use ratatui::crossterm::event::KeyCode;
        match (chord.mods, chord.key) {
            (ALT, KeyCode::Char(c @ ('1' | '2' | '3' | '0'))) => self.resolve_conflict(Some(match c {
                '1' => Choice::Yours,
                '2' => Choice::Theirs,
                '3' => Choice::Both,
                _ => Choice::Base,
            })),
            (ALT, KeyCode::Enter) => self.resolve_conflict(None),
            (0, KeyCode::F(7)) => self.jump_conflict(true),
            (SHIFT, KeyCode::F(7)) => self.jump_conflict(false),
            _ => false,
        }
    }

    /// The conflict under the cursor, and its number of all.
    fn conflict_here(&mut self) -> Option<(Conflict, usize, usize)> {
        let e = self.current()?;
        let line = e.line_of(e.cursor);
        let all = find(&e.file.text);
        let i = all.iter().position(|c| c.contains(line))?;
        Some((all[i], i + 1, all.len()))
    }

    /// ⌥1 ⌥2 ⌥3 ⌥0: keeps one side (or both, or the base) of the conflict at the cursor.
    /// `None` keeps the part the cursor is in (⌥⏎). False when the cursor is in none.
    pub fn resolve_conflict(&mut self, choice: Option<Choice>) -> bool {
        let Some((c, _, total)) = self.conflict_here() else { return false };
        let Some(e) = self.editor() else { return false };
        let line = e.line_of(e.cursor);
        let choice = choice.unwrap_or(match c.part(line) {
            Part::Theirs => Choice::Theirs,
            Part::Base => Choice::Base,
            _ => Choice::Yours,
        });
        if choice == Choice::Base && c.base.is_none() {
            self.message = Some("This conflict has no base section (set merge.conflictstyle to zdiff3 for one)".into());
            return true;
        }
        let text = c.resolved(&e.file.text, choice);
        let from = e.line_start(c.start);
        let to = if c.end + 1 < e.line_count() { e.line_start(c.end + 1) } else { e.len() };
        e.begin_group();
        e.replace_range(from, to, &text);
        e.end_group();
        e.set_cursor(from.min(e.len()));
        self.follow_cursor = true;
        let left = total - 1;
        self.message = Some(if left == 0 {
            "No conflicts left: save, then stage the file in Source Control (s) to mark it resolved".into()
        } else {
            format!("{left} conflict{} left (F7 for the next)", if left == 1 { "" } else { "s" })
        });
        true
    }

    /// F7 / ⇧F7, vim ]x [x: the next (or previous) conflict, wrapping around. False when
    /// the file has none.
    pub fn jump_conflict(&mut self, forward: bool) -> bool {
        let Some(e) = self.editor() else { return false };
        let all = find(&e.file.text);
        if all.is_empty() {
            return false;
        }
        let line = e.line_of(e.cursor);
        let target = if forward {
            all.iter().find(|c| c.start > line).or(all.first())
        } else {
            all.iter().rev().find(|c| c.start < line && !c.contains(line)).or(all.last())
        };
        if let Some(c) = target.copied() {
            let n = all.iter().position(|x| *x == c).map_or(0, |i| i + 1);
            e.go_to_line(c.start, 0);
            self.follow_cursor = true;
            self.message = Some(format!("Conflict {n} of {}", all.len()));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZDIFF3: &str = "fn total() {\n<<<<<<< HEAD\n    a + b\n||||||| base\n    a\n=======\n    a + b + c\n>>>>>>> feature\n}\n";

    #[test]
    fn finds_conflicts_with_and_without_base() {
        let t = Rope::from_str(ZDIFF3);
        assert_eq!(find(&t), vec![Conflict { start: 1, base: Some(3), sep: 5, end: 7 }]);
        let plain = Rope::from_str("<<<<<<< ours\nx\n=======\ny\n>>>>>>> theirs\n");
        assert_eq!(find(&plain), vec![Conflict { start: 0, base: None, sep: 2, end: 4 }]);
        // A Markdown underline and stray markers are not conflicts.
        assert!(find(&Rope::from_str("Title\n=======\n>>>>>>> x\n")).is_empty());
        assert!(find(&Rope::from_str("<<<<<<<< eight\n=======\n>>>>>>>\n")).is_empty());
    }

    #[test]
    fn resolves_each_choice() {
        let t = Rope::from_str(ZDIFF3);
        let c = find(&t)[0];
        assert_eq!(c.resolved(&t, Choice::Yours), "    a + b\n");
        assert_eq!(c.resolved(&t, Choice::Theirs), "    a + b + c\n");
        assert_eq!(c.resolved(&t, Choice::Base), "    a\n");
        assert_eq!(c.resolved(&t, Choice::Both), "    a + b\n    a + b + c\n");
        assert_eq!((c.part(1), c.part(2), c.part(4), c.part(5), c.part(6), c.part(7)), (Part::Yours, Part::Yours, Part::Base, Part::Separator, Part::Theirs, Part::Theirs));
    }
}
