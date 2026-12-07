//! Snippets: LSP snippet syntax (`$1`, `${1:default}`, `${1|a,b|}`, `$0`, variables) expanded
//! into text with tabstops, and the session that walks them with Tab and Shift-Tab.
//!
//! The session lives on the Editor (`Editor::snippet`), so every edit that goes through the
//! editor moves the tabstops with the text. Anything else that changes the text (undo, a
//! language server's edits) changes its length behind the session's back, and that ends it.

use std::collections::HashMap;
use std::path::Path;

use ratatui::crossterm::event::KeyCode;
use serde_json::{Value, json};

use crate::app::{App, Focus};
use crate::editor::{Cursor, Editor};
use crate::keymap::{Chord, SHIFT};

// ---- parsing -------------------------------------------------------------------------------

/// Snippet text with its tabstops: (number, start, end) in chars, in text order. A tabstop
/// with the same number more than once is mirrored.
#[derive(Debug, Default, PartialEq)]
pub struct Expansion {
    pub text: String,
    pub stops: Vec<(u32, usize, usize)>,
}

#[derive(Clone, Debug)]
enum Node {
    Text(String),
    Stop(u32, Vec<Node>),
}

struct Parser<'a> {
    chars: Vec<char>,
    i: usize,
    var: &'a dyn Fn(&str) -> Option<String>,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.i).copied()
    }

    /// Text and tabstops up to the end, or (`nested`) up to an unescaped `}`.
    fn any(&mut self, nested: bool) -> Vec<Node> {
        let mut out = Vec::new();
        let mut text = String::new();
        while let Some(c) = self.peek() {
            if nested && c == '}' {
                break;
            }
            match c {
                '\\' => {
                    self.i += 1;
                    match self.peek() {
                        Some(n @ ('$' | '}' | '\\')) => {
                            text.push(n);
                            self.i += 1;
                        }
                        _ => text.push('\\'),
                    }
                }
                '$' => {
                    let at = self.i;
                    match self.dollar() {
                        Some(nodes) => {
                            if !text.is_empty() {
                                out.push(Node::Text(std::mem::take(&mut text)));
                            }
                            out.extend(nodes);
                        }
                        None => {
                            self.i = at + 1;
                            text.push('$');
                        }
                    }
                }
                c => {
                    text.push(c);
                    self.i += 1;
                }
            }
        }
        if !text.is_empty() {
            out.push(Node::Text(text));
        }
        out
    }

    fn int(&mut self) -> Option<u32> {
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        self.chars[start..self.i].iter().collect::<String>().parse().ok()
    }

    fn name(&mut self) -> Option<String> {
        if !self.peek().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') {
            return None;
        }
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
            self.i += 1;
        }
        Some(self.chars[start..self.i].iter().collect())
    }

    fn eat(&mut self, c: char) -> bool {
        let ok = self.peek() == Some(c);
        if ok {
            self.i += 1;
        }
        ok
    }

    /// What a `$` at `self.i` starts, or None when it is plain text.
    fn dollar(&mut self) -> Option<Vec<Node>> {
        self.i += 1;
        if let Some(n) = self.int() {
            return Some(vec![Node::Stop(n, Vec::new())]);
        }
        if let Some(name) = self.name() {
            return Some(self.variable(&name, None));
        }
        if !self.eat('{') {
            return None;
        }
        if let Some(n) = self.int() {
            if self.eat('}') {
                return Some(vec![Node::Stop(n, Vec::new())]);
            }
            if self.eat(':') {
                let inner = self.any(true);
                return self.eat('}').then(|| vec![Node::Stop(n, inner)]);
            }
            if self.eat('|') {
                let first = self.choices()?;
                return Some(vec![Node::Stop(n, vec![Node::Text(first)])]);
            }
            return None;
        }
        let name = self.name()?;
        if self.eat('}') {
            return Some(self.variable(&name, None));
        }
        if self.eat(':') {
            let inner = self.any(true);
            return self.eat('}').then(|| self.variable(&name, Some(inner)));
        }
        if self.peek() == Some('/') {
            // A regex transform: skipped, the variable's value is used as it is.
            let mut depth = 1;
            while let Some(c) = self.peek() {
                self.i += 1;
                match c {
                    '\\' => self.i += 1,
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(self.variable(&name, None));
                        }
                    }
                    _ => {}
                }
            }
        }
        None
    }

    /// `a,b|}` after `${1|`: the first choice.
    fn choices(&mut self) -> Option<String> {
        let mut all = vec![String::new()];
        loop {
            let c = self.peek()?;
            self.i += 1;
            match c {
                '\\' => {
                    let n = self.peek()?;
                    if matches!(n, '$' | '}' | '\\' | ',' | '|') {
                        self.i += 1;
                        all.last_mut()?.push(n);
                    } else {
                        all.last_mut()?.push('\\');
                    }
                }
                ',' => all.push(String::new()),
                '|' => return self.eat('}').then(|| all.swap_remove(0)),
                c => all.last_mut()?.push(c),
            }
        }
    }

    fn variable(&self, name: &str, default: Option<Vec<Node>>) -> Vec<Node> {
        match (self.var)(name) {
            Some(value) => vec![Node::Text(value)],
            None => default.unwrap_or_default(),
        }
    }
}

/// Expands a snippet body. `var` gives a variable's value; an unknown one without a default
/// is empty.
pub fn parse(body: &str, var: &dyn Fn(&str) -> Option<String>) -> Expansion {
    let mut p = Parser { chars: body.chars().collect(), i: 0, var };
    let mut nodes = p.any(false);
    // An unmatched `}` at the top level is text.
    while p.i < p.chars.len() {
        p.i += 1;
        nodes.push(Node::Text("}".into()));
        nodes.extend(p.any(false));
    }
    let mut defaults = HashMap::new();
    collect_defaults(&nodes, &mut defaults);
    let mut out = Expansion::default();
    let mut len = 0;
    render(&nodes, &defaults, &mut out, &mut len, true);
    out
}

fn collect_defaults(nodes: &[Node], into: &mut HashMap<u32, Vec<Node>>) {
    for node in nodes {
        if let Node::Stop(n, inner) = node {
            if !inner.is_empty() {
                into.entry(*n).or_insert_with(|| inner.clone());
            }
            collect_defaults(inner, into);
        }
    }
}

fn render(nodes: &[Node], defaults: &HashMap<u32, Vec<Node>>, out: &mut Expansion, len: &mut usize, record: bool) {
    for node in nodes {
        match node {
            Node::Text(t) => {
                out.text.push_str(t);
                *len += t.chars().count();
            }
            Node::Stop(n, inner) => {
                let start = *len;
                if inner.is_empty() {
                    // A mirror shows the placeholder's default, as plain text.
                    if let Some(d) = defaults.get(n) {
                        render(d, defaults, out, len, false);
                    }
                } else {
                    render(inner, defaults, out, len, record);
                }
                if record {
                    out.stops.push((*n, start, *len));
                }
            }
        }
    }
    if record {
        out.stops.sort_by_key(|&(_, s, e)| (s, e));
    }
}

/// Indents every line after the first like the line the snippet goes in, and turns tabs
/// into the file's indent unit.
pub fn reindent(exp: &mut Expansion, indent: &str, unit: &str) {
    if !exp.text.contains(['\n', '\t']) {
        return;
    }
    let mut text = String::new();
    let mut map = Vec::with_capacity(exp.text.len() + 1);
    let mut len = 0;
    for c in exp.text.chars() {
        map.push(len);
        let piece = match c {
            '\n' => format!("\n{indent}"),
            '\t' => unit.to_string(),
            c => c.to_string(),
        };
        len += piece.chars().count();
        text.push_str(&piece);
    }
    map.push(len);
    exp.text = text;
    for stop in exp.stops.iter_mut() {
        stop.1 = map[stop.1];
        stop.2 = map[stop.2];
    }
}

// ---- the session ---------------------------------------------------------------------------

/// The tabstops of an inserted snippet, moved by every edit until it ends.
#[derive(Debug)]
pub struct Session {
    /// Ranges of each tabstop in the order Tab visits them; the last is `$0` (or the end).
    stops: Vec<Vec<(usize, usize)>>,
    current: usize,
    /// The whole snippet: the cursor leaving it ends the session.
    whole: (usize, usize),
    /// The text's length after the last edit seen, to notice edits made around the editor.
    len: usize,
}

impl Session {
    /// A session for `exp` inserted at `at`, in a text now `text_len` long. None when there is
    /// nothing to Tab to (no tabstop but the final one).
    pub fn new(exp: &Expansion, at: usize, text_len: usize) -> Option<Session> {
        let end = at + exp.text.chars().count();
        let mut numbers: Vec<u32> = exp.stops.iter().map(|s| s.0).filter(|n| *n != 0).collect();
        numbers.sort();
        numbers.dedup();
        if numbers.is_empty() {
            return None;
        }
        let ranges = |n: u32| exp.stops.iter().filter(|s| s.0 == n).map(|s| (at + s.1, at + s.2)).collect::<Vec<_>>();
        let mut stops: Vec<Vec<(usize, usize)>> = numbers.into_iter().map(ranges).collect();
        let last = ranges(0);
        stops.push(if last.is_empty() { vec![(end, end)] } else { last });
        Some(Session { stops, current: 0, whole: (at, end), len: text_len })
    }

    /// The current tabstop's ranges, the first one first.
    pub fn ranges(&self) -> &[(usize, usize)] {
        &self.stops[self.current]
    }

    /// Whether the current tabstop is the last one, after which the session is over.
    pub fn at_last(&self) -> bool {
        self.current + 1 == self.stops.len()
    }

    /// Moves to the next (or previous) tabstop. Returns false when there is none.
    pub fn step(&mut self, forward: bool) -> bool {
        if forward && !self.at_last() {
            self.current += 1;
            true
        } else if !forward && self.current > 0 {
            self.current -= 1;
            true
        } else {
            false
        }
    }

    /// Whether the session still matches the text: its length and the cursor inside.
    pub fn holds(&self, text_len: usize, cursors: &[usize]) -> bool {
        self.len == text_len && cursors.iter().all(|c| *c >= self.whole.0 && *c <= self.whole.1)
    }

    /// The text from `start` to `end` was replaced by `inserted` chars.
    pub fn edited(&mut self, start: usize, end: usize, inserted: usize) {
        let added = inserted as isize - (end - start) as isize;
        self.len = (self.len as isize + added).max(0) as usize;
        let contains = |r: (usize, usize)| r.0 <= start && end <= r.1;
        let active: Vec<(usize, usize)> = self.stops[self.current].iter().copied().filter(|r| contains(*r)).collect();
        let current = self.current;
        for (i, stop) in self.stops.iter_mut().enumerate() {
            for r in stop.iter_mut() {
                // A range grows with text typed in it. At a boundary it shares with the
                // tabstop being edited, text typed there belongs to that one, not this.
                let grows = contains(*r)
                    && (i == current
                        || active.is_empty()
                        || (r.0 < start && end < r.1)
                        || active.iter().any(|a| r.0 <= a.0 && a.1 <= r.1));
                *r = map_range(*r, start, end, inserted, grows);
            }
        }
        self.whole = map_range(self.whole, start, end, inserted, contains(self.whole));
    }
}

/// Where a range goes after `start..end` is replaced by `inserted` chars. `grows`: text put
/// in at either end of the range joins it, otherwise it stays outside.
fn map_range(r: (usize, usize), start: usize, end: usize, inserted: usize, grows: bool) -> (usize, usize) {
    let map = |p: usize, stick_left: bool| {
        if p < start || (p == start && (end > start || stick_left)) {
            p
        } else if p >= end {
            p + inserted - (end - start)
        } else {
            start
        }
    };
    let s = map(r.0, grows);
    let e = map(r.1, !grows).max(s);
    (s, e)
}

// ---- in the editor -------------------------------------------------------------------------

/// Puts the cursor (and the other cursors, for mirrors) on the session's current tabstop,
/// with its text selected so typing replaces it.
fn select_stop(e: &mut Editor) {
    let Some(session) = e.snippet.as_ref() else { return };
    let ranges = session.ranges().to_vec();
    let last = session.at_last();
    let Some(&(s, end)) = ranges.first() else { return };
    e.single_cursor();
    e.anchor = (s != end).then_some(s);
    e.set_cursor(end);
    for &(s, end) in &ranges[1..] {
        e.extra.push(Cursor::at(end, (s != end).then_some(s)));
    }
    if last {
        e.snippet = None;
    }
}

impl App {
    /// Inserts nothing itself: starts a session for `exp`, already inserted at `at`, and
    /// selects its first tabstop. Without tabstops the cursor goes to `$0` or the end.
    pub fn start_snippet(&mut self, exp: &Expansion, at: usize) {
        let vim_normal = self.vim.as_ref().is_some_and(|v| v.mode == crate::vim::Mode::Normal);
        let Some(e) = self.editor() else { return };
        match Session::new(exp, at, e.len()) {
            Some(session) => {
                e.snippet = Some(session);
                select_stop(e);
            }
            None => {
                e.snippet = None;
                let end = exp.stops.iter().find(|s| s.0 == 0).map_or(exp.text.chars().count(), |s| s.2);
                e.anchor = None;
                e.set_cursor(at + end);
                return;
            }
        }
        // Typing goes into the placeholder, so vim is in Insert mode.
        if vim_normal {
            if let Some(e) = self.editor() {
                e.begin_group();
            }
            if let Some(v) = self.vim.as_mut() {
                v.mode = crate::vim::Mode::Insert;
            }
        }
    }

    /// Tab and Shift-Tab move between tabstops while a snippet is active; Esc ends it (and
    /// still does its usual job). Returns whether the key was used.
    pub fn snippet_key(&mut self, chord: Chord) -> bool {
        if self.focus != Focus::Editor || self.palette.is_some() {
            return false;
        }
        let Some(e) = self.editor() else { return false };
        let Some(session) = e.snippet.as_mut() else { return false };
        match (chord.mods, chord.key) {
            (0, KeyCode::Tab) | (SHIFT, KeyCode::Tab) => {
                if session.step(chord.mods == 0) {
                    select_stop(e);
                    self.follow_cursor = true;
                }
                true
            }
            (_, KeyCode::Esc) => {
                e.snippet = None;
                false
            }
            _ => false,
        }
    }

    /// After every event: ends the snippet when the cursor left it or the text changed
    /// without the session seeing it.
    pub fn snippet_check(&mut self) {
        let Some(e) = self.editor() else { return };
        let Some(session) = e.snippet.as_ref() else { return };
        let mut cursors = vec![e.cursor];
        cursors.extend(e.extra.iter().map(|c| c.cursor));
        if !session.holds(e.len(), &cursors) {
            e.snippet = None;
        }
    }
}

/// The value of a snippet variable for a file, where CodeOS knows it.
pub fn variable(e: &Editor, name: &str) -> Option<String> {
    let path = e.file.path.as_deref();
    let line = e.line_of(e.cursor);
    Some(match name {
        "TM_FILENAME" => path?.file_name()?.to_string_lossy().into_owned(),
        "TM_FILENAME_BASE" => path?.file_stem()?.to_string_lossy().into_owned(),
        "TM_DIRECTORY" => path?.parent()?.to_string_lossy().into_owned(),
        "TM_FILEPATH" => path?.to_string_lossy().into_owned(),
        "TM_LINE_INDEX" => line.to_string(),
        "TM_LINE_NUMBER" => (line + 1).to_string(),
        "TM_CURRENT_LINE" => e.line_text(line).trim_end_matches(['\n', '\r']).to_string(),
        "TM_SELECTED_TEXT" => e.selected_text().unwrap_or_default(),
        _ => return None,
    })
}

// ---- user snippets -------------------------------------------------------------------------

/// The user's snippets for a language from `<config>/snippets/<language>.toml`, as completion
/// items:
///
/// ```toml
/// [function]
/// prefix = "fn"
/// body = "fn ${1:name}(${2}) {\n\t$0\n}"
/// ```
pub fn user_items(config_dir: &Path, language: &str) -> Vec<Value> {
    let path = config_dir.join("snippets").join(format!("{language}.toml"));
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    items_from_toml(&text)
}

fn items_from_toml(text: &str) -> Vec<Value> {
    let Ok(table) = text.parse::<toml::Table>() else { return Vec::new() };
    table
        .iter()
        .filter_map(|(name, v)| {
            let prefix = v.get("prefix")?.as_str()?;
            let body = v.get("body")?.as_str()?;
            Some(json!({
                "label": prefix,
                "filterText": prefix,
                "kind": 15,
                "detail": name,
                "insertText": body,
                "insertTextFormat": 2,
                "sortText": format!("~{prefix}"),
            }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(body: &str) -> Expansion {
        parse(body, &|_| None)
    }

    #[test]
    fn tabstops_and_placeholders() {
        let e = plain("foo(${1:x}, ${2:y})$0");
        assert_eq!(e.text, "foo(x, y)");
        assert_eq!(e.stops, vec![(1, 4, 5), (2, 7, 8), (0, 9, 9)]);
        let e = plain("vec![$1]");
        assert_eq!(e.text, "vec![]");
        assert_eq!(e.stops, vec![(1, 5, 5)]);
        assert_eq!(plain("${3}").stops, vec![(3, 0, 0)]);
    }

    #[test]
    fn choices_take_the_first() {
        let e = plain("let ${1|mut ,const ,|}x");
        assert_eq!(e.text, "let mut x");
        assert_eq!(e.stops, vec![(1, 4, 8)]);
        assert_eq!(plain("${1|a\\,b,c|}").text, "a,b");
    }

    #[test]
    fn nested_placeholders() {
        let e = plain("${1:foo(${2:bar})}");
        assert_eq!(e.text, "foo(bar)");
        assert_eq!(e.stops, vec![(1, 0, 8), (2, 4, 7)]);
    }

    #[test]
    fn escapes_and_stray_dollars() {
        assert_eq!(plain("a\\$b").text, "a$b");
        assert_eq!(plain("\\}\\\\").text, "}\\");
        assert_eq!(plain("a\\nb").text, "a\\nb");
        assert_eq!(plain("$ ${ $}").text, "$ ${ $}");
        assert_eq!(plain("${1:a\\}b}").text, "a}b");
        assert_eq!(plain("x}").text, "x}");
        assert_eq!(plain("${1:open").text, "${1:open");
    }

    #[test]
    fn mirrors_show_the_default() {
        let e = plain("${1:name} = $1;");
        assert_eq!(e.text, "name = name;");
        assert_eq!(e.stops, vec![(1, 0, 4), (1, 7, 11)]);
        // The default may come after the mirror.
        assert_eq!(plain("$1 ${1:x}").text, "x x");
    }

    #[test]
    fn variables() {
        let var = |n: &str| (n == "TM_FILENAME").then(|| "a.rs".to_string());
        assert_eq!(parse("// $TM_FILENAME", &var).text, "// a.rs");
        assert_eq!(parse("${TM_FILENAME}!", &var).text, "a.rs!");
        assert_eq!(parse("$UNKNOWN|", &var).text, "|");
        let e = parse("${UNKNOWN:${1:dflt}}", &var);
        assert_eq!(e.text, "dflt");
        assert_eq!(e.stops, vec![(1, 0, 4)]);
        assert_eq!(parse("${TM_FILENAME/(.*)/${1:/upcase}/}", &var).text, "a.rs");
    }

    #[test]
    fn reindent_follows_the_line() {
        let mut e = plain("fn ${1:f}() {\n\t$0\n}");
        reindent(&mut e, "    ", "    ");
        assert_eq!(e.text, "fn f() {\n        \n    }");
        assert_eq!(e.stops, vec![(1, 3, 4), (0, 17, 17)]);
    }

    #[test]
    fn session_order_and_final_stop() {
        let e = plain("f(${2:b}, ${1:a})");
        let mut s = Session::new(&e, 10, 100).unwrap();
        assert_eq!(s.ranges(), &[(15, 16)]);
        assert!(s.step(true));
        assert_eq!(s.ranges(), &[(12, 13)]);
        assert!(s.step(true));
        // No $0: the end.
        assert_eq!(s.ranges(), &[(17, 17)]);
        assert!(s.at_last());
        assert!(!s.step(true));
        assert!(s.step(false));
        assert!(Session::new(&plain("x$0"), 0, 2).is_none());
    }

    #[test]
    fn tabstops_follow_edits() {
        let e = plain("foo(${1:x}, ${2:y})$0");
        let mut s = Session::new(&e, 0, 9).unwrap();
        // Typing over x: deleted, then "abc" typed at its place.
        s.edited(4, 5, 0);
        s.edited(4, 4, 3);
        assert_eq!(s.ranges(), &[(4, 7)]);
        s.step(true);
        assert_eq!(s.ranges(), &[(9, 10)]);
        s.step(true);
        assert_eq!(s.ranges(), &[(11, 11)]);
        // An edit before the snippet moves everything.
        s.edited(0, 0, 2);
        assert_eq!(s.ranges(), &[(13, 13)]);
        assert!(s.holds(13, &[13]));
        assert!(!s.holds(13, &[14]));
        assert!(!s.holds(12, &[13]));
    }

    #[test]
    fn adjacent_tabstops_keep_their_text() {
        let e = plain("${1:a}${2:b}$0");
        let mut s = Session::new(&e, 0, 2).unwrap();
        // Typing at the end of $1 grows $1, not $2.
        s.edited(1, 1, 1);
        assert_eq!(s.ranges(), &[(0, 2)]);
        s.step(true);
        assert_eq!(s.ranges(), &[(2, 3)]);
        // Typing at the start of $2 grows $2; $1 stays.
        s.edited(2, 2, 1);
        assert_eq!(s.ranges(), &[(2, 4)]);
        s.step(false);
        assert_eq!(s.ranges(), &[(0, 2)]);
        // Empty tabstops: $1 then $0 at the same spot.
        let mut s = Session::new(&plain("($1)$0"), 0, 2).unwrap();
        s.edited(1, 1, 2);
        assert_eq!(s.ranges(), &[(1, 3)]);
        s.step(true);
        assert_eq!(s.ranges(), &[(4, 4)]);
    }

    #[test]
    fn nested_tabstops_grow_together() {
        let e = plain("${1:foo(${2:bar})}");
        let mut s = Session::new(&e, 0, 8).unwrap();
        s.step(true);
        // Replace bar with q.
        s.edited(4, 7, 1);
        assert_eq!(s.ranges(), &[(4, 5)]);
        s.step(false);
        assert_eq!(s.ranges(), &[(0, 6)]);
    }

    #[test]
    fn mirrors_follow_their_own_edits() {
        let e = plain("${1:n} = $1");
        let mut s = Session::new(&e, 0, 5).unwrap();
        // One cursor per mirror, the later one first: each replaces its n with "ab".
        s.edited(4, 5, 2);
        s.edited(0, 1, 2);
        assert_eq!(s.ranges(), &[(0, 2), (5, 7)]);
    }

    #[test]
    fn user_snippets_from_toml() {
        let items = items_from_toml("[function]\nprefix = \"fn\"\nbody = \"fn ${1:name}() {}\"\n[broken]\nprefix = 1\n");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["label"], "fn");
        assert_eq!(items[0]["insertTextFormat"], 2);
        assert!(items_from_toml("not toml [").is_empty());
    }

    // ---- with the editor ----

    use crate::config::Config;
    use crate::icons::Icons;
    use crate::keymap::Keymap;
    use ratatui::crossterm::event::{Event, KeyEvent, KeyEventKind, KeyModifiers};

    fn app(text: &str, cursor: usize, vim: bool) -> App {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("codeos-snippet-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        // Plain text, so no language server starts.
        let path = dir.join("a.txt");
        std::fs::write(&path, text).unwrap();
        let config = Config { icons: Icons::None, vim, lsp: Default::default(), problems: Vec::new(), format_on_save: false, theme: "dark".into(), wrap: false, inlay_hints: true, transparent: false, relative_numbers: false, inline_diagnostics: true, highlight_references: true, semantic_highlighting: true, sticky_scroll: true, test_lens: true, spell: crate::spell::Scope::Markdown, persistent_undo: true, quality: Default::default(), markdown_viewer: Vec::new() };
        let mut app = App::new(dir, Some(path), Keymap::defaults(), Vec::new(), config);
        app.clipboard = crate::clipboard::Clipboard::memory();
        app.editor().unwrap().set_cursor(cursor);
        app
    }

    fn key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
        app.handle(Event::Key(KeyEvent::new_with_kind(code, mods, KeyEventKind::Press)));
    }

    fn typed(app: &mut App, s: &str) {
        for c in s.chars() {
            key(app, KeyCode::Char(c), KeyModifiers::NONE);
        }
    }

    fn text(app: &App) -> String {
        app.current().unwrap().file.text.to_string()
    }

    /// Accepts a snippet completion item for the word before the cursor.
    fn complete(app: &mut App, start: usize, body: &str) {
        let e = app.current().unwrap();
        let word = e.file.text.slice(start..e.cursor).to_string();
        let item = json!({ "label": "x", "filterText": word, "insertText": body, "insertTextFormat": 2 });
        app.on_completion(&json!([item]), false, start);
        assert!(app.completion.is_some());
        key(app, KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.completion.is_none());
    }

    #[test]
    fn accepting_a_snippet_selects_its_first_placeholder() {
        let mut a = app("let v = fo\n", 10, false);
        complete(&mut a, 8, "foo(${1:x}, ${2:y})$0");
        assert_eq!(text(&a), "let v = foo(x, y)\n");
        assert_eq!(a.current().unwrap().selection(), Some((12, 13)));
        typed(&mut a, "ab");
        key(&mut a, KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(a.current().unwrap().selection(), Some((16, 17)));
        typed(&mut a, "c");
        // Back to the first, which kept what was typed.
        key(&mut a, KeyCode::BackTab, KeyModifiers::SHIFT);
        assert_eq!(a.current().unwrap().selection(), Some((12, 14)));
        key(&mut a, KeyCode::Tab, KeyModifiers::NONE);
        key(&mut a, KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(text(&a), "let v = foo(ab, c)\n");
        assert_eq!(a.current().unwrap().cursor, 18);
        assert!(a.current().unwrap().snippet.is_none());
        // Tab is Tab again.
        key(&mut a, KeyCode::Tab, KeyModifiers::NONE);
        assert!(text(&a).starts_with("let v = foo(ab, c) "));
    }

    #[test]
    fn mirrors_are_edited_together() {
        let mut a = app("\n", 0, false);
        a.editor().unwrap().insert_at(0, "x");
        complete(&mut a, 0, "${1:n} = $1 + $2");
        assert_eq!(text(&a), "n = n + \n");
        typed(&mut a, "ab");
        assert_eq!(text(&a), "ab = ab + \n");
        key(&mut a, KeyCode::Tab, KeyModifiers::NONE);
        typed(&mut a, "1");
        assert_eq!(text(&a), "ab = ab + 1\n");
    }

    #[test]
    fn moving_out_or_esc_ends_the_snippet() {
        let mut a = app("\n", 0, false);
        a.editor().unwrap().insert_at(0, "f");
        complete(&mut a, 0, "f(${1:a}, ${2:b})");
        key(&mut a, KeyCode::Esc, KeyModifiers::NONE);
        assert!(a.current().unwrap().snippet.is_none());

        let mut a = app("\n", 0, false);
        a.editor().unwrap().insert_at(0, "f");
        complete(&mut a, 0, "f(${1:a}, ${2:b})");
        key(&mut a, KeyCode::Down, KeyModifiers::NONE);
        assert!(a.current().unwrap().snippet.is_none());
    }

    #[test]
    fn vim_types_over_the_placeholder_in_insert_mode() {
        let mut a = app("\n", 0, true);
        typed(&mut a, "i");
        typed(&mut a, "f");
        complete(&mut a, 0, "f(${1:a}, ${2:b})$0;");
        assert_eq!(a.vim.as_ref().unwrap().mode, crate::vim::Mode::Insert);
        typed(&mut a, "x");
        key(&mut a, KeyCode::Tab, KeyModifiers::NONE);
        typed(&mut a, "y");
        key(&mut a, KeyCode::Tab, KeyModifiers::NONE);
        typed(&mut a, "z");
        assert_eq!(text(&a), "f(x, y)z;\n");
        key(&mut a, KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(a.vim.as_ref().unwrap().mode, crate::vim::Mode::Normal);
    }

    #[test]
    fn multi_line_snippets_take_the_line_indent() {
        let mut a = app("    \n", 4, false);
        a.editor().unwrap().insert_at(4, "f");
        complete(&mut a, 4, "fn ${1:name}() {\n\t$0\n}");
        assert_eq!(text(&a), "    fn name() {\n        \n    }\n");
        key(&mut a, KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(a.current().unwrap().cursor, 24);
    }
}
