//! Semantic highlighting: the language server's own classification of names
//! (textDocument/semanticTokens/full), layered over the tree-sitter colors. Only the kinds
//! that tell more than the grammar does are used: parameters, properties, constants,
//! type parameters, namespaces, macros, and a `mutable` modifier drawn underlined.

use std::path::Path;
use std::time::{Duration, Instant};

use ropey::Rope;
use serde_json::{Value, json};

use crate::app::App;
use crate::lsp::{self, Pending};
use crate::syntax;

/// How long a file rests before the tokens are asked for.
const REST: Duration = Duration::from_millis(400);

/// The token types and modifiers the server named in its capabilities, in index order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Legend {
    pub types: Vec<String>,
    pub modifiers: Vec<String>,
}

/// The legend of a server's capabilities, when it answers semanticTokens/full.
pub fn legend(capabilities: &Value) -> Option<Legend> {
    let provider = &capabilities["semanticTokensProvider"];
    if provider.is_null() || provider["full"].is_null() || provider["full"] == json!(false) {
        return None;
    }
    let names = |v: &Value| v.as_array().into_iter().flatten().filter_map(|s| s.as_str().map(String::from)).collect();
    Some(Legend { types: names(&provider["legend"]["tokenTypes"]), modifiers: names(&provider["legend"]["tokenModifiers"]) })
}

/// What the client advertises in initialize.
pub fn capability() -> Value {
    json!({
        "requests": { "full": true, "range": false },
        "tokenTypes": [
            "namespace", "type", "class", "enum", "interface", "struct", "typeParameter", "parameter",
            "variable", "property", "enumMember", "event", "function", "method", "macro", "keyword",
            "modifier", "comment", "string", "number", "regexp", "operator", "decorator"
        ],
        "tokenModifiers": [
            "declaration", "definition", "readonly", "static", "deprecated", "abstract", "async",
            "modification", "documentation", "defaultLibrary"
        ],
        "formats": ["relative"],
        "overlappingTokenSupport": false,
        "multilineTokenSupport": false
    })
}

/// A decoded token: a char range of the text, with its type and modifier bits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Token {
    pub start: usize,
    pub end: usize,
    pub kind: usize,
    pub modifiers: u32,
}

/// Decodes the relative `data` array (deltaLine, deltaStart, length, type, modifiers per token)
/// into char ranges. Positions count UTF-8 bytes or UTF-16 units as the server agreed.
pub fn decode(data: &[u64], text: &Rope, utf8: bool) -> Vec<Token> {
    let mut out = Vec::new();
    let (mut line, mut character) = (0u64, 0u64);
    for t in data.as_chunks::<5>().0 {
        if t[0] > 0 {
            line += t[0];
            character = t[1];
        } else {
            character += t[1];
        }
        let a = lsp::from_position(text, &json!({ "line": line, "character": character }), utf8);
        let b = lsp::from_position(text, &json!({ "line": line, "character": character + t[2] }), utf8);
        if b > a {
            out.push(Token { start: a, end: b, kind: t[3] as usize, modifiers: t[4] as u32 });
        }
    }
    out
}

/// What a token adds to the tree-sitter color, as a byte range: a highlight to color it
/// with, and whether it is drawn underlined (a mutable binding).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sem {
    pub start: usize,
    pub end: usize,
    pub highlight: Option<u16>,
    pub underline: bool,
}

/// The highlight name for a token type and its modifier names, None when the grammar's
/// color already says as much.
pub fn name_for(kind: &str, modifiers: &[&str]) -> Option<&'static str> {
    let has = |m: &str| modifiers.contains(&m);
    match kind {
        "parameter" => Some("variable.parameter"),
        "variable" if has("readonly") || has("constant") => Some("constant"),
        "property" => Some("property"),
        "enumMember" => Some("constant"),
        "typeParameter" => Some("type"),
        "namespace" => Some("module"),
        "macro" => Some("function.macro"),
        _ => None,
    }
}

/// Whether the modifiers say the binding is mutable (rust-analyzer's `mutable`).
pub fn is_mutable(modifiers: &[&str]) -> bool {
    modifiers.contains(&"mutable")
}

/// Turns tokens into byte-ranged overlays, dropping the ones that add nothing.
pub fn overlay(tokens: &[Token], legend: &Legend, text: &Rope) -> Vec<Sem> {
    let mut out: Vec<Sem> = tokens
        .iter()
        .filter_map(|t| {
            let kind = legend.types.get(t.kind)?;
            let mods: Vec<&str> = legend.modifiers.iter().enumerate().filter(|(i, _)| t.modifiers & (1 << i) != 0).map(|(_, m)| m.as_str()).collect();
            let highlight = name_for(kind, &mods).and_then(syntax::highlight_id);
            let underline = is_mutable(&mods) && matches!(kind.as_str(), "variable" | "parameter");
            (highlight.is_some() || underline).then(|| Sem {
                start: text.char_to_byte(t.start),
                end: text.char_to_byte(t.end),
                highlight,
                underline,
            })
        })
        .collect();
    out.sort_by_key(|s| s.start);
    out
}

impl App {
    /// Asks for the semantic tokens of the files on screen when they changed, at most every
    /// 400 ms per file.
    pub fn semantic_sync(&mut self) {
        if !self.lsp.enabled || !self.lsp.semantic_on {
            return;
        }
        let shown: Vec<usize> = if self.panes.is_empty() { vec![self.active] } else { self.panes.clone() };
        for i in shown {
            let Some(e) = self.tabs.get(i) else { continue };
            let (Some(path), Some(language)) = (e.file.path.clone(), e.file.language) else { continue };
            let revision = e.file.revision();
            if let Some((r, at)) = self.lsp.semantic_asked.get(&path) {
                // Asked for this text already, or too soon.
                if *r == revision || at.elapsed() < REST {
                    continue;
                }
            }
            let Some(spec) = lsp::spec_for(language) else { continue };
            let Some(server) = self.lsp.servers.get_mut(spec.name) else { continue };
            if !server.ready || server.legend.is_none() || server.versions.get(&path).map(|v| v.1) != Some(revision) {
                continue;
            }
            let params = json!({ "textDocument": { "uri": lsp::path_to_uri(&path) } });
            server.request("textDocument/semanticTokens/full", params, Pending::Semantic { path: path.clone(), revision });
            self.lsp.semantic_asked.insert(path, (revision, Instant::now()));
        }
    }

    /// The answer to semanticTokens/full: dropped when the text changed since the request.
    pub fn on_semantic(&mut self, result: &Value, utf8: bool, legend: &Legend, path: &Path, revision: u64) {
        let Some(e) = self.tabs.iter_mut().find(|e| e.file.path.as_deref() == Some(path)) else { return };
        if e.file.revision() != revision {
            return;
        }
        let data: Vec<u64> = result["data"].as_array().into_iter().flatten().filter_map(|n| n.as_u64()).collect();
        let tokens = decode(&data, &e.file.text, utf8);
        let sems = overlay(&tokens, legend, &e.file.text);
        e.file.set_semantic(revision, sems);
    }

    /// Turns semantic highlighting on or off; off removes what is drawn.
    pub fn set_semantic(&mut self, on: bool) {
        self.lsp.semantic_on = on;
        self.lsp.semantic_asked.clear();
        if !on {
            for e in self.tabs.iter_mut() {
                e.file.clear_semantic();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn legend() -> Legend {
        Legend {
            types: ["namespace", "parameter", "variable", "property", "function", "macro", "enumMember", "typeParameter"].map(String::from).to_vec(),
            modifiers: ["declaration", "readonly", "mutable"].map(String::from).to_vec(),
        }
    }

    #[test]
    fn decodes_relative_tokens_in_utf16() {
        // line 0: "let é = f(x);"  line 1: "  y"
        let text = Rope::from_str("let \u{e9} = f(x);\n  y\n");
        // é at 4 (len 1), f at +4 (len 1), x at +2 (len 1); next line: y at 2.
        let data = [0, 4, 1, 2, 0, 0, 4, 1, 4, 0, 0, 2, 1, 1, 0, 1, 2, 1, 2, 4];
        let t = decode(&data, &text, false);
        assert_eq!(t.len(), 4);
        assert_eq!((t[0].start, t[0].end, t[0].kind), (4, 5, 2));
        assert_eq!((t[1].start, t[1].end), (8, 9));
        assert_eq!((t[2].start, t[2].end, t[2].kind), (10, 11, 1));
        assert_eq!((t[3].start, t[3].end, t[3].modifiers), (16, 17, 4));
    }

    #[test]
    fn decodes_in_utf8_bytes() {
        // In UTF-8 the "é" is 2 units, so f sits at unit 9 and x at unit 11.
        let text = Rope::from_str("let \u{e9} = f(x);\n");
        let data = [0, 4, 2, 2, 0, 0, 5, 1, 4, 0, 0, 2, 1, 1, 0];
        let t = decode(&data, &text, true);
        assert_eq!(t.len(), 3);
        assert_eq!((t[0].start, t[0].end), (4, 5));
        assert_eq!((t[1].start, t[1].end), (8, 9));
        assert_eq!((t[2].start, t[2].end), (10, 11));
        // The same data read as UTF-16 does not land on the same chars.
        let t16 = decode(&data, &text, false);
        assert_eq!((t16[0].start, t16[0].end), (4, 6));
    }

    #[test]
    fn maps_types_and_modifiers_to_names() {
        assert_eq!(name_for("parameter", &[]), Some("variable.parameter"));
        assert_eq!(name_for("variable", &["readonly"]), Some("constant"));
        assert_eq!(name_for("variable", &["mutable"]), None);
        assert_eq!(name_for("property", &[]), Some("property"));
        assert_eq!(name_for("enumMember", &[]), Some("constant"));
        assert_eq!(name_for("typeParameter", &[]), Some("type"));
        assert_eq!(name_for("namespace", &[]), Some("module"));
        assert_eq!(name_for("macro", &[]), Some("function.macro"));
        assert_eq!(name_for("function", &["declaration"]), None);
        assert!(is_mutable(&["declaration", "mutable"]));
        assert!(!is_mutable(&["readonly"]));
    }

    #[test]
    fn overlay_keeps_only_what_adds_information() {
        let text = Rope::from_str("fn f(a: i32) { let mut b = a; }\n");
        let tokens = [
            Token { start: 3, end: 4, kind: 4, modifiers: 1 },       // function declaration: dropped
            Token { start: 5, end: 6, kind: 1, modifiers: 0 },       // parameter
            Token { start: 21, end: 22, kind: 2, modifiers: 0b101 }, // variable, declaration + mutable
            Token { start: 25, end: 26, kind: 2, modifiers: 0 },     // plain variable: dropped
        ];
        let sems = overlay(&tokens, &legend(), &text);
        assert_eq!(sems.len(), 2);
        assert_eq!(sems[0].highlight, syntax::highlight_id("variable.parameter"));
        assert!(!sems[0].underline);
        assert_eq!((sems[1].start, sems[1].end, sems[1].highlight, sems[1].underline), (21, 22, None, true));
    }

    #[test]
    fn legend_needs_full_support() {
        let caps = json!({ "semanticTokensProvider": { "legend": { "tokenTypes": ["a"], "tokenModifiers": ["m"] }, "full": true } });
        assert_eq!(super::legend(&caps), Some(Legend { types: vec!["a".into()], modifiers: vec!["m".into()] }));
        assert_eq!(super::legend(&json!({ "semanticTokensProvider": { "legend": {}, "range": true } })), None);
        assert_eq!(super::legend(&json!({})), None);
    }
}
