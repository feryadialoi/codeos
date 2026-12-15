//! `codeos impact <file>:<line>:<column> [--depth N] [--json]`: before changing a function,
//! see in one call what depends on it. Three answers from the language server:
//!
//! - Callers: the incoming call hierarchy, as a tree like `codeos calls` prints it.
//! - Tests that reach it: every reference or caller (at any depth) that sits inside a test
//!   function, with the exact command that runs that test.
//! - Files that depend on it: the files with references, and how many each has.

use std::collections::HashSet;
use std::path::Path;

use ropey::Rope;
use serde_json::{Value, json};

use crate::calls::{self, Row};
use crate::cli::{Session, Sessions, char_at, full_path, parse_target};
use crate::lsp::{self, Pending};
use crate::query::{Output, Place};
use crate::syntax::Language;
use crate::testrun::{self, Scope};

/// Levels of callers shown when `--depth` is not given.
pub const DEFAULT_DEPTH: usize = 2;

/// A test function that reaches the symbol: where it does, its name, and how to run it.
#[derive(Debug, PartialEq, Clone)]
pub struct TestHit {
    pub path: String,
    pub line: usize,
    pub name: String,
    pub command: String,
}

/// The test function the 1-based `line` of `rel` (a path inside `root`) is in, with the
/// command that runs it; None when the line is not inside a test.
pub fn test_at(root: &Path, rel: &Path, text: &str, line: usize) -> Option<TestHit> {
    let language = Language::detect(&root.join(rel))?;
    if !matches!(language, Language::Rust | Language::Go | Language::Python | Language::JavaScript | Language::TypeScript | Language::Tsx) {
        return None;
    }
    let (command, name) = testrun::command(language, root, rel, text, line.checked_sub(1)?, Scope::Here).ok()?;
    Some(TestHit { path: rel.to_string_lossy().to_string(), line, name, command })
}

/// The tests among `sites` (path inside `root`, 1-based line), one per test function, in
/// path and line order. `read` gives a file's text.
pub fn tests_in(root: &Path, sites: &[(String, usize)], mut read: impl FnMut(&Path) -> Option<String>) -> Vec<TestHit> {
    let mut sorted: Vec<&(String, usize)> = sites.iter().collect();
    sorted.sort();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut loaded: Option<(&str, Option<String>)> = None;
    for (path, line) in sorted {
        if loaded.as_ref().is_none_or(|(p, _)| *p != path.as_str()) {
            loaded = Some((path.as_str(), read(&root.join(path))));
        }
        let Some(text) = loaded.as_ref().and_then(|(_, t)| t.as_deref()) else { continue };
        if let Some(hit) = test_at(root, Path::new(path), text, *line)
            && seen.insert((hit.path.clone(), hit.name.clone()))
        {
            out.push(hit);
        }
    }
    out
}

/// The distinct files among `places` with how many references each has, most first, then by path.
pub fn file_counts(places: &[Place]) -> Vec<(String, usize)> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for p in places {
        match counts.iter_mut().find(|(f, _)| *f == p.path) {
            Some((_, n)) => *n += 1,
            None => counts.push((p.path.clone(), 1)),
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    counts
}

/// Every (path, line) a caller row stands for below the root: where the calls are.
pub fn caller_sites(rows: &[Row]) -> Vec<(String, usize)> {
    rows.iter().filter(|r| r.depth > 0).flat_map(|r| r.sites.iter().map(|(l, _)| (r.path.clone(), *l))).collect()
}

/// The three answers as grep-like text under three headings.
pub fn text(rows: &[Row], tests: &[TestHit], files: &[(String, usize)]) -> String {
    let mut out = String::from("Callers\n");
    out.push_str(&section(&calls::rows_text(rows)));
    out.push_str("\nTests\n");
    let tests: String = tests.iter().map(|t| format!("{}:{}  {}  {}\n", t.path, t.line, t.name, t.command)).collect();
    out.push_str(&section(&tests));
    out.push_str("\nFiles\n");
    let files: String = files.iter().map(|(f, n)| format!("{f}  {n} {}\n", if *n == 1 { "ref" } else { "refs" })).collect();
    out.push_str(&section(&files));
    out
}

fn section(body: &str) -> String {
    if body.is_empty() { "  (none)\n".to_string() } else { body.lines().map(|l| format!("  {l}\n")).collect() }
}

/// The three answers as JSON: {symbol, callers, tests, files}.
pub fn to_json(symbol: &str, rows: &[Row], tests: &[TestHit], files: &[(String, usize)]) -> Value {
    json!({
        "symbol": symbol,
        "callers": calls::rows_json(rows),
        "tests": tests.iter().map(|t| json!({ "path": t.path, "line": t.line, "name": t.name, "command": t.command })).collect::<Vec<_>>(),
        "files": files.iter().map(|(f, n)| json!({ "path": f, "refs": n })).collect::<Vec<_>>(),
    })
}

/// The references to the symbol at char offset `pos` of `path` (declaration not included), sorted.
pub fn references(session: &mut Session, path: &Path, doc: &Rope, pos: usize) -> Result<Vec<Place>, String> {
    let uri = lsp::path_to_uri(path);
    let found = session.ask(
        "textDocument/references",
        |utf8| json!({ "textDocument": { "uri": uri }, "position": lsp::to_position(doc, pos, utf8), "context": { "includeDeclaration": false } }),
        || Pending::References,
    )?;
    let mut places = crate::query::located(session, &found);
    places.sort_by(|a, b| (&a.path, a.line, a.column).cmp(&(&b.path, b.line, b.column)));
    places.dedup();
    Ok(places)
}

/// The tests among the references `places` and the callers in `rows`, with their run commands.
pub fn tests_reaching(session: &Session, places: &[Place], rows: &[Row]) -> Vec<TestHit> {
    let mut sites: Vec<(String, usize)> = places.iter().map(|p| (p.path.clone(), p.line)).collect();
    sites.extend(caller_sites(rows));
    let root = session.root.clone();
    let open = session.texts();
    tests_in(&root, &sites, |p| open.get(p).map(Rope::to_string).or_else(|| std::fs::read_to_string(p).ok()))
}

/// `codeos impact`: callers, tests and dependent files of the symbol at `target`.
pub fn query(sessions: &mut Sessions, target: &str, depth: usize) -> Result<Output, String> {
    let (file, line, col) = parse_target(target)?;
    let path = full_path(&file)?;
    let session = sessions.for_path(&path)?;
    let doc = session.doc(&path)?;
    let pos = char_at(&doc, line, col)?;
    let rows = calls::tree(session, &path, &doc, pos, false, depth)?;
    let places = references(session, &path, &doc, pos)?;
    let symbol = rows.first().map(|r| r.name.clone()).unwrap_or_else(|| target.to_string());
    let tests = tests_reaching(session, &places, &rows);
    let files = file_counts(&places);
    let mut json = to_json(&symbol, &rows, &tests, &files);
    json["server"] = json!(session.program);
    json["depth"] = json!(depth);
    Ok(Output { text: text(&rows, &tests, &files), json })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUST: &str = "fn parse() {}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n\n    #[test]\n    fn parses() {\n        parse();\n    }\n\n    fn helper() {\n        parse();\n    }\n}\n";

    fn place(path: &str, line: usize) -> Place {
        Place { path: path.into(), line, column: 1, text: String::new() }
    }

    #[test]
    fn a_line_in_a_test_function_is_a_test() {
        let root = Path::new("/p");
        let hit = test_at(root, Path::new("src/csv.rs"), RUST, 9).unwrap();
        assert_eq!(hit.name, "parses");
        assert_eq!(hit.path, "src/csv.rs");
        assert_eq!(hit.command, "cargo test 'parses'");
        assert!(test_at(root, Path::new("src/csv.rs"), RUST, 13).is_none());
        assert!(test_at(root, Path::new("src/csv.rs"), RUST, 1).is_none());
        assert!(test_at(root, Path::new("src/csv.rs"), RUST, 0).is_none());
        assert!(test_at(root, Path::new("notes.txt"), RUST, 9).is_none());
    }

    #[test]
    fn go_and_python_tests_are_found() {
        let go = "package a\n\nfunc TestIt(t *testing.T) {\n\tParse()\n}\n";
        let hit = test_at(Path::new("/p"), Path::new("a/a_test.go"), go, 4).unwrap();
        assert_eq!(hit.name, "TestIt");
        assert!(hit.command.starts_with("go test ./a"));
        let py = "def test_it():\n    parse()\n";
        assert_eq!(test_at(Path::new("/p"), Path::new("t.py"), py, 2).unwrap().name, "test_it");
    }

    #[test]
    fn tests_are_deduped_per_function() {
        let sites = vec![("src/csv.rs".to_string(), 9), ("src/csv.rs".to_string(), 9), ("src/csv.rs".to_string(), 13), ("src/gone.rs".to_string(), 3)];
        let mut reads = 0;
        let hits = tests_in(Path::new("/p"), &sites, |p| {
            reads += 1;
            p.ends_with("csv.rs").then(|| RUST.to_string())
        });
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "parses");
        assert_eq!(hits[0].line, 9);
        // One read per file, however many sites it has.
        assert_eq!(reads, 2);
        assert!(tests_in(Path::new("/p"), &sites, |_| None).is_empty());
    }

    #[test]
    fn files_are_counted_most_first() {
        let places = vec![place("b.rs", 1), place("a.rs", 2), place("b.rs", 5), place("c.rs", 1), place("a.rs", 9)];
        assert_eq!(file_counts(&places), vec![("a.rs".to_string(), 2), ("b.rs".to_string(), 2), ("c.rs".to_string(), 1)]);
        assert!(file_counts(&[]).is_empty());
    }

    fn row(name: &str, path: &str, line: usize, depth: usize, sites: Vec<(usize, usize)>) -> Row {
        Row { name: name.into(), path: path.into(), line, column: 1, sites, depth, recursive: false, home: (path.into(), line, 1), kind: "function" }
    }

    #[test]
    fn caller_sites_skip_the_root() {
        let rows = vec![row("parse", "src/csv.rs", 1, 0, vec![(1, 1)]), row("draw", "src/ui.rs", 40, 1, vec![(40, 3), (52, 3)]), row("run", "src/app.rs", 7, 2, vec![(7, 1)])];
        assert_eq!(caller_sites(&rows), vec![("src/ui.rs".to_string(), 40), ("src/ui.rs".to_string(), 52), ("src/app.rs".to_string(), 7)]);
    }

    #[test]
    fn output_has_three_headings_and_json() {
        let rows = vec![row("parse", "src/csv.rs", 1, 0, vec![(1, 1)]), row("draw", "src/ui.rs", 40, 1, vec![(40, 3)])];
        let tests = vec![TestHit { path: "src/csv.rs".into(), line: 9, name: "parses".into(), command: "cargo test 'parses'".into() }];
        let files = vec![("src/ui.rs".to_string(), 1), ("src/csv.rs".to_string(), 2)];
        assert_eq!(
            text(&rows, &tests, &files),
            "Callers\n  src/csv.rs:1:1  parse\n  src/ui.rs:40:1    draw\n\nTests\n  src/csv.rs:9  parses  cargo test 'parses'\n\nFiles\n  src/ui.rs  1 ref\n  src/csv.rs  2 refs\n"
        );
        assert_eq!(text(&[], &[], &[]), "Callers\n  (none)\n\nTests\n  (none)\n\nFiles\n  (none)\n");
        let j = to_json("parse", &rows, &tests, &files);
        assert_eq!(j["symbol"], "parse");
        assert_eq!(j["callers"][0]["calls"][0]["name"], "draw");
        assert_eq!(j["tests"][0], json!({ "path": "src/csv.rs", "line": 9, "name": "parses", "command": "cargo test 'parses'" }));
        assert_eq!(j["files"][1], json!({ "path": "src/csv.rs", "refs": 2 }));
    }
}
