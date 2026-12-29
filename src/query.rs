//! Language server answers on the command line, for AI agents and scripts: references,
//! definitions, hover, symbols and diagnostics, from the same servers the editor uses.
//! An agent gets what the compiler knows instead of what grep finds.
//!
//! Positions count from 1, columns in characters. Text output is one result per line as
//! `path:line:column  ...` (paths relative to the project), so it reads like grep; `--json`
//! prints one JSON object.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ropey::Rope;
use serde_json::{Value, json};

use crate::annotate_diag::{self, Span};
use crate::cli::{Session, Sessions, char_at, full_path, parse_target};
use crate::lsp::{self, Pending};

pub const USAGE: &str = "\
Usage:
  codeos refs <file>:<line>:<column> [--json]      Every reference to the symbol there
  codeos def <file>:<line>:<column> [--json]       Where the symbol there is defined
  codeos typedef <file>:<line>:<column> [--json]   Where the type of the variable, parameter
                                                   or expression there is defined
  codeos impl <file>:<line>:<column> [--json]      On an interface or trait: the types that
                                                   implement it. On a type: the interfaces it
                                                   implements or its impl blocks (per server)
  codeos hover <file>:<line>:<column> [--json]     Its type and docs
  codeos calls <file>:<line>:<column> [--outgoing] [--depth N] [--json]
                                                   Who calls the function there (--outgoing:
                                                   what it calls), N levels deep (1 to 3)
  codeos impact <file>:<line>:<column> [--depth N] [--json]
                                                   Before changing a function: its callers, the
                                                   tests that reach it, the files that use it
  codeos graph <file>:<line>:<column> [--depth N] [--format text|mermaid|json]
                                                   The symbol, its callers and callees (N levels,
                                                   1 to 3) and what implements it or what it
                                                   implements, as a tree, a mermaid flowchart
                                                   or JSON nodes and edges
  codeos context <file>:<line>:<column> [--budget <tokens>] [--json]
                                                   Before editing a symbol: its docs, source,
                                                   types, callers and tests, within a token budget
                                                   (default 4000)
  codeos symbols <file> [--all] [--json]           The file's outline: declarations and the
                                                   members of its types, with their lines
                                                   (--all: every symbol, imports and locals too)
  codeos symbols <file> --query <text> [--json]    Symbols in the whole project
  codeos diagnostics <file>... [--json]            Errors and warnings, each drawn on its
                                                   code, after the server checks
  codeos problems [<dir>] [--severity error|warning] [--json]
                                                   Every error and warning in the project, files
                                                   nobody opened too (first 500)
  codeos imports <file>... [--json]                Remove unused imports and sort the rest (the
                                                   server's Organize Imports), save, list the lines
  codeos edit replace | insert-after | insert-before <file> <symbol> [--text-file F]
  codeos edit rename-param <file> <symbol> <param> <new>
  codeos edit add-param <file> <symbol> <param-text> --at <index> --value <expression>
  codeos edit remove-param <file> <symbol> <param-name>
  codeos edit move-symbol <file> <symbol> <to-file> [--dry-run]
                                                   Edit a symbol by name, then its diagnostics
  codeos format <file>... [--changed] [--base <ref>] [--json]
                                                   Format and save files; with --changed only
                                                   the lines changed against git (HEAD, or the
                                                   merge base with --base), through the
                                                   server's range formatting, never the whole
                                                   file

Lines and columns count from 1. Output is path:line:column per result (like grep), paths
relative to the project; --json prints one object with \"ok\" and the results.

A background daemon per project keeps the servers loaded, so only the first query waits
for one to start; `codeos lsp warm` starts it ahead of time and `codeos lsp stop` ends it.
--no-daemon (or CODEOS_NO_DAEMON=1) answers in this process instead.";

const KINDS: [&str; 26] = [
    "file", "module", "namespace", "package", "class", "method", "property", "field", "constructor", "enum", "interface",
    "function", "variable", "constant", "string", "number", "boolean", "array", "object", "key", "null", "enum member",
    "struct", "event", "operator", "type parameter",
];

pub(crate) fn kind_name(kind: &Value) -> &'static str {
    kind.as_u64().and_then(|k| KINDS.get((k as usize).wrapping_sub(1))).copied().unwrap_or("symbol")
}

fn severity_name(s: u64) -> &'static str {
    match s {
        1 => "error",
        2 => "warning",
        3 => "info",
        _ => "hint",
    }
}

/// A place in a file, 1-based, with its line's text.
#[derive(Debug, PartialEq)]
pub struct Place {
    pub path: String,
    pub line: usize,
    pub column: usize,
    pub text: String,
}

/// Files read for their text, to turn LSP positions into lines, columns and line text.
pub(crate) struct Texts {
    files: HashMap<PathBuf, Option<Rope>>,
    utf8: bool,
}

impl Texts {
    pub(crate) fn new(session: &Session) -> Texts {
        Texts { files: session.texts().into_iter().map(|(p, t)| (p, Some(t))).collect(), utf8: session.utf8() }
    }

    pub(crate) fn place(&mut self, session: &Session, path: &Path, position: &Value) -> Place {
        let text = self.files.entry(path.to_path_buf()).or_insert_with(|| std::fs::read_to_string(path).ok().map(|t| Rope::from_str(&t)));
        let shown = session.shows(path);
        let line0 = position["line"].as_u64().unwrap_or(0) as usize;
        match text {
            Some(t) if line0 < t.len_lines() => {
                let at = lsp::from_position(t, position, self.utf8);
                let line = t.char_to_line(at);
                let column = at - t.line_to_char(line) + 1;
                let text = t.line(line).to_string().trim().to_string();
                Place { path: shown, line: line + 1, column, text }
            }
            _ => Place { path: shown, line: line0 + 1, column: position["character"].as_u64().unwrap_or(0) as usize + 1, text: String::new() },
        }
    }

    /// An LSP range in the text of `path`, when that can be read and has the line.
    fn span(&mut self, session: &Session, path: &Path, range: &Value) -> Option<Span> {
        self.place(session, path, &range["start"]);
        let text = self.files.get(path)?.clone()?;
        if range["start"]["line"].as_u64()? as usize >= text.len_lines() {
            return None;
        }
        let start = lsp::from_position(&text, &range["start"], self.utf8);
        let end = lsp::from_position(&text, &range["end"], self.utf8).max(start);
        Some(Span { text, start, end })
    }
}

pub struct Args {
    pub json: bool,
    /// --no-daemon: answer in this process.
    pub local: bool,
    pub query: Option<String>,
    /// symbols: --all, every symbol the server lists instead of the outline.
    pub all: bool,
    /// calls: --outgoing (what it calls) instead of who calls it.
    pub outgoing: bool,
    /// calls: --depth, levels of calls to follow.
    pub depth: Option<usize>,
    /// context: --budget, tokens the answer may take.
    pub budget: Option<usize>,
    /// graph: --format, how the graph is printed (text, mermaid or json).
    pub format: Option<String>,
    /// verify: --base, the git ref the change is measured from.
    pub base: Option<String>,
    /// verify: --covered, files the tests already ran.
    pub covered: Vec<String>,
    /// edit: --text, the text to write (the command line reads it from a file or stdin).
    pub text: Option<String>,
    /// format: --changed, only the lines changed against git.
    pub changed: bool,
    /// edit add-param: --at, the new parameter's index.
    pub at: Option<usize>,
    /// edit add-param: --value, the argument every call gets.
    pub value: Option<String>,
    /// edit move-symbol: --dry-run, only say what would change.
    pub dry_run: bool,
    /// edit safe-delete: --force, delete although the symbol is used.
    pub force: bool,
    /// problems: --severity, error or warning, to list only those.
    pub severity: Option<String>,
    pub positional: Vec<String>,
}

pub fn args(list: &[String]) -> Result<Args, String> {
    let mut out = Args { json: false, local: false, query: None, all: false, outgoing: false, depth: None, budget: None, format: None, base: None, covered: Vec::new(), text: None, changed: false, at: None, value: None, dry_run: false, force: false, severity: None, positional: Vec::new() };
    let mut it = list.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => out.json = true,
            "--no-daemon" => out.local = true,
            "--query" | "-q" => out.query = Some(it.next().ok_or("--query needs a text")?.clone()),
            "--text" => out.text = Some(it.next().ok_or("--text needs a text")?.clone()),
            "--at" => out.at = Some(it.next().and_then(|n| n.parse().ok()).ok_or("--at needs an index, 0 or more")?),
            "--value" => out.value = Some(it.next().ok_or("--value needs an expression")?.clone()),
            "--dry-run" => out.dry_run = true,
            "--severity" => {
                let s = it.next().filter(|s| matches!(s.as_str(), "error" | "warning"));
                out.severity = Some(s.ok_or("--severity needs error or warning")?.clone());
            }
            "--all" => out.all = true,
            "--changed" => out.changed = true,
            "--force" => out.force = true,
            "--outgoing" => out.outgoing = true,
            "--incoming" => out.outgoing = false,
            "--base" => out.base = Some(it.next().ok_or("--base needs a git ref")?.clone()),
            "--covered" => out.covered.push(it.next().ok_or("--covered needs a file")?.clone()),
            "--depth" => {
                let n = it.next().and_then(|n| n.parse::<usize>().ok()).filter(|n| (1..=crate::calls::MAX_DEPTH).contains(n));
                out.depth = Some(n.ok_or(format!("--depth needs a number from 1 to {}", crate::calls::MAX_DEPTH))?);
            }
            "--format" => {
                let f = it.next().filter(|f| crate::graph::FORMATS.contains(&f.as_str()));
                out.format = Some(f.ok_or(format!("--format needs one of {}", crate::graph::FORMATS.join(", ")))?.clone());
            }
            "--budget" => {
                let n = it.next().and_then(|n| n.parse::<usize>().ok()).filter(|n| *n >= 1);
                out.budget = Some(n.ok_or("--budget needs a number of tokens, 1 or more")?);
            }
            "-h" | "--help" => return Err(String::new()),
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            _ => out.positional.push(a.clone()),
        }
    }
    Ok(out)
}

/// Runs `codeos <command> ...` and prints the result; the exit code. Through the project's
/// background daemon when it can (warm servers answer at once), else in this process.
pub fn run(command: &str, list: &[String]) -> i32 {
    let a = match args(list) {
        Ok(a) => a,
        Err(e) if e.is_empty() => {
            println!("{USAGE}");
            return 0;
        }
        Err(e) => {
            eprintln!("codeos {command}: {e}\n\n{USAGE}");
            return 2;
        }
    };
    let result = match crate::daemon::ask(command, list) {
        Some(answer) => answer,
        None => answer(command, &a, &mut Sessions::default()),
    };
    print(command, a.json, result)
}

/// Prints an answer the way the command line shows it; the exit code.
pub fn print(command: &str, as_json: bool, result: Result<Output, String>) -> i32 {
    match result {
        Ok(out) => {
            // An answer can say it did not fully work (format: a file failed, safe-delete: refused
            // because the symbol is used) with "ok": false. It is printed in full and exits 1.
            let ok = out.json["ok"] != false;
            if as_json {
                let mut v = out.json;
                v["ok"] = json!(ok);
                crate::cliout::write(&format!("{v}\n"));
            } else if out.text.is_empty() {
                eprintln!("codeos {command}: nothing found");
            } else {
                crate::cliout::write(&out.text);
            }
            if ok { 0 } else { 1 }
        }
        Err(e) => {
            if as_json {
                crate::cliout::write(&format!("{}\n", json!({ "ok": false, "error": e })));
            } else {
                eprintln!("codeos {command}: {e}");
            }
            1
        }
    }
}

/// The answer to one command, from `sessions`.
pub fn answer(command: &str, a: &Args, sessions: &mut Sessions) -> Result<Output, String> {
    match command {
        "refs" | "def" | "typedef" | "impl" | "hover" => match a.positional.as_slice() {
            [target] => at_position(sessions, command, target),
            _ => Err(format!("give one <file>:<line>:<column>\n\n{USAGE}")),
        },
        "calls" => match a.positional.as_slice() {
            [target] => crate::calls::query(sessions, target, a.outgoing, a.depth.unwrap_or(1)),
            _ => Err(format!("give one <file>:<line>:<column>\n\n{USAGE}")),
        },
        "impact" => match a.positional.as_slice() {
            [target] => crate::impact::query(sessions, target, a.depth.unwrap_or(crate::impact::DEFAULT_DEPTH)),
            _ => Err(format!("give one <file>:<line>:<column>\n\n{USAGE}")),
        },
        "graph" => match a.positional.as_slice() {
            [target] => crate::graph::query(sessions, target, a.depth.unwrap_or(crate::graph::DEFAULT_DEPTH), a.format.as_deref().unwrap_or("text")),
            _ => Err(format!("give one <file>:<line>:<column>\n\n{USAGE}")),
        },
        "context" => match a.positional.as_slice() {
            [target] => crate::context::query(sessions, target, a.budget.unwrap_or(crate::context::DEFAULT_BUDGET)),
            _ => Err(format!("give one <file>:<line>:<column>\n\n{USAGE}")),
        },
        "verify" => crate::verify::lsp_part(sessions, a),
        "edit" if matches!(a.positional.first().map(String::as_str), Some("add-param" | "remove-param")) => crate::signature::from_args(sessions, a),
        "edit" if a.positional.first().is_some_and(|op| op == "move-symbol") => crate::movesym::query(sessions, &a.positional[1..], a.dry_run),
        "edit" => crate::symedit::query(sessions, &a.positional, a.text.as_deref(), a.force),
        "format" => crate::format_changed::query(sessions, &a.positional, a.changed, a.base.as_deref()),
        "symbols" => match a.positional.as_slice() {
            [file] => symbols(sessions, file, a.query.as_deref(), a.all),
            _ => Err(format!("give one file\n\n{USAGE}")),
        },
        "problems" => match a.positional.as_slice() {
            [] => crate::problems::query(sessions, None, a.severity.as_deref()),
            [dir] => crate::problems::query(sessions, Some(dir), a.severity.as_deref()),
            _ => Err(format!("give at most one folder\n\n{USAGE}")),
        },
        "diagnostics" if !a.positional.is_empty() => diagnostics(sessions, &a.positional),
        "imports" if !a.positional.is_empty() => crate::imports::query(sessions, &a.positional),
        _ => Err(format!("give at least one file\n\n{USAGE}")),
    }
}

pub struct Output {
    pub text: String,
    pub json: Value,
}

fn places_text(places: &[Place]) -> String {
    places.iter().map(|p| format!("{}:{}:{}  {}\n", p.path, p.line, p.column, p.text)).collect()
}

fn places_json(places: &[Place]) -> Value {
    json!(places.iter().map(|p| json!({ "path": p.path, "line": p.line, "column": p.column, "text": p.text })).collect::<Vec<_>>())
}

fn at_position(sessions: &mut Sessions, command: &str, target: &str) -> Result<Output, String> {
    let (file, line, col) = parse_target(target)?;
    let path = full_path(&file)?;
    let session = sessions.for_path(&path)?;
    let text = session.doc(&path)?;
    let pos = char_at(&text, line, col)?;
    let uri = lsp::path_to_uri(&path);
    let doc = move |utf8: bool| json!({ "textDocument": { "uri": uri }, "position": lsp::to_position(&text, pos, utf8) });
    match command {
        "refs" => {
            let result = session.ask(
                "textDocument/references",
                |utf8| {
                    let mut p = doc(utf8);
                    p["context"] = json!({ "includeDeclaration": true });
                    p
                },
                || Pending::References,
            )?;
            let mut places = located(session, &result);
            places.sort_by(|a, b| (&a.path, a.line, a.column).cmp(&(&b.path, b.line, b.column)));
            places.dedup();
            Ok(Output { text: places_text(&places), json: json!({ "server": session.program, "references": places_json(&places) }) })
        }
        "def" => {
            let result = session.ask("textDocument/definition", doc, || Pending::Definition)?;
            let places = located(session, &result);
            Ok(Output { text: places_text(&places), json: json!({ "server": session.program, "definitions": places_json(&places) }) })
        }
        "impl" => {
            // On an interface or trait: the types that implement it. On a concrete type (gopls,
            // rust-analyzer): the interfaces it satisfies or its impl blocks.
            let result = session.ask("textDocument/implementation", doc, || Pending::Definition)?;
            let mut places = located(session, &result);
            places.sort_by(|a, b| (&a.path, a.line, a.column).cmp(&(&b.path, b.line, b.column)));
            places.dedup();
            Ok(Output { text: places_text(&places), json: json!({ "server": session.program, "implementations": places_json(&places) }) })
        }
        "typedef" => {
            // From a variable, parameter or expression to the definition of its type.
            let result = session.ask("textDocument/typeDefinition", doc, || Pending::Definition)?;
            let mut places = located(session, &result);
            places.dedup();
            Ok(Output { text: places_text(&places), json: json!({ "server": session.program, "type_definitions": places_json(&places) }) })
        }
        _ => {
            let result = session.ask("textDocument/hover", doc, || Pending::Hover)?;
            let hover = lsp::hover_text(&result);
            let text = if hover.is_empty() { String::new() } else { format!("{hover}\n") };
            Ok(Output { text, json: json!({ "server": session.program, "hover": hover }) })
        }
    }
}

pub(crate) fn located(session: &Session, result: &Value) -> Vec<Place> {
    let mut texts = Texts::new(session);
    lsp::locations(result).iter().map(|(path, at)| texts.place(session, path, at)).collect()
}

/// A symbol as printed: where it is, its kind and name, and what holds it.
struct Symbol {
    place: Place,
    kind: &'static str,
    name: String,
    container: String,
    depth: usize,
    /// The last line of its range (1-based), when the server gives one.
    end: Option<usize>,
}

/// Kinds whose children are members worth listing in an outline: the methods and fields of a
/// type, the items of a module or an impl block (rust-analyzer lists an impl as an object).
fn holds_members(kind: &str) -> bool {
    matches!(kind, "module" | "namespace" | "package" | "class" | "interface" | "enum" | "struct" | "object")
}

/// The outline: a symbol stays when it has no container, or its container is a kept type or
/// module whose lines hold it, so locals and object-literal keys inside functions go. It works
/// on trees (a child names its parent) and on flat lists (SymbolInformation's containerName).
fn outline_of(list: Vec<Symbol>) -> Vec<Symbol> {
    let mut kept: Vec<Symbol> = Vec::new();
    for s in list {
        let held = s.container.is_empty()
            || kept.iter().any(|k| k.name == s.container && holds_members(k.kind) && k.place.line <= s.place.line && s.place.line <= k.end.unwrap_or(k.place.line));
        if held {
            kept.push(s);
        }
    }
    kept
}

/// Whether line `line` (1-based) of `lines` is part of an import (TypeScript and Python servers
/// list each name an import brings in): the statement it belongs to, the nearest line at or
/// above it that is not indented, starts with import, from, or a re-export.
fn in_import(lines: &[&str], line: usize) -> bool {
    let head = lines[..line.min(lines.len())].iter().rev().find(|l| !l.is_empty() && !l.starts_with([' ', '\t', '}', ')']));
    head.is_some_and(|h| ["import ", "import{", "from ", "export {", "export *", "export type {"].iter().any(|p| h.starts_with(p)))
}

/// DocumentSymbol trees (selectionRange, children) and flat SymbolInformation lists.
fn collect_symbols(session: &Session, file: &Path, texts: &mut Texts, list: &Value, depth: usize, container: &str, out: &mut Vec<Symbol>) {
    for s in list.as_array().into_iter().flatten() {
        let name = s["name"].as_str().unwrap_or("").to_string();
        let (path, start) = if s["location"].is_object() {
            let uri = s["location"]["uri"].as_str().unwrap_or("");
            (lsp::uri_to_path(uri).unwrap_or_else(|| file.to_path_buf()), s["location"]["range"]["start"].clone())
        } else {
            let range = if s["selectionRange"].is_object() { &s["selectionRange"] } else { &s["range"] };
            (file.to_path_buf(), range["start"].clone())
        };
        let held = s["containerName"].as_str().map(str::to_string).unwrap_or_else(|| container.to_string());
        let place = texts.place(session, &path, &if start.is_null() { json!({ "line": 0, "character": 0 }) } else { start });
        let kind = kind_name(&s["kind"]);
        let range = if s["location"].is_object() { &s["location"]["range"] } else { &s["range"] };
        let end = range["end"]["line"].as_u64().map(|l| l as usize + 1).filter(|e| *e > place.line);
        out.push(Symbol { place, kind, name: name.clone(), container: held, depth, end });
        if s["children"].is_array() {
            collect_symbols(session, file, texts, &s["children"], depth + 1, &name, out);
        }
    }
}

fn symbols(sessions: &mut Sessions, file: &str, query: Option<&str>, all: bool) -> Result<Output, String> {
    let path = full_path(file)?;
    let session = sessions.for_path(&path)?;
    session.doc(&path)?;
    let uri = lsp::path_to_uri(&path);
    let result = match query {
        Some(q) => session.ask("workspace/symbol", |_| json!({ "query": q }), || Pending::References)?,
        None => session.ask("textDocument/documentSymbol", |_| json!({ "textDocument": { "uri": uri } }), || Pending::References)?,
    };
    let mut texts = Texts::new(session);
    let mut list = Vec::new();
    let outline = query.is_none() && !all;
    collect_symbols(session, &path, &mut texts, &result, 0, "", &mut list);
    if outline {
        let source = std::fs::read_to_string(&path).unwrap_or_default();
        let lines: Vec<&str> = source.lines().collect();
        list.retain(|s| s.depth > 0 || !in_import(&lines, s.place.line));
        list = outline_of(list);
    }
    let text = list
        .iter()
        .map(|s| {
            let mut line = if query.is_some() {
                format!("{}:{}:{}  {} {}", s.place.path, s.place.line, s.place.column, s.kind, s.name)
            } else {
                format!("{}:{}:{}  {}{} {}", s.place.path, s.place.line, s.place.column, "  ".repeat(s.depth), s.kind, s.name)
            };
            // A nested list shows its holder by indent; a flat one names it.
            if !s.container.is_empty() && (query.is_some() || s.depth == 0) {
                line.push_str(&format!("  (in {})", s.container));
            }
            if let Some(end) = s.end {
                line.push_str(&format!("  lines {}-{end}", s.place.line));
            }
            line.push('\n');
            line
        })
        .collect();
    let json = json!({
        "server": session.program,
        "symbols": list.iter().map(|s| json!({
            "name": s.name, "kind": s.kind, "container": s.container,
            "path": s.place.path, "line": s.place.line, "column": s.place.column, "end_line": s.end,
        })).collect::<Vec<_>>(),
    });
    Ok(Output { text, json })
}

/// Another place a diagnostic names, and what the server says about it.
pub(crate) struct Related {
    pub(crate) place: Place,
    pub(crate) span: Option<Span>,
    pub(crate) message: String,
}

/// One diagnostic as printed.
pub(crate) struct Found {
    pub(crate) place: Place,
    /// Its range, unless the file cannot be read.
    pub(crate) span: Option<Span>,
    pub(crate) related: Vec<Related>,
    /// The project's folder, and the folder its paths are shown relative to.
    pub(crate) root: PathBuf,
    pub(crate) base: PathBuf,
    /// The file and the server's own diagnostic object, to ask for its quick fixes.
    pub(crate) file: PathBuf,
    pub(crate) raw: Value,
    pub(crate) severity: &'static str,
    pub(crate) code: String,
    pub(crate) source: String,
    pub(crate) message: String,
}

impl Found {
    /// A path the server gave (relative to the project, maybe with `:line:column`), as shown.
    pub(crate) fn shown_path(&self, path: &str) -> String {
        let full = self.root.join(path);
        full.strip_prefix(&self.base).unwrap_or(&full).display().to_string()
    }

    /// Shows its paths relative to `dir`; false when its file is not under it.
    pub(crate) fn rebase(&mut self, dir: &Path) -> bool {
        self.base = dir.to_path_buf();
        self.place.path = self.shown_path(&self.place.path);
        for i in 0..self.related.len() {
            self.related[i].place.path = self.shown_path(&self.related[i].place.path);
        }
        !Path::new(&self.place.path).is_absolute()
    }
}

/// The diagnostics the servers have for `files`, sorted, and the servers' names.
pub(crate) fn collect_diagnostics(sessions: &mut Sessions, files: &[String]) -> Result<(Vec<Found>, Vec<String>), String> {
    // Files for one server share it.
    let mut asked: Vec<(usize, PathBuf)> = Vec::new();
    for f in files {
        let path = full_path(f)?;
        sessions.for_path(&path)?.doc(&path)?;
        let i = sessions.list.iter().position(|s| s.serves(&path)).unwrap_or(0);
        asked.push((i, path));
    }
    let mut found = Vec::new();
    let mut servers = Vec::new();
    for (i, session) in sessions.list.iter_mut().enumerate() {
        if !asked.iter().any(|(s, _)| *s == i) {
            continue;
        }
        // Checks (cargo check, tsc) report after loading ends; wait for them to go quiet.
        session.settle(Duration::from_secs(3))?;
        servers.push(session.program.clone());
        let mine: Vec<PathBuf> = asked.iter().filter(|(s, _)| *s == i).map(|(_, p)| p.clone()).collect();
        for path in mine {
            let list = raw_diagnostics(session, &path);
            let mut texts = Texts::new(session);
            found.extend(list.iter().filter(|d| !annotate_diag::repeats(d, &list)).map(|d| found_of(session, &mut texts, &path, d)));
        }
    }
    sort_found(&mut found);
    Ok((found, servers))
}

/// One LSP diagnostic of `path` as printed.
pub(crate) fn found_of(session: &Session, texts: &mut Texts, path: &Path, d: &Value) -> Found {
    let place = texts.place(session, path, &d["range"]["start"]);
    let code = match &d["code"] {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    let related = d["relatedInformation"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let (file, range) = (lsp::uri_to_path(r["location"]["uri"].as_str()?)?, &r["location"]["range"]);
            Some(Related { place: texts.place(session, &file, &range["start"]), span: texts.span(session, &file, range), message: r["message"].as_str().unwrap_or("").to_string() })
        })
        .collect();
    Found {
        place,
        span: texts.span(session, path, &d["range"]),
        related,
        root: session.root.clone(),
        base: session.root.clone(),
        file: path.to_path_buf(),
        raw: d.clone(),
        severity: severity_name(d["severity"].as_u64().unwrap_or(1)),
        code,
        source: d["source"].as_str().unwrap_or("").to_string(),
        message: d["message"].as_str().unwrap_or("").to_string(),
    }
}

/// Diagnostics in file, line, column order, with the same one twice (a push and a pull) once.
pub(crate) fn sort_found(found: &mut Vec<Found>) {
    found.sort_by(|a, b| (&a.place.path, a.place.line, a.place.column, &a.message).cmp(&(&b.place.path, b.place.line, b.place.column, &b.message)));
    found.dedup_by(|a, b| a.place == b.place && a.message == b.message);
}

/// The diagnostics a server has for an opened file, as it sent them: pushed ones and, when it
/// answers `textDocument/diagnostic`, pulled ones. The caller settles the session first.
pub(crate) fn raw_diagnostics(session: &mut Session, path: &Path) -> Vec<Value> {
    let mut list = session.pushed.get(path).cloned().unwrap_or_default();
    if session.pulls_diagnostics() {
        let uri = lsp::path_to_uri(path);
        let p = path.to_path_buf();
        if let Ok(r) = session.ask("textDocument/diagnostic", |_| json!({ "textDocument": { "uri": uri } }), || Pending::Diagnostic { path: p.clone() }) {
            list.extend(r["items"].as_array().cloned().unwrap_or_default());
        }
    }
    list
}

pub(crate) fn diagnostics(sessions: &mut Sessions, files: &[String]) -> Result<Output, String> {
    let (found, servers) = collect_diagnostics(sessions, files)?;
    let drawings = annotate_diag::drawings(&found);
    let text = annotate_diag::text(&found, &drawings);
    let errors = found.iter().filter(|f| f.severity == "error").count();
    let warnings = found.iter().filter(|f| f.severity == "warning").count();
    let json = json!({
        "servers": servers,
        "errors": errors,
        "warnings": warnings,
        "diagnostics": found.iter().zip(&drawings).map(|(f, d)| found_json(f, d)).collect::<Vec<_>>(),
    });
    Ok(Output { text, json })
}

/// A diagnostic as one printed line: `path:line:column  severity code  message [source]`.
pub(crate) fn line_of(f: &Found) -> String {
    let mut tags = vec![f.severity.to_string()];
    if !f.code.is_empty() {
        tags.push(f.code.clone());
    }
    let first = f.message.lines().next().unwrap_or("");
    let source = if f.source.is_empty() { String::new() } else { format!(" [{}]", f.source) };
    format!("{}:{}:{}  {}  {first}{source}\n", f.place.path, f.place.line, f.place.column, tags.join(" "))
}

/// A diagnostic as `--json` shows it, with its drawing when it has one.
pub(crate) fn found_json(f: &Found, drawing: &str) -> Value {
    // Where a range ends; where it starts when the file cannot be read.
    let end = |span: &Option<Span>, start: &Place| match span {
        Some(s) => {
            let line = s.text.char_to_line(s.end);
            (line + 1, s.end - s.text.line_to_char(line) + 1)
        }
        None => (start.line, start.column),
    };
    let (end_line, end_column) = end(&f.span, &f.place);
    let related: Vec<Value> = f
        .related
        .iter()
        .map(|r| {
            let (end_line, end_column) = end(&r.span, &r.place);
            json!({ "path": r.place.path, "line": r.place.line, "column": r.place.column, "end_line": end_line, "end_column": end_column, "message": r.message, "text": r.place.text })
        })
        .collect();
    let mut out = json!({
        "path": f.place.path, "line": f.place.line, "column": f.place.column, "end_line": end_line, "end_column": end_column,
        "severity": f.severity, "code": f.code, "source": f.source, "message": f.message, "text": f.place.text, "related": related,
    });
    if !drawing.is_empty() {
        out["rendered"] = drawing.into();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_outline_leaves_out_imports_locals_and_object_keys() {
        let source = "import {\n  a,\n  b,\n} from \"x\";\nimport c from \"c\";\nexport type { D } from \"d\";\nconst e = 1;\nfunction f() {\n  const g = { h: 1 };\n}\n";
        let lines: Vec<&str> = source.lines().collect();
        assert!(in_import(&lines, 2) && in_import(&lines, 3) && in_import(&lines, 5) && in_import(&lines, 6));
        assert!(!in_import(&lines, 7) && !in_import(&lines, 9));

        let sym = |name: &str, kind: &'static str, container: &str, line: usize, end: Option<usize>| Symbol {
            place: Place { path: "a.ts".into(), line, column: 1, text: String::new() },
            kind,
            name: name.into(),
            container: container.into(),
            depth: 0,
            end,
        };
        let flat = vec![
            sym("f", "function", "", 8, Some(10)),
            sym("g", "variable", "f", 9, None),
            sym("h", "property", "g", 9, None),
            sym("P", "interface", "", 11, Some(14)),
            sym("id", "property", "P", 12, None),
            sym("impl P", "object", "", 15, Some(20)),
            sym("run", "method", "impl P", 16, Some(19)),
            sym("x", "variable", "run", 17, None),
            // Same name as a kept type, but outside its lines: a local elsewhere.
            sym("id", "property", "P", 30, None),
        ];
        let names: Vec<String> = outline_of(flat).into_iter().map(|s| format!("{}:{}", s.name, s.place.line)).collect();
        assert_eq!(names, ["f:8", "P:11", "id:12", "impl P:15", "run:16"]);
    }

    #[test]
    fn kinds_and_severities_have_names() {
        assert_eq!(kind_name(&json!(12)), "function");
        assert_eq!(kind_name(&json!(23)), "struct");
        assert_eq!(kind_name(&json!(0)), "symbol");
        assert_eq!(kind_name(&json!(99)), "symbol");
        assert_eq!(severity_name(1), "error");
        assert_eq!(severity_name(4), "hint");
    }

    #[test]
    fn args_take_json_and_a_query() {
        let a = args(&["f.rs".into(), "--query".into(), "Foo".into(), "--json".into()]).unwrap();
        assert!(a.json);
        assert_eq!(a.query.as_deref(), Some("Foo"));
        assert_eq!(a.positional, vec!["f.rs".to_string()]);
        assert!(args(&["--bad".into()]).is_err());
        assert!(args(&["--query".into()]).is_err());
        let c = args(&["a.rs:1:2".into(), "--outgoing".into(), "--depth".into(), "3".into()]).unwrap();
        assert!(c.outgoing);
        assert_eq!(c.depth, Some(3));
        assert!(args(&["--depth".into(), "4".into()]).is_err());
        assert!(args(&["--depth".into(), "0".into()]).is_err());
        assert!(args(&["--depth".into()]).is_err());
    }

    #[test]
    fn places_print_like_grep() {
        let p = vec![Place { path: "src/a.rs".into(), line: 3, column: 9, text: "let x = 1;".into() }];
        assert_eq!(places_text(&p), "src/a.rs:3:9  let x = 1;\n");
        assert_eq!(places_json(&p)[0]["column"], 9);
    }
}
