//! Completion: the language server's suggestions in a list under the cursor while typing.

use ratatui::crossterm::event::KeyCode;
use serde_json::{Value, json};

use crate::app::App;
use crate::keymap::{CTRL, Chord};
use crate::lsp::{self, Pending};

pub struct Completion {
    /// Where the word being completed starts.
    pub start: usize,
    pub items: Vec<Value>,
    /// Indexes into `items` that match what is typed, best first.
    pub shown: Vec<usize>,
    pub selected: usize,
    pub utf8: bool,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Completion {
    /// Filters by the typed prefix, keeping the server's order (sortText) among equals.
    pub fn filter(&mut self, prefix: &str) {
        let mut scored: Vec<(i32, String, usize)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                let text = item["filterText"].as_str().or_else(|| item["label"].as_str()).unwrap_or("");
                let (score, _) = crate::palette::fuzzy(prefix, text)?;
                let sort = item["sortText"].as_str().unwrap_or(text).to_string();
                Some((score, sort, i))
            })
            .collect();
        if prefix.is_empty() {
            scored.sort_by(|a, b| a.1.cmp(&b.1));
        } else {
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        }
        self.shown = scored.into_iter().map(|(_, _, i)| i).collect();
        self.selected = 0;
    }

    pub fn label(item: &Value) -> String {
        item["label"].as_str().unwrap_or("").trim().to_string()
    }

    /// A short word for the item's kind, as LSP numbers them.
    pub fn kind(item: &Value) -> &'static str {
        match item["kind"].as_u64().unwrap_or(0) {
            2 => "method",
            3 => "function",
            4 => "constructor",
            5 => "field",
            6 => "variable",
            7 => "class",
            8 => "interface",
            9 => "module",
            10 => "property",
            13 => "enum",
            14 => "keyword",
            15 => "snippet",
            20 => "member",
            21 => "constant",
            22 => "struct",
            25 => "type",
            _ => "",
        }
    }
}

impl App {
    /// The start of the word before the cursor, and the text typed in it.
    fn word_before_cursor(&self) -> Option<(usize, String)> {
        let e = self.current()?;
        let mut start = e.cursor;
        while start > 0 && is_word(e.file.text.char(start - 1)) {
            start -= 1;
        }
        Some((start, e.file.text.slice(start..e.cursor).to_string()))
    }

    /// After a typed character: asks for completions on a trigger character or the first
    /// letter of a word, and filters an open list by the rest.
    pub fn after_typed(&mut self, c: char) {
        let Some((start, prefix)) = self.word_before_cursor() else { return };
        if let Some(list) = self.completion.as_mut() {
            if is_word(c) && start == list.start {
                list.filter(&prefix);
                if list.shown.is_empty() {
                    self.completion = None;
                }
                return;
            }
            self.completion = None;
        }
        let triggers = self.trigger_characters();
        let trigger = triggers.contains(&c.to_string());
        if trigger || (is_word(c) && prefix.chars().count() == 1) {
            self.request_completion(start);
        }
    }

    /// After Backspace: filters again, or closes when the word is gone.
    pub fn after_deleted(&mut self) {
        let Some(list) = self.completion.as_ref() else { return };
        let list_start = list.start;
        match self.word_before_cursor() {
            Some((start, prefix)) if start == list_start && self.current().is_some_and(|e| e.cursor > start) => {
                if let Some(list) = self.completion.as_mut() {
                    list.filter(&prefix);
                }
            }
            _ => self.completion = None,
        }
    }

    fn trigger_characters(&self) -> Vec<String> {
        let Some(spec) = self.current().and_then(|e| e.file.language).and_then(lsp::spec_for) else { return Vec::new() };
        let Some(server) = self.lsp.servers.get(spec.name) else { return Vec::new() };
        server.capabilities["completionProvider"]["triggerCharacters"]
            .as_array()
            .map(|a| a.iter().filter_map(|c| c.as_str().map(String::from)).collect())
            .unwrap_or_default()
    }

    /// Asks for completions at the cursor (also ⌃Space).
    pub fn request_completion(&mut self, start: usize) {
        let has_provider = self
            .current()
            .and_then(|e| e.file.language)
            .and_then(lsp::spec_for)
            .and_then(|spec| self.lsp.servers.get(spec.name))
            .is_some_and(|s| s.ready && !s.capabilities["completionProvider"].is_null());
        if !has_provider {
            return;
        }
        if let Some((server, params)) = self.lsp_here() {
            server.request("textDocument/completion", params, Pending::Completion { start });
        }
    }

    pub fn trigger_completion(&mut self) {
        if let Some((start, _)) = self.word_before_cursor() {
            self.request_completion(start);
        }
    }

    pub fn on_completion(&mut self, result: &Value, utf8: bool, start: usize) {
        let items = match result {
            Value::Array(a) => a.clone(),
            other => other["items"].as_array().cloned().unwrap_or_default(),
        };
        // Only if the cursor is still in the word it was asked for.
        let Some((now_start, prefix)) = self.word_before_cursor() else { return };
        if items.is_empty() || now_start != start {
            return;
        }
        let mut list = Completion { start, items, shown: Vec::new(), selected: 0, utf8 };
        list.filter(&prefix);
        // Nothing to offer once the word is already exactly the only suggestion.
        let only_itself = list.shown.len() == 1 && Completion::label(&list.items[list.shown[0]]) == prefix;
        if !list.shown.is_empty() && !only_itself {
            self.completion = Some(list);
        }
    }

    /// Keys while the list is open. Returns whether the key was used.
    pub fn completion_key(&mut self, chord: Chord) -> bool {
        let Some(list) = self.completion.as_mut() else { return false };
        let n = list.shown.len().max(1);
        match (chord.mods, chord.key) {
            (0, KeyCode::Down) | (CTRL, KeyCode::Char('n')) => list.selected = (list.selected + 1) % n,
            (0, KeyCode::Up) | (CTRL, KeyCode::Char('p')) => list.selected = (list.selected + n - 1) % n,
            (0, KeyCode::Enter) | (0, KeyCode::Tab) => self.accept_completion(),
            (0, KeyCode::Esc) => self.completion = None,
            _ => return false,
        }
        true
    }

    fn accept_completion(&mut self) {
        let Some(list) = self.completion.take() else { return };
        let Some(&i) = list.shown.get(list.selected) else { return };
        let item = &list.items[i];
        let Some(e) = self.editor() else { return };
        let cursor = e.cursor;
        let end = lsp::to_position(&e.file.text, cursor, list.utf8);
        // The server's edit, stretched to the cursor (more may have been typed since it
        // answered), or the word replaced by the item's text.
        let (start, text) = match &item["textEdit"] {
            Value::Object(edit) => {
                let range = edit.get("range").or_else(|| edit.get("insert")).cloned().unwrap_or(Value::Null);
                (range["start"].clone(), edit.get("newText").and_then(|t| t.as_str()).unwrap_or("").to_string())
            }
            _ => {
                let text = item["insertText"].as_str().or_else(|| item["label"].as_str()).unwrap_or("");
                (lsp::to_position(&e.file.text, list.start, list.utf8), text.to_string())
            }
        };
        let text = if item["insertTextFormat"].as_u64() == Some(2) { strip_snippet(&text) } else { text };
        let mut edits = vec![lsp::TextEdit { start, end, text }];
        // Imports and the like that come with the item.
        for extra in item["additionalTextEdits"].as_array().into_iter().flatten() {
            edits.push(lsp::TextEdit {
                start: extra["range"]["start"].clone(),
                end: extra["range"]["end"].clone(),
                text: extra["newText"].as_str().unwrap_or("").to_string(),
            });
        }
        e.apply_lsp_edits(&edits, list.utf8);
        self.follow_cursor = true;
    }
}

/// Snippet text without its placeholders: `foo(${1:x})$0` becomes `foo(x)`.
pub fn strip_snippet(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            }
            '$' if chars.peek() == Some(&'{') => {
                chars.next();
                // Skip the tab stop number and the colon, keep the default text.
                while chars.peek().is_some_and(|c| c.is_ascii_digit()) {
                    chars.next();
                }
                if chars.peek() == Some(&':') {
                    chars.next();
                }
                let mut depth = 1;
                for c in chars.by_ref() {
                    match c {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    out.push(c);
                }
            }
            '$' if chars.peek().is_some_and(|c| c.is_ascii_digit()) => {
                while chars.peek().is_some_and(|c| c.is_ascii_digit()) {
                    chars.next();
                }
            }
            _ => out.push(c),
        }
    }
    out
}

pub fn completion_capability() -> Value {
    json!({ "completionItem": { "snippetSupport": false, "insertReplaceSupport": true }, "contextSupport": false })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippets_lose_placeholders() {
        assert_eq!(strip_snippet("foo(${1:x}, ${2:y})$0"), "foo(x, y)");
        assert_eq!(strip_snippet("vec![$1]"), "vec![]");
        assert_eq!(strip_snippet("a\\$b"), "a$b");
    }

    #[test]
    fn filter_ranks_by_match_then_sort_text() {
        let mut c = Completion {
            start: 0,
            items: vec![
                json!({"label": "push_str", "sortText": "2"}),
                json!({"label": "push", "sortText": "1"}),
                json!({"label": "pop", "sortText": "0"}),
            ],
            shown: Vec::new(),
            selected: 0,
            utf8: false,
        };
        c.filter("pu");
        let labels: Vec<String> = c.shown.iter().map(|&i| Completion::label(&c.items[i])).collect();
        assert_eq!(labels[0..2], ["push", "push_str"]);
        assert!(!labels.contains(&"pop".to_string()));
    }
}
