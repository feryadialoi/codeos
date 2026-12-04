//! Jump labels, as flash.nvim has them: `s` then a few characters, and every place on screen
//! that matches gets a label of one or two letters drawn over it; typing the label jumps
//! there. The keys live in vim.rs; this is the search and the labelling.

use crate::editor::Editor;

/// The letters labels are made of, the easiest to reach first.
const LETTERS: &str = "asdfghjklqwertyuiopzxcvbnm";

/// A jump being typed.
pub struct Flash {
    pub pattern: String,
    /// The operator the jump is for (d, c, >, ...), or None to move the cursor.
    pub op: Option<char>,
    /// Where the cursor was: labels go to the nearest matches first.
    pub origin: usize,
    /// Each match on screen as a character range, and its label (empty when labels ran out).
    pub matches: Vec<(usize, usize, String)>,
    /// The first letter of a two-letter label, typed.
    pub first: Option<char>,
}

impl Flash {
    pub fn new(op: Option<char>, origin: usize) -> Flash {
        Flash { pattern: String::new(), op, origin, matches: Vec::new(), first: None }
    }

    /// Finds the pattern on `lines` again and gives the matches labels.
    pub fn update(&mut self, e: &Editor, lines: &[usize]) {
        self.first = None;
        let mut found = find(e, lines, &self.pattern, self.origin);
        // The letter after the match at the cursor counts too, but jumping there goes nowhere.
        let next = following(e, &found, &self.pattern);
        found.retain(|m| m.0 != self.origin);
        let labels = labels(&found, &next);
        self.matches = found.into_iter().zip(labels).map(|((a, b), l)| (a, b, l)).collect();
    }

    /// What a typed letter does: Some(pos) jumps there, None waits for more (a two-letter
    /// label's first letter, or a letter for the pattern, which the caller adds).
    pub fn label_key(&mut self, c: char) -> Option<Option<usize>> {
        let typed = match self.first.take() {
            Some(f) => format!("{f}{c}"),
            None => c.to_string(),
        };
        if let Some(m) = self.matches.iter().find(|m| m.2 == typed) {
            return Some(Some(m.0));
        }
        if typed.len() == 1 && self.matches.iter().any(|m| m.2.starts_with(c)) {
            self.first = Some(c);
            return Some(None);
        }
        // A second letter that is no label: the first one is dropped, nothing more.
        if typed.len() == 2 {
            return Some(None);
        }
        None
    }
}

/// Whether the pattern ignores case: when it has no capital letter, as smartcase does.
fn ignore_case(pattern: &str) -> bool {
    !pattern.chars().any(char::is_uppercase)
}

/// Every match of `pattern` on `lines`, nearest to `origin` first.
fn find(e: &Editor, lines: &[usize], pattern: &str, origin: usize) -> Vec<(usize, usize)> {
    if pattern.is_empty() {
        return Vec::new();
    }
    let fold = ignore_case(pattern);
    let norm = |s: &str| if fold { s.to_lowercase() } else { s.to_string() };
    let want: Vec<char> = norm(pattern).chars().collect();
    let mut out = Vec::new();
    for &line in lines {
        let start = e.line_start(line);
        let chars: Vec<char> = norm(&e.line_text(line)).chars().collect();
        // Lowercasing can change a line's length (rare letters); such a line is skipped.
        if chars.len() != e.line_end(line) - start {
            continue;
        }
        let mut i = 0;
        while i + want.len() <= chars.len() {
            if chars[i..i + want.len()] == want[..] {
                out.push((start + i, start + i + want.len()));
                i += want.len();
            } else {
                i += 1;
            }
        }
    }
    let line_of = |p: usize| e.line_of(p);
    let (ol, oc) = (line_of(origin), origin - e.line_start(line_of(origin)));
    out.sort_by_key(|&(a, _)| {
        let l = line_of(a);
        (l.abs_diff(ol), (a - e.line_start(l)).abs_diff(oc))
    });
    out
}

/// The letters right after the matches, which could continue the pattern.
fn following(e: &Editor, matches: &[(usize, usize)], pattern: &str) -> Vec<char> {
    let fold = ignore_case(pattern);
    matches.iter().filter_map(|&(_, b)| e.char_at(b)).flat_map(|c| if fold { c.to_lowercase().collect::<Vec<_>>() } else { vec![c] }).collect()
}

/// Labels for the matches, in order. A letter in `next` (one that could continue the
/// pattern) is never a label, so typing on extends the search instead. One letter each
/// while they last, else two letters each.
fn labels(matches: &[(usize, usize)], next: &[char]) -> Vec<String> {
    let free: Vec<char> = LETTERS.chars().filter(|c| !next.contains(c) && !next.contains(&c.to_ascii_uppercase())).collect();
    if matches.len() <= free.len() {
        return free.iter().take(matches.len()).map(|c| c.to_string()).collect();
    }
    let pairs = free.iter().flat_map(|a| free.iter().map(move |b| format!("{a}{b}")));
    pairs.chain(std::iter::repeat_with(String::new)).take(matches.len()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(text: &str) -> Editor {
        let mut e = Editor::new(crate::file::File::untitled());
        e.insert_at(0, text);
        e
    }

    #[test]
    fn matches_are_labelled_nearest_first_without_letters_that_continue_them() {
        let e = editor("ab ad ab\naf ab\n");
        let lines: Vec<usize> = (0..e.line_count()).collect();
        let mut f = Flash::new(None, 3);
        f.pattern = "a".into();
        f.update(&e, &lines);
        // After "a" come b, d and f: none of them is a label.
        assert!(f.matches.iter().all(|m| !["b", "d", "f"].contains(&m.2.as_str())));
        assert_eq!(f.matches[0].0, 0);
        assert_eq!(f.matches.len(), 4, "the match at the cursor is left out");
        f.pattern = "ab".into();
        f.update(&e, &lines);
        assert_eq!(f.matches.iter().map(|m| m.0).collect::<Vec<_>>(), [0, 6, 12]);
        assert_eq!(f.matches[1].2, "s");
        assert_eq!(f.label_key('s'), Some(Some(6)));
        assert_eq!(f.label_key('z'), None, "not a label: a letter for the pattern");
    }

    #[test]
    fn two_letter_labels_when_one_letter_runs_out() {
        let e = editor(&"x ".repeat(40));
        let mut f = Flash::new(None, 1);
        f.pattern = "x".into();
        f.update(&e, &[0]);
        assert_eq!(f.matches.len(), 40);
        assert!(f.matches.iter().all(|m| m.2.chars().count() == 2));
        let label = f.matches[5].2.clone();
        let mut keys = label.chars();
        assert_eq!(f.label_key(keys.next().unwrap()), Some(None));
        assert_eq!(f.label_key(keys.next().unwrap()), Some(Some(f.matches[5].0)));
    }

    #[test]
    fn a_capital_letter_makes_the_search_exact() {
        let e = editor("Foo foo FOO\n");
        let mut f = Flash::new(None, 3);
        f.pattern = "foo".into();
        f.update(&e, &[0]);
        assert_eq!(f.matches.len(), 3);
        f.pattern = "Foo".into();
        f.update(&e, &[0]);
        assert_eq!(f.matches.len(), 1);
    }
}
