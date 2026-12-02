//! Document highlight: the other uses of the symbol under the cursor, drawn with a subtle
//! background. The cursor rests for a moment, then textDocument/documentHighlight is asked;
//! an answer for a cursor or text that has since changed is dropped.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ropey::Rope;
use serde_json::{Value, json};

use crate::app::App;
use crate::lsp::{self, Pending};

/// How long the cursor rests before the server is asked.
const REST: Duration = Duration::from_millis(200);

/// One range to draw: char start, char end, and whether it is a write (kind 3).
pub type Range = (usize, usize, bool);

/// Where the cursor was, when the answer is asked for and checked.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    pub path: PathBuf,
    pub revision: u64,
    pub cursor: usize,
}

pub struct State {
    /// `highlight_references`: draw the other uses.
    pub on: bool,
    key: Option<Key>,
    since: Instant,
    asked: bool,
}

impl State {
    pub fn new() -> State {
        State { on: true, key: None, since: Instant::now(), asked: false }
    }
}

/// Whether an answer asked for at `asked` still fits the editor's `now`.
pub fn is_fresh(asked: &Key, now: &Key) -> bool {
    asked == now
}

/// The ranges of a documentHighlight result: the server's list of
/// `{ range, kind? }`, kind 3 being a write. Empty ranges are dropped.
pub fn parse(result: &Value, text: &Rope, utf8: bool) -> Vec<Range> {
    let mut out: Vec<Range> = result
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| {
            let a = lsp::from_position(text, &h["range"]["start"], utf8);
            let b = lsp::from_position(text, &h["range"]["end"], utf8);
            (b > a).then(|| (a, b, h["kind"].as_u64() == Some(3)))
        })
        .collect();
    out.sort();
    out
}

impl App {
    /// Called every turn of the main loop: clears what no longer fits the cursor, and asks
    /// once the cursor has rested on a word.
    pub fn highlight_sync(&mut self) {
        let active = self.active;
        // Other tabs draw none; their cursor is not the one resting.
        for (i, e) in self.tabs.iter_mut().enumerate() {
            if i != active && !e.refs.is_empty() {
                e.refs.clear();
            }
        }
        let Some(e) = self.tabs.get_mut(active) else { return };
        let key = match (&e.file.path, self.lsp.enabled && self.lsp.refs.on) {
            (Some(path), true) => Key { path: path.clone(), revision: e.file.revision(), cursor: e.cursor },
            _ => {
                e.refs.clear();
                self.lsp.refs.key = None;
                return;
            }
        };
        if self.lsp.refs.key.as_ref() != Some(&key) {
            let same_text = self.lsp.refs.key.as_ref().is_some_and(|k| k.path == key.path && k.revision == key.revision);
            // Moving inside a highlighted use keeps the highlights; anywhere else clears them.
            if !same_text || !e.refs.iter().any(|r| key.cursor >= r.0 && key.cursor < r.1) {
                e.refs.clear();
            }
            self.lsp.refs.key = Some(key);
            self.lsp.refs.since = Instant::now();
            self.lsp.refs.asked = false;
            return;
        }
        if self.lsp.refs.asked || self.lsp.refs.since.elapsed() < REST || !e.refs.is_empty() {
            return;
        }
        let Some(language) = e.file.language else { return };
        let (a, b) = e.word_at(e.cursor);
        if a == b {
            return;
        }
        let Some(spec) = lsp::spec_for(language) else { return };
        let Some(server) = self.lsp.servers.get_mut(spec.name) else { return };
        if !server.ready || server.capabilities["documentHighlightProvider"].is_null() || server.versions.get(&key.path).map(|v| v.1) != Some(key.revision) {
            return;
        }
        let params = json!({
            "textDocument": { "uri": lsp::path_to_uri(&key.path) },
            "position": lsp::to_position(&e.file.text, key.cursor, server.utf8)
        });
        server.request("textDocument/documentHighlight", params, Pending::DocHighlight { key });
        self.lsp.refs.asked = true;
    }

    /// The answer to documentHighlight: kept only when the cursor and text are unchanged.
    pub fn on_doc_highlight(&mut self, result: &Value, utf8: bool, asked: &Key) {
        let Some(e) = self.tabs.get_mut(self.active) else { return };
        let Some(path) = e.file.path.as_deref() else { return };
        let now = Key { path: path.to_path_buf(), revision: e.file.revision(), cursor: e.cursor };
        if !is_fresh(asked, &now) {
            return;
        }
        e.refs = parse(result, &e.file.text, utf8);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ranges_and_kinds() {
        let text = Rope::from_str("let x = 1;\nx = x + 1;\n");
        let result = json!([
            { "range": { "start": { "line": 1, "character": 4 }, "end": { "line": 1, "character": 5 } } },
            { "range": { "start": { "line": 0, "character": 4 }, "end": { "line": 0, "character": 5 } }, "kind": 1 },
            { "range": { "start": { "line": 1, "character": 0 }, "end": { "line": 1, "character": 1 } }, "kind": 3 },
            { "range": { "start": { "line": 1, "character": 2 }, "end": { "line": 1, "character": 2 } } }
        ]);
        assert_eq!(parse(&result, &text, false), vec![(4, 5, false), (11, 12, true), (15, 16, false)]);
        assert!(parse(&Value::Null, &text, false).is_empty());
    }

    #[test]
    fn stale_answers_are_dropped() {
        let k = |revision, cursor| Key { path: PathBuf::from("a.rs"), revision, cursor };
        assert!(is_fresh(&k(3, 10), &k(3, 10)));
        assert!(!is_fresh(&k(3, 10), &k(3, 11)));
        assert!(!is_fresh(&k(3, 10), &k(4, 10)));
        assert!(!is_fresh(&k(3, 10), &Key { path: PathBuf::from("b.rs"), revision: 3, cursor: 10 }));
    }
}
