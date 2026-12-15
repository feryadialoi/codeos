//! `codeos context <file>:<line>:<column> [--budget N] [--json]`: everything an agent needs
//! about a symbol before changing it, in one call instead of def, hover, refs and calls.
//! Sections, in priority order:
//!
//! 1. Symbol: name, kind, where it is defined.
//! 2. Signature and docs: the language server's hover.
//! 3. Source: the whole definition (the enclosing documentSymbol range), with line numbers.
//! 4. Types: the type of the symbol (typeDefinition), each with its declaration line.
//! 5. Callers: incoming calls, one level, with the calling line.
//! 6. Tests: the tests that reference or call it, with the command that runs each.
//!
//! The answer is fitted to a token budget (chars / 4): sections are filled in the order above
//! and the first one that does not fit is cut (source keeps its head, lists keep their first
//! items), and the end of the answer lists what was cut so the agent can ask for it.

use ropey::Rope;
use serde_json::{Value, json};

use crate::cli::{Sessions, char_at, full_path, parse_target};
use crate::impact::{self, TestHit};
use crate::lsp::{self, Pending};
use crate::query::{Output, Texts};

/// Tokens the answer may take when `--budget` is not given.
pub const DEFAULT_BUDGET: usize = 4000;

/// What the budget charges for a section heading.
const HEADING: usize = 16;

#[derive(Debug, PartialEq, Clone)]
pub struct Symbol {
    pub name: String,
    pub kind: String,
    pub path: String,
    pub line: usize,
}

/// The definition's text: `lines` are the ones shown, from the 1-based line `start`; `total`
/// is how many the definition has.
#[derive(Debug, PartialEq, Clone)]
pub struct Source {
    pub path: String,
    pub start: usize,
    pub lines: Vec<String>,
    pub total: usize,
}

#[derive(Debug, PartialEq, Clone)]
pub struct TypeRef {
    pub path: String,
    pub line: usize,
    pub header: String,
}

#[derive(Debug, PartialEq, Clone)]
pub struct Caller {
    pub name: String,
    pub path: String,
    pub line: usize,
    /// How many calls the function makes.
    pub calls: usize,
    /// The text of the first calling line.
    pub text: String,
}

#[derive(Debug, PartialEq, Clone)]
pub struct Context {
    pub symbol: Symbol,
    pub docs: String,
    pub source: Option<Source>,
    pub types: Vec<TypeRef>,
    pub callers: Vec<Caller>,
    pub tests: Vec<TestHit>,
}

/// What the budget cut: `omitted` lines or items of `section`.
#[derive(Debug, PartialEq, Clone)]
pub struct Cut {
    pub section: &'static str,
    pub omitted: usize,
    /// For source, where the cut lines are: `path:first-last`.
    pub at: Option<String>,
}

// ---- lines as printed ------------------------------------------------------------------

fn symbol_line(s: &Symbol) -> String {
    format!("{}  {}  {}:{}", s.name, s.kind, s.path, s.line)
}

fn type_line(t: &TypeRef) -> String {
    format!("{}:{}  {}", t.path, t.line, t.header)
}

fn caller_line(c: &Caller) -> String {
    let more = if c.calls > 1 { format!("  ({} calls)", c.calls) } else { String::new() };
    format!("{}:{}  {}  {}{}", c.path, c.line, c.name, c.text, more)
}

fn test_line(t: &TestHit) -> String {
    format!("{}:{}  {}  {}", t.path, t.line, t.name, t.command)
}

fn source_line(number: usize, width: usize, text: &str) -> String {
    format!("{number:>width$}  {text}")
}

/// Digits of the last line number of a source, so its numbers line up.
fn width_of(s: &Source) -> usize {
    (s.start + s.total.saturating_sub(1)).to_string().len()
}

/// Chars a printed line costs: its text, the indent and the newline.
fn cost(len: usize) -> usize {
    len + 3
}

/// How many of the leading `costs` (chars each) fit in `room` chars.
fn fits(costs: &[usize], room: usize) -> usize {
    let mut used = 0;
    costs
        .iter()
        .take_while(|c| {
            used += cost(**c);
            used <= room
        })
        .count()
}

// ---- the budget ------------------------------------------------------------------------

/// `full` trimmed to `budget` tokens (chars / 4), and what was cut.
pub fn fit(full: Context, budget: usize) -> (Context, Vec<Cut>) {
    let mut room = (budget * 4).saturating_sub(HEADING + cost(symbol_line(&full.symbol).len()));
    let mut cuts = Vec::new();
    let mut out = full.clone();

    // Docs: the head lines that fit; a cut inside a code fence is closed.
    let lines: Vec<&str> = full.docs.lines().collect();
    if !lines.is_empty() {
        let n = if room > HEADING { fits(&lines.iter().map(|l| l.len()).collect::<Vec<_>>(), room - HEADING) } else { 0 };
        if n > 0 {
            room -= HEADING + lines[..n].iter().map(|l| cost(l.len())).sum::<usize>();
        }
        out.docs = lines[..n].join("\n");
        if n < lines.len() {
            if n > 0 && lines[..n].iter().filter(|l| l.trim_start().starts_with("```")).count() % 2 == 1 {
                out.docs.push_str("\n```");
            }
            cuts.push(Cut { section: "docs", omitted: lines.len() - n, at: None });
        }
    }

    if let Some(s) = &full.source {
        let width = width_of(s);
        let costs: Vec<usize> = s.lines.iter().enumerate().map(|(i, l)| source_line(s.start + i, width, l).len()).collect();
        let n = if room > HEADING { fits(&costs, room - HEADING) } else { 0 };
        if n > 0 {
            room -= HEADING + costs[..n].iter().map(|c| cost(*c)).sum::<usize>();
        }
        if n < s.lines.len() {
            cuts.push(Cut { section: "source", omitted: s.lines.len() - n, at: Some(format!("{}:{}-{}", s.path, s.start + n, s.start + s.lines.len() - 1)) });
        }
        out.source = (n > 0).then(|| Source { lines: s.lines[..n].to_vec(), ..s.clone() });
    }

    let mut take = |section: &'static str, costs: Vec<usize>| -> usize {
        if costs.is_empty() {
            return 0;
        }
        let n = if room > HEADING { fits(&costs, room - HEADING) } else { 0 };
        if n > 0 {
            room -= HEADING + costs[..n].iter().map(|c| cost(*c)).sum::<usize>();
        }
        if n < costs.len() {
            cuts.push(Cut { section, omitted: costs.len() - n, at: None });
        }
        n
    };
    let n = take("types", full.types.iter().map(|t| type_line(t).len()).collect());
    out.types.truncate(n);
    let n = take("callers", full.callers.iter().map(|c| caller_line(c).len()).collect());
    out.callers.truncate(n);
    let n = take("tests", full.tests.iter().map(|t| test_line(t).len()).collect());
    out.tests.truncate(n);
    (out, cuts)
}

// ---- output ----------------------------------------------------------------------------

/// `body` indented; when empty, `(none)`, or `(cut)` when the budget cut `section`.
fn indent(body: &str, section: &str, cuts: &[Cut]) -> String {
    if body.is_empty() {
        let label = if cuts.iter().any(|c| c.section == section) { "cut" } else { "none" };
        format!("  ({label})\n")
    } else {
        body.lines().map(|l| format!("  {l}\n")).collect()
    }
}

fn lines_of<T>(items: &[T], line: impl Fn(&T) -> String) -> String {
    items.iter().map(|i| format!("{}\n", line(i))).collect()
}

/// The sections as text under headings, then what was cut.
pub fn text(c: &Context, cuts: &[Cut]) -> String {
    let mut out = String::from("Symbol\n");
    out.push_str(&indent(&symbol_line(&c.symbol), "symbol", cuts));
    out.push_str("\nSignature and docs\n");
    out.push_str(&indent(&c.docs, "docs", cuts));
    out.push_str("\nSource\n");
    let body = match &c.source {
        Some(s) => {
            let width = width_of(s);
            s.lines.iter().enumerate().map(|(i, l)| format!("{}\n", source_line(s.start + i, width, l))).collect()
        }
        None => String::new(),
    };
    out.push_str(&indent(&body, "source", cuts));
    out.push_str("\nTypes\n");
    out.push_str(&indent(&lines_of(&c.types, type_line), "types", cuts));
    out.push_str("\nCallers\n");
    out.push_str(&indent(&lines_of(&c.callers, caller_line), "callers", cuts));
    out.push_str("\nTests\n");
    out.push_str(&indent(&lines_of(&c.tests, test_line), "tests", cuts));
    if !cuts.is_empty() {
        out.push_str("\nCut to fit the budget (ask for these, or raise --budget)\n");
        for cut in cuts {
            out.push_str(&match (cut.section, &cut.at) {
                ("source", Some(at)) => format!("  source: {} more lines, {at}\n", cut.omitted),
                ("docs", _) => format!("  docs: {} more lines\n", cut.omitted),
                (section, _) => format!("  {section}: and {} more\n", cut.omitted),
            });
        }
    }
    out
}

/// The sections as one JSON object: {budget, tokens, symbol, docs, source, types, callers, tests, cut}.
pub fn to_json(c: &Context, cuts: &[Cut], budget: usize) -> Value {
    let source = c.source.as_ref().map(|s| {
        json!({ "path": s.path, "start_line": s.start, "total_lines": s.total, "shown_lines": s.lines.len(), "text": s.lines.join("\n") })
    });
    json!({
        "budget": budget,
        "tokens": text(c, &[]).chars().count() / 4,
        "symbol": { "name": c.symbol.name, "kind": c.symbol.kind, "path": c.symbol.path, "line": c.symbol.line },
        "docs": c.docs,
        "source": source,
        "types": c.types.iter().map(|t| json!({ "path": t.path, "line": t.line, "header": t.header })).collect::<Vec<_>>(),
        "callers": c.callers.iter().map(|k| json!({ "name": k.name, "path": k.path, "line": k.line, "calls": k.calls, "text": k.text })).collect::<Vec<_>>(),
        "tests": c.tests.iter().map(|t| json!({ "path": t.path, "line": t.line, "name": t.name, "command": t.command })).collect::<Vec<_>>(),
        "cut": cuts.iter().map(|k| json!({ "section": k.section, "omitted": k.omitted, "at": k.at })).collect::<Vec<_>>(),
    })
}

// ---- from the language server -----------------------------------------------------------

fn pos_of(p: &Value) -> (u64, u64) {
    (p["line"].as_u64().unwrap_or(0), p["character"].as_u64().unwrap_or(0))
}

pub fn enclosing(symbols: &Value, line: u64, character: u64) -> Option<(String, Value, usize, usize)> {
    enclosing_in(symbols, line, character).map(|(n, k, f, l, _)| (n, k, f, l))
}

/// `enclosing`, and the kind number of the symbol that holds the one found (None for a
/// top-level symbol and in flat SymbolInformation lists).
pub fn enclosing_in(symbols: &Value, line: u64, character: u64) -> Option<(String, Value, usize, usize, Option<Value>)> {
    let at = (line, character);
    let holds = |r: &Value| pos_of(&r["start"]) <= at && at <= pos_of(&r["end"]);
    let mut found: Option<(String, Value, usize, usize, u64, Option<Value>)> = None;
    let mut stack: Vec<(&Value, Option<&Value>)> = symbols.as_array().into_iter().flatten().map(|s| (s, None)).collect();
    while let Some((s, parent)) = stack.pop() {
        let (range, named) = if s["location"].is_object() {
            (&s["location"]["range"], &s["location"]["range"])
        } else {
            (&s["range"], if s["selectionRange"].is_object() { &s["selectionRange"] } else { &s["range"] })
        };
        if holds(named) && holds(range) {
            let (first, last) = (range["start"]["line"].as_u64().unwrap_or(0), range["end"]["line"].as_u64().unwrap_or(0));
            let last = if range["end"]["character"].as_u64() == Some(0) && last > first { last - 1 } else { last };
            let size = last - first;
            if found.as_ref().is_none_or(|f| size < f.4) {
                found = Some((s["name"].as_str().unwrap_or("").to_string(), s["kind"].clone(), first as usize, last as usize, size, parent.map(|p| p["kind"].clone())));
            }
        }
        stack.extend(s["children"].as_array().into_iter().flatten().map(|c| (c, Some(s))));
    }
    found.map(|(n, k, f, l, _, p)| (n, k, f, l, p))
}

/// The identifier around char column `col` (0-based) of `line`.
fn word_at(line: &str, col: usize) -> String {
    let chars: Vec<char> = line.chars().collect();
    let is_word = |c: &char| c.is_alphanumeric() || *c == '_';
    let col = col.min(chars.len());
    let start = chars[..col].iter().rposition(|c| !is_word(c)).map_or(0, |i| i + 1);
    let end = chars[col..].iter().position(|c| !is_word(c)).map_or(chars.len(), |i| col + i);
    chars[start..end.max(start)].iter().collect()
}

fn line_of(rope: &Rope, line0: usize) -> String {
    if line0 < rope.len_lines() { rope.line(line0).to_string().trim_end_matches(['\n', '\r']).to_string() } else { String::new() }
}

/// `codeos context`: the sections for the symbol at `target`, fitted to `budget` tokens.
pub fn query(sessions: &mut Sessions, target: &str, budget: usize) -> Result<Output, String> {
    let (file, line, col) = parse_target(target)?;
    let path = full_path(&file)?;
    let session = sessions.for_path(&path)?;
    let doc = session.doc(&path)?;
    let pos = char_at(&doc, line, col)?;
    let uri = lsp::path_to_uri(&path);
    let at = |utf8: bool| json!({ "textDocument": { "uri": uri }, "position": lsp::to_position(&doc, pos, utf8) });

    let found = session.ask("textDocument/definition", at, || Pending::Definition)?;
    let (def_path, def_at) = lsp::locations(&found).into_iter().next().ok_or("no definition at that position")?;
    let mut texts = Texts::new(session);
    let def_place = texts.place(session, &def_path, &def_at);

    let docs = session.ask("textDocument/hover", at, || Pending::Hover).map(|h| lsp::hover_text(&h)).unwrap_or_default();

    // The definition's body: the documentSymbol whose name is at the definition.
    let def_doc = session.doc(&def_path).ok();
    let outline = if def_doc.is_some() {
        let def_uri = lsp::path_to_uri(&def_path);
        session.ask("textDocument/documentSymbol", |_| json!({ "textDocument": { "uri": def_uri } }), || Pending::References).unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let (line0, char0) = pos_of(&def_at);
    let (name, kind, source) = match (enclosing(&outline, line0, char0), &def_doc) {
        (Some((name, kind, first, last)), Some(rope)) => {
            let lines: Vec<String> = (first..=last).map(|l| line_of(rope, l)).collect();
            (name, crate::query::kind_name(&kind).to_string(), Some(Source { path: def_place.path.clone(), start: first + 1, total: lines.len(), lines }))
        }
        (None, Some(rope)) => {
            let text = line_of(rope, def_place.line - 1);
            let name = word_at(&text, char0 as usize);
            (name, "symbol".to_string(), Some(Source { path: def_place.path.clone(), start: def_place.line, total: 1, lines: vec![text] }))
        }
        _ => (word_at(&def_place.text, 0), "symbol".to_string(), None),
    };
    let symbol = Symbol { name, kind, path: def_place.path.clone(), line: def_place.line };

    // Types: where the symbol's type is declared, with that line.
    let found = session.ask("textDocument/typeDefinition", at, || Pending::Definition).unwrap_or(Value::Null);
    let mut types: Vec<TypeRef> = Vec::new();
    for (p, start) in lsp::locations(&found) {
        let place = texts.place(session, &p, &start);
        let t = TypeRef { path: place.path, line: place.line, header: place.text };
        if !(t.path == symbol.path && t.line == symbol.line) && !types.contains(&t) {
            types.push(t);
        }
    }

    // Callers one level up, and the tests among them and the references.
    let rows = crate::calls::tree(session, &path, &doc, pos, false, 1).unwrap_or_default();
    let places = impact::references(session, &path, &doc, pos).unwrap_or_default();
    let tests = impact::tests_reaching(session, &places, &rows);
    let root = session.root.clone();
    let open = session.texts();
    let callers: Vec<Caller> = rows
        .iter()
        .filter(|r| r.depth > 0)
        .map(|r| {
            let file = root.join(&r.path);
            let text = match open.get(&file) {
                Some(t) => line_of(t, r.line - 1),
                None => std::fs::read_to_string(&file).ok().and_then(|t| t.lines().nth(r.line - 1).map(str::to_string)).unwrap_or_default(),
            };
            Caller { name: r.name.clone(), path: r.path.clone(), line: r.line, calls: r.sites.len(), text: text.trim().to_string() }
        })
        .collect();

    let (shown, cuts) = fit(Context { symbol, docs, source, types, callers, tests }, budget);
    let mut json = to_json(&shown, &cuts, budget);
    json["server"] = json!(session.program);
    Ok(Output { text: text(&shown, &cuts), json })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(source_lines: usize, callers: usize) -> Context {
        Context {
            symbol: Symbol { name: "parse".into(), kind: "function".into(), path: "src/csv.rs".into(), line: 10 },
            docs: "```rust\nfn parse(text: &str) -> Table\n```\n\nParses CSV.".into(),
            source: Some(Source { path: "src/csv.rs".into(), start: 10, lines: (0..source_lines).map(|i| format!("    line {i};")).collect(), total: source_lines }),
            types: vec![TypeRef { path: "src/csv.rs".into(), line: 3, header: "pub struct Table {".into() }],
            callers: (0..callers).map(|i| Caller { name: format!("caller{i}"), path: "src/ui.rs".into(), line: 20 + i, calls: 1, text: "let t = parse(x);".into() }).collect(),
            tests: vec![TestHit { path: "src/csv.rs".into(), line: 90, name: "parses".into(), command: "cargo test 'parses'".into() }],
        }
    }

    #[test]
    fn everything_fits_a_big_budget() {
        let (shown, cuts) = fit(context(5, 3), 4000);
        assert!(cuts.is_empty());
        assert_eq!(shown, context(5, 3));
    }

    #[test]
    fn source_keeps_its_head_and_lists_are_cut_when_the_budget_is_small() {
        let (shown, cuts) = fit(context(200, 10), 150);
        let source = shown.source.unwrap();
        assert!(!source.lines.is_empty() && source.lines.len() < 200);
        assert_eq!(source.lines[0], "    line 0;");
        assert_eq!(source.total, 200);
        let cut = cuts.iter().find(|c| c.section == "source").unwrap();
        assert_eq!(cut.omitted, 200 - source.lines.len());
        assert_eq!(cut.at, Some(format!("src/csv.rs:{}-209", 10 + source.lines.len())));
        // Nothing is left for the lists after the source.
        assert!(shown.callers.is_empty());
        let callers = cuts.iter().find(|c| c.section == "callers").unwrap();
        assert_eq!(callers.omitted, 10);
    }

    #[test]
    fn a_list_keeps_its_first_items() {
        // Room for the head of the answer and about three callers.
        let full = context(1, 10);
        let used = text(&Context { callers: vec![], tests: vec![], ..full.clone() }, &[]).len() / 4;
        let (shown, cuts) = fit(full, used + 40);
        assert!(!shown.callers.is_empty() && shown.callers.len() < 10);
        assert_eq!(shown.callers[0].name, "caller0");
        let cut = cuts.iter().find(|c| c.section == "callers").unwrap();
        assert_eq!(cut.omitted, 10 - shown.callers.len());
    }

    #[test]
    fn docs_cut_inside_a_fence_close_it() {
        let mut c = context(0, 0);
        c.source = None;
        c.docs = "```rust\nfn a()\nfn b()\nfn c()\n```".into();
        let room = (HEADING + cost(symbol_line(&c.symbol).len()) + HEADING + cost(7) + cost(7)) / 4 + 1;
        let (shown, cuts) = fit(c, room);
        assert!(shown.docs.ends_with("\n```"), "{:?}", shown.docs);
        assert_eq!(cuts[0].section, "docs");
    }

    #[test]
    fn text_has_the_sections_and_the_cut_list() {
        let (shown, cuts) = fit(context(200, 2), 150);
        let out = text(&shown, &cuts);
        for heading in ["Symbol\n", "\nSignature and docs\n", "\nSource\n", "\nTypes\n", "\nCallers\n", "\nTests\n", "\nCut to fit the budget"] {
            assert!(out.contains(heading), "{heading:?} in {out}");
        }
        assert!(out.contains("  parse  function  src/csv.rs:10\n"));
        assert!(out.contains("  10      line 0;\n") || out.contains("  10      line 0;"), "{out}");
        assert!(out.contains("source: ") && out.contains(" more lines, src/csv.rs:"));
    }

    #[test]
    fn empty_sections_say_none() {
        let mut c = context(0, 0);
        c.source = None;
        c.types.clear();
        c.tests.clear();
        let out = text(&c, &[]);
        assert!(out.contains("\nSource\n  (none)\n"));
        assert!(out.contains("\nCallers\n  (none)\n"));
        assert!(!out.contains("Cut to fit"));
    }

    #[test]
    fn json_has_one_object_with_each_section() {
        let (shown, cuts) = fit(context(200, 2), 150);
        let v = to_json(&shown, &cuts, 150);
        assert_eq!(v["budget"], 150);
        assert_eq!(v["symbol"]["name"], "parse");
        assert_eq!(v["source"]["total_lines"], 200);
        assert!(v["source"]["shown_lines"].as_u64().unwrap() < 200);
        assert!(v["types"].is_array() && v["callers"].is_array() && v["tests"].is_array());
        assert_eq!(v["cut"][0]["section"], "source");
        assert!(v["cut"][0]["at"].as_str().unwrap().starts_with("src/csv.rs:"));
    }

    #[test]
    fn the_deepest_symbol_named_at_a_position_is_found() {
        let at = |l: u64, c: u64| json!({ "line": l, "character": c });
        let symbols = json!([{
            "name": "Table", "kind": 23, "range": { "start": at(0, 0), "end": at(9, 1) }, "selectionRange": { "start": at(0, 11), "end": at(0, 16) },
            "children": [{ "name": "parse", "kind": 6, "range": { "start": at(2, 4), "end": at(5, 5) }, "selectionRange": { "start": at(2, 11), "end": at(2, 16) } }]
        }]);
        let (name, kind, first, last) = enclosing(&symbols, 2, 11).unwrap();
        assert_eq!((name.as_str(), kind, first, last), ("parse", json!(6), 2, 5));
        assert_eq!(enclosing(&symbols, 0, 12).unwrap().0, "Table");
        assert!(enclosing(&symbols, 7, 0).is_none());
        // A range ending at column 0 does not take that line.
        let flat = json!([{ "name": "f", "kind": 12, "location": { "uri": "file:///a", "range": { "start": at(1, 0), "end": at(4, 0) } } }]);
        assert_eq!(enclosing(&flat, 1, 3).map(|s| (s.2, s.3)), Some((1, 3)));
    }

    #[test]
    fn word_at_finds_the_identifier() {
        assert_eq!(word_at("pub fn parse(x: u8)", 8), "parse");
        assert_eq!(word_at("pub fn parse(x: u8)", 7), "parse");
        assert_eq!(word_at("", 0), "");
    }
}
