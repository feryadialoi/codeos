//! `codeos edit <op> ...`: edits aimed at a symbol instead of matching text, so an agent's
//! edit cannot fail on whitespace or a duplicated line.
//!
//! - `replace <file> <symbol>`: the whole symbol (its documentSymbol range, doc comments and
//!   attributes directly above it included) becomes the text.
//! - `insert-after` / `insert-before <file> <symbol>`: the text goes next to the symbol, with
//!   one blank line between, indented like it.
//! - `rename-param <file> <symbol> <param> <new>`: renames a parameter of a function through
//!   `codeos rename`.
//! - `add-param` and `remove-param`: change a function's parameters and every call
//!   (`src/signature.rs`).
//!
//! A symbol is a name path such as `parse`, `Table::row_of`, `impl Table/row_of` or
//! `tests::parse_works`, matched on its last segment and narrowed by the earlier ones as
//! containers. `name@LINE` picks among symbols with the same path. The text is re-indented
//! to the symbol, the file is written through a temporary file and a rename, the language
//! server is told, and the file's diagnostics after the edit come back.

use std::io::{IsTerminal, Read};
use std::path::Path;

use ropey::Rope;
use serde_json::{Value, json};

use crate::cli::{Sessions, full_path};
use crate::file::File;
use crate::lsp::{self, Pending};
use crate::query::{self, Output};

pub const USAGE: &str = "\
Usage:
  codeos edit files [--dry-run] [--check] [--json] [--edits-file F]   (edits as JSON on stdin; codeos edit files --help)
  codeos edit replace <file> <symbol> [--text-file F] [--json]
  codeos edit insert-after <file> <symbol> [--text-file F] [--json]
  codeos edit insert-before <file> <symbol> [--text-file F] [--json]
  codeos edit rename-param <file> <symbol> <param> <new_name> [--json]
  codeos edit structural <action> <file>:<line>:<column> [--with <template>] [--json]
    (split-args, join-args, arg-left, arg-right, statement-up, statement-down,
     remove-surrounding, surround, list: codeos edit structural --help)
  codeos edit add-param <file> <symbol> <param-text> --at <index> --value <expression> [--json]
  codeos edit remove-param <file> <symbol> <param-name> [--json]
  codeos edit move-symbol <file> <symbol> <to-file> [--dry-run] [--json]
  codeos edit safe-delete <file> <symbol> [--force] [--json]

<symbol> is a name path: parse, Table::row_of, \"impl Table/row_of\", tests::parse_works.
The last segment names the symbol, earlier ones narrow it by its containers; name@LINE
picks one of several with the same path. The text comes from --text-file or stdin; it
is re-indented to the symbol. Prints what changed (path:first-last), then the file's
diagnostics after the edit.

safe-delete deletes the symbol (with its doc comments and attributes) only when nothing
uses it; with uses, or implementations for a trait or interface, it deletes nothing, lists
them as path:line:column  text and exits 1. --force deletes anyway and lists what now breaks.";

/// What an edit does to the symbol's lines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    Replace,
    After,
    Before,
}

/// A symbol of the file's documentSymbol tree, with the lines it covers.
#[derive(Debug, Clone, PartialEq)]
pub struct Sym {
    pub name: String,
    pub kind: &'static str,
    /// Names of the symbols that hold it, outermost first.
    pub path: Vec<String>,
    /// 0-based line of its name.
    pub line: usize,
    /// LSP position of its name.
    pub sel: Value,
    pub start: usize,
    /// 0-based line and character where its range ends.
    pub end: (usize, usize),
    /// LSP position where its range ends.
    pub end_pos: Value,
}

impl Sym {
    /// The name path to give to address exactly this symbol.
    pub fn full(&self) -> String {
        let mut parts = self.path.clone();
        parts.push(self.name.clone());
        parts.join("/")
    }
}

/// The symbols of a documentSymbol answer (nested DocumentSymbol or flat SymbolInformation).
pub fn parse_symbols(list: &Value) -> Vec<Sym> {
    let mut out = Vec::new();
    walk(list, &mut Vec::new(), &mut out);
    out
}

fn walk(list: &Value, held: &mut Vec<String>, out: &mut Vec<Sym>) {
    for s in list.as_array().into_iter().flatten() {
        let name = s["name"].as_str().unwrap_or("").to_string();
        let (range, sel, path) = if s["location"].is_object() {
            let r = s["location"]["range"].clone();
            let c = s["containerName"].as_str().filter(|c| !c.is_empty());
            let path = held.iter().cloned().chain(c.map(String::from)).collect();
            (r.clone(), r["start"].clone(), path)
        } else {
            let sel = if s["selectionRange"].is_object() { s["selectionRange"]["start"].clone() } else { s["range"]["start"].clone() };
            (s["range"].clone(), sel, held.clone())
        };
        let n = |v: &Value| v.as_u64().unwrap_or(0) as usize;
        out.push(Sym {
            name: name.clone(),
            kind: query::kind_name(&s["kind"]),
            path,
            line: n(&sel["line"]),
            sel: sel.clone(),
            start: n(&range["start"]["line"]),
            end: (n(&range["end"]["line"]), n(&range["end"]["character"])),
            end_pos: range["end"].clone(),
        });
        if s["children"].is_array() {
            held.push(name);
            walk(&s["children"], held, out);
            held.pop();
        }
    }
}

fn segments(query: &str) -> Vec<String> {
    query.replace("::", "/").split('/').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

/// Whether symbol name `name` answers to `seg`: equal, a Go method `(*T).m` as `m` or `T.m`, or for a
/// container also an `impl` block naming the type (`impl Table`, `impl Trait for Table`).
fn seg_matches(name: &str, seg: &str, container: bool) -> bool {
    if name == seg || name.strip_prefix("impl ") == Some(seg) || name.ends_with(&format!(".{seg}")) || name.replace(['(', ')', '*'], "") == seg {
        return true;
    }
    container && name.starts_with("impl ") && name[5..].split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|w| w == seg)
}

fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != cb)).min(row[j] + 1).min(row[j + 1] + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// The one symbol `query` names; an error that lists the closest names when none matches,
/// and each candidate with its path:line and exact name path when several do.
pub fn resolve<'a>(syms: &'a [Sym], query: &str, shown: &str) -> Result<&'a Sym, String> {
    let (query, at) = match query.rsplit_once('@') {
        Some((q, n)) if n.parse::<usize>().is_ok() => (q, n.parse::<usize>().ok()),
        _ => (query, None),
    };
    let segs = segments(query);
    let Some((last, context)) = segs.split_last() else { return Err("the symbol is empty".into()) };
    let found: Vec<&Sym> = syms
        .iter()
        .filter(|s| seg_matches(&s.name, last, false))
        .filter(|s| {
            let mut held = s.path.iter();
            context.iter().all(|c| held.any(|h| seg_matches(h, c, true)))
        })
        .filter(|s| at.is_none_or(|n| s.line + 1 == n))
        .collect();
    match found.as_slice() {
        [one] => Ok(one),
        [] => {
            let mut near: Vec<(bool, usize, String)> = syms
                .iter()
                .map(|s| (!s.name.to_lowercase().contains(&last.to_lowercase()), distance(&s.name.to_lowercase(), &last.to_lowercase()), s.full()))
                .collect();
            near.sort();
            near.dedup_by(|a, b| a.2 == b.2);
            let list: Vec<String> = near.into_iter().take(5).map(|(_, _, n)| format!("  {n}")).collect();
            let hint = if list.is_empty() { "the file has no symbols".to_string() } else { format!("closest names:\n{}", list.join("\n")) };
            Err(format!("no symbol {query:?} in {shown}; {hint}"))
        }
        many => {
            let list: Vec<String> = many
                .iter()
                .map(|s| format!("  {shown}:{}  {} {}  use {}@{}", s.line + 1, s.kind, s.full(), s.full(), s.line + 1))
                .collect();
            Err(format!("{query:?} matches {} symbols in {shown}; name one of them:\n{}", many.len(), list.join("\n")))
        }
    }
}

/// Whether a line sits on top of a symbol as its doc comment or attribute.
fn above_symbol(line: &str, python: bool) -> bool {
    let t = line.trim_start();
    if t.starts_with("//!") || t.starts_with("/*!") {
        return false;
    }
    t.starts_with("//") || t.starts_with("#[") || t.starts_with('@') || t.starts_with("/*") || t.starts_with('*') || (python && t.starts_with('#'))
}

/// The first line (0-based) of a symbol starting on `start`, with the comment and attribute
/// lines directly above it (no blank line between).
pub fn start_with_docs(lines: &[&str], start: usize, python: bool) -> usize {
    let mut first = start.min(lines.len());
    while first > 0 && above_symbol(lines[first - 1], python) {
        first -= 1;
    }
    first
}

/// The first and last line (0-based, inclusive) an edit of `sym` covers in `src`.
pub fn span(src: &str, sym: &Sym, python: bool) -> (usize, usize) {
    let lines: Vec<&str> = src.lines().collect();
    let first = start_with_docs(&lines, sym.start, python);
    // A range that ends at column 0 stops before that line.
    let mut last = sym.end.0;
    if sym.end.1 == 0 && last > sym.start {
        last -= 1;
    }
    (first, last.min(lines.len().saturating_sub(1)).max(first))
}

fn leading(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// `text` without its common indentation, then indented by `indent`; blank lines stay empty
/// and trailing newlines go. Line ends are `nl`.
pub fn reindent(text: &str, indent: &str, nl: &str) -> String {
    let lines: Vec<&str> = text.trim_end_matches(['\n', '\r']).lines().collect();
    let common = lines.iter().filter(|l| !l.trim().is_empty()).map(|l| leading(l).chars().count()).min().unwrap_or(0);
    lines
        .iter()
        .map(|l| if l.trim().is_empty() { String::new() } else { format!("{indent}{}", l.trim_end_matches('\r').chars().skip(common).collect::<String>()) })
        .collect::<Vec<_>>()
        .join(nl)
}

/// Applies `op` to lines `first..=last` (0-based) of `src` with `text`; the new source and the
/// first and last line (1-based) of what was written.
pub fn apply(src: &str, op: Op, first: usize, last: usize, text: &str) -> (String, usize, usize) {
    let mut starts = vec![0usize];
    starts.extend(src.match_indices('\n').map(|(i, _)| i + 1));
    let at = |line: usize| starts.get(line).copied().unwrap_or(src.len()).min(src.len());
    let nl = if src.contains("\r\n") { "\r\n" } else { "\n" };
    let indent = src[at(first)..].lines().next().map(leading).unwrap_or("");
    let block = reindent(text, indent, nl);
    let n = block.lines().count().max(1);
    let (from, to) = (at(first), at(last + 1));
    match op {
        Op::Replace => {
            let ended = src[from..to].ends_with('\n');
            (format!("{}{block}{}{}", &src[..from], if ended { nl } else { "" }, &src[to..]), first + 1, first + n)
        }
        Op::After => {
            let lead = if src[..to].ends_with('\n') { "" } else { nl };
            (format!("{}{lead}{nl}{block}{nl}{}", &src[..to], &src[to..]), last + 3, last + 2 + n)
        }
        Op::Before => (format!("{}{block}{nl}{nl}{}", &src[..from], &src[from..]), first + 1, first + n),
    }
}

const KEYWORDS: [&str; 8] = ["mut", "ref", "const", "var", "val", "let", "inout", "final"];

/// The char offset in `sig` (which starts at the function's name) of parameter `param` in
/// its parameter list; None when no parameter has that name.
pub fn find_param(sig: &str, param: &str) -> Option<usize> {
    let c: Vec<char> = sig.chars().collect();
    let word = |ch: char| ch.is_alphanumeric() || ch == '_';
    let mut i = 0;
    while i < c.len() && word(c[i]) {
        i += 1;
    }
    let skip_space = |i: &mut usize| {
        while *i < c.len() && c[*i].is_whitespace() {
            *i += 1;
        }
    };
    skip_space(&mut i);
    if c.get(i) == Some(&'<') {
        let mut depth = 0;
        while i < c.len() {
            match c[i] {
                '<' => depth += 1,
                '>' if i > 0 && c[i - 1] != '-' => {
                    depth -= 1;
                    if depth == 0 {
                        i += 1;
                        break;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        skip_space(&mut i);
    }
    if c.get(i) != Some(&'(') {
        return None;
    }
    // Split the list at top-level commas.
    let mut segs: Vec<(usize, usize)> = Vec::new();
    let mut depth = 0;
    let mut begin = i + 1;
    while i < c.len() {
        match c[i] {
            '(' | '[' | '{' | '<' => depth += 1,
            '>' if i > 0 && c[i - 1] == '-' => {}
            ')' | ']' | '}' | '>' => {
                depth -= 1;
                if depth == 0 {
                    segs.push((begin, i));
                    break;
                }
            }
            ',' if depth == 1 => {
                segs.push((begin, i));
                begin = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    for (a, b) in segs {
        let seg = &c[a..b];
        let cut = seg.iter().position(|&ch| ch == ':' || ch == '=');
        let prefix = &seg[..cut.unwrap_or(seg.len())];
        let mut words: Vec<(usize, String)> = Vec::new();
        let mut j = 0;
        while j < prefix.len() {
            if word(prefix[j]) {
                let s = j;
                while j < prefix.len() && word(prefix[j]) {
                    j += 1;
                }
                let w: String = prefix[s..j].iter().collect();
                if !KEYWORDS.contains(&w.as_str()) {
                    words.push((a + s, w));
                }
            } else {
                j += 1;
            }
        }
        let by_colon = cut.is_some_and(|k| seg[k] == ':');
        let hit = if by_colon {
            words.last().filter(|(_, w)| w == param)
        } else {
            words.first().filter(|(_, w)| w == param).or(words.last().filter(|(_, w)| w == param))
        };
        if let Some((at, _)) = hit {
            return Some(*at);
        }
    }
    None
}

/// The char index in `rope` where the signature of `sym` starts, at its name: servers differ on
/// whether the selection range or the range starts at the doc comments, so take the range's
/// lines, skip the comment and attribute lines on top, and find the name there.
pub(crate) fn signature_start(rope: &Rope, sym: &Sym, end: usize) -> usize {
    let from = rope.line_to_char(sym.start.min(rope.len_lines().saturating_sub(1)));
    let mut at = from;
    while at < end && above_symbol(&rope.line(rope.char_to_line(at)).to_string(), false) {
        at = rope.line_to_char(rope.char_to_line(at) + 1);
    }
    let name = sym.name.rsplit('.').next().unwrap_or(&sym.name);
    let chars: Vec<char> = rope.slice(at.min(end)..end).chars().collect();
    let n: Vec<char> = name.chars().collect();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    (0..chars.len().saturating_sub(n.len().saturating_sub(1)))
        .find(|&i| chars[i..].starts_with(&n) && (i == 0 || !word(chars[i - 1])) && chars.get(i + n.len()).is_none_or(|c| !word(*c)))
        .map_or(at, |i| at + i)
}

/// The char index in `rope` of the name of `sym`: its selection range when that starts at the name,
/// else (servers that give only a range, which starts at the doc comments or `pub`) found in its signature.
pub(crate) fn name_start(rope: &Rope, sym: &Sym, utf8: bool) -> usize {
    let name = sym.name.rsplit('.').next().unwrap_or(&sym.name);
    let sel = lsp::from_position(rope, &sym.sel, utf8);
    let here: String = rope.slice(sel..rope.len_chars().min(sel + name.chars().count())).chars().collect();
    if here == name {
        return sel;
    }
    signature_start(rope, sym, lsp::from_position(rope, &sym.end_pos, utf8))
}

/// `codeos edit ...`: reads the text (--text-file or stdin) here, then answers through the
/// project's daemon or this process; the exit code.
pub fn run(list: &[String]) -> i32 {
    if list.first().is_some_and(|a| a == "structural") {
        return crate::structcli::run(&list[1..]);
    }
    if list.first().is_some_and(|a| a == "files") {
        return crate::batch::cli(&list[1..]);
    }
    if list.is_empty() || list.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return 0;
    }
    let mut args: Vec<String> = Vec::new();
    let mut text_file = None;
    let mut it = list.iter();
    while let Some(a) = it.next() {
        if a == "--text-file" {
            text_file = it.next().cloned();
            if text_file.is_none() {
                eprintln!("codeos edit: --text-file needs a file\n\n{USAGE}");
                return 2;
            }
        } else {
            args.push(a.clone());
        }
    }
    let writes_text = matches!(args[0].as_str(), "replace" | "insert-after" | "insert-before");
    if writes_text && !args.iter().any(|a| a == "--text") {
        let text = match &text_file {
            Some(f) => std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}")),
            None if std::io::stdin().is_terminal() => Err("give the text with --text-file or on stdin".to_string()),
            None => {
                let mut s = String::new();
                std::io::stdin().read_to_string(&mut s).map(|_| s).map_err(|e| format!("stdin: {e}"))
            }
        };
        match text {
            Ok(t) => args.extend(["--text".to_string(), t]),
            Err(e) => {
                eprintln!("codeos edit: {e}");
                return 2;
            }
        }
    }
    let a = match query::args(&args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("codeos edit: {e}\n\n{USAGE}");
            return 2;
        }
    };
    let result = match crate::daemon::ask("edit", &args) {
        Some(answer) => answer,
        None => query::answer("edit", &a, &mut Sessions::default()),
    };
    query::print("edit", a.json, result)
}

/// One edit: `positional` is the op, the file, the symbol and what the op needs.
pub fn query(sessions: &mut Sessions, positional: &[String], text: Option<&str>, force: bool) -> Result<Output, String> {
    let op = positional.first().map(String::as_str).unwrap_or("");
    match (op, &positional[positional.len().min(1)..]) {
        ("safe-delete", rest) => crate::safedelete::query(sessions, rest, force),
        ("replace", [file, symbol]) => edit(sessions, Op::Replace, file, symbol, text),
        ("insert-after", [file, symbol]) => edit(sessions, Op::After, file, symbol, text),
        ("insert-before", [file, symbol]) => edit(sessions, Op::Before, file, symbol, text),
        ("rename-param", [file, symbol, param, new]) => rename_param(sessions, file, symbol, param, new),
        _ => Err(format!("give an operation and its arguments\n\n{USAGE}")),
    }
}

/// The file's symbols as the server reports them, with the file's text.
pub(crate) fn symbols_of(sessions: &mut Sessions, path: &Path) -> Result<(Rope, Vec<Sym>), String> {
    let session = sessions.for_path(path)?;
    let text = session.doc(path)?;
    let uri = lsp::path_to_uri(path);
    let result = session.ask("textDocument/documentSymbol", |_| json!({ "textDocument": { "uri": uri } }), || Pending::References)?;
    Ok((text, parse_symbols(&result)))
}

pub(crate) fn is_python(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "py")
}

fn edit(sessions: &mut Sessions, op: Op, file: &str, symbol: &str, text: Option<&str>) -> Result<Output, String> {
    let text = text.filter(|t| !t.trim().is_empty()).ok_or("the text is empty")?;
    let path = full_path(file)?;
    let (rope, syms) = symbols_of(sessions, &path)?;
    let shown = sessions.for_path(&path)?.shows(&path);
    let sym = resolve(&syms, symbol, &shown)?;
    let src = rope.to_string();
    let (first, last) = span(&src, sym, is_python(&path));
    let (new, from, to) = apply(&src, op, first, last, text);
    write_atomic(&path, &new)?;
    let verb = match op {
        Op::Replace => "replaced",
        Op::After => "inserted after",
        Op::Before => "inserted before",
    };
    let diag = query::diagnostics(sessions, &[path.display().to_string()])?;
    let head = format!("{shown}:{from}-{to}  {verb} {} {}\n", sym.kind, sym.full());
    Ok(Output {
        text: format!("{head}{}", diagnostics_text(&diag)),
        json: json!({
            "op": verb, "symbol": sym.full(), "kind": sym.kind, "path": shown, "first": from, "last": to,
            "errors": diag.json["errors"], "warnings": diag.json["warnings"], "diagnostics": diag.json["diagnostics"],
        }),
    })
}

pub(crate) fn diagnostics_text(diag: &Output) -> String {
    if diag.text.is_empty() {
        "Diagnostics: none\n".to_string()
    } else {
        format!("Diagnostics: {} errors, {} warnings\n{}", diag.json["errors"], diag.json["warnings"], diag.text)
    }
}

/// Writes `text` to `path` through a temporary file and a rename, keeping its permissions.
pub fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    let mut f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    f.text = Rope::from_str(text);
    f.changed();
    f.save().map_err(|e| format!("{}: {e}", path.display()))
}

fn rename_param(sessions: &mut Sessions, file: &str, symbol: &str, param: &str, new: &str) -> Result<Output, String> {
    let path = full_path(file)?;
    let (rope, syms) = symbols_of(sessions, &path)?;
    let (shown, utf8) = {
        let s = sessions.for_path(&path)?;
        (s.shows(&path), s.utf8())
    };
    let sym = resolve(&syms, symbol, &shown)?;
    let end = lsp::from_position(&rope, &sym.end_pos, utf8);
    let base = signature_start(&rope, sym, end);
    let sig: String = rope.slice(base..end.max(base)).chars().collect();
    let off = find_param(&sig, param).ok_or_else(|| format!("{shown}: {} has no parameter {param:?}", sym.full()))?;
    let at = base + off;
    let line = rope.char_to_line(at);
    let target = format!("{}:{}:{}", path.display(), line + 1, at - rope.line_to_char(line) + 1);
    let exe = std::env::current_exe().map_err(|e| format!("can't find the codeos binary: {e}"))?;
    let out = std::process::Command::new(exe).arg("rename").args([&target, new, "--json"]).output().map_err(|e| format!("codeos rename: {e}"))?;
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    if reply["ok"] != true {
        return Err(reply["error"].as_str().map(String::from).unwrap_or_else(|| String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    let files = reply["files"].as_array().cloned().unwrap_or_default();
    let mut text = format!("{shown}:{}  renamed parameter {param} to {new} in {}: {} edits in {} files\n", line + 1, sym.full(), reply["edits"], files.len());
    for f in &files {
        text.push_str(&format!("  {}  {}\n", f["path"].as_str().unwrap_or(""), f["edits"]));
    }
    let left = reply["leftovers"].as_array().cloned().unwrap_or_default();
    if !left.is_empty() {
        text.push_str(&format!("Not renamed: {} mentions the language server does not track\n", left.len()));
        for l in &left {
            text.push_str(&format!("  {}:{}  {}\n", l["path"].as_str().unwrap_or(""), l["line"], l["text"].as_str().unwrap_or("")));
        }
    }
    let diag = query::diagnostics(sessions, &[path.display().to_string()])?;
    text.push_str(&diagnostics_text(&diag));
    Ok(Output {
        text,
        json: json!({
            "op": "renamed parameter", "symbol": sym.full(), "param": param, "new_name": new, "path": shown, "line": line + 1,
            "edits": reply["edits"], "files": reply["files"], "leftovers": reply["leftovers"],
            "errors": diag.json["errors"], "warnings": diag.json["warnings"], "diagnostics": diag.json["diagnostics"],
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> Vec<Sym> {
        let r = |a: u64, b: u64| json!({ "start": { "line": a, "character": 0 }, "end": { "line": b, "character": 1 } });
        let list = json!([
            { "name": "parse", "kind": 12, "range": r(0, 2), "selectionRange": r(0, 0), "children": [] },
            { "name": "impl Table", "kind": 5, "range": r(4, 12), "selectionRange": r(4, 4), "children": [
                { "name": "row_of", "kind": 6, "range": r(5, 7), "selectionRange": r(5, 5) },
                { "name": "parse", "kind": 6, "range": r(8, 11), "selectionRange": r(8, 8) },
            ] },
            { "name": "tests", "kind": 2, "range": r(14, 20), "selectionRange": r(14, 14), "children": [
                { "name": "parse_works", "kind": 12, "range": r(16, 19), "selectionRange": r(16, 16) },
            ] },
        ]);
        parse_symbols(&list)
    }

    #[test]
    fn a_name_path_resolves_to_one_symbol() {
        let s = tree();
        assert_eq!(resolve(&s, "row_of", "a.rs").unwrap().line, 5);
        assert_eq!(resolve(&s, "Table::row_of", "a.rs").unwrap().line, 5);
        assert_eq!(resolve(&s, "impl Table/row_of", "a.rs").unwrap().line, 5);
        assert_eq!(resolve(&s, "tests::parse_works", "a.rs").unwrap().line, 16);
        assert_eq!(resolve(&s, "Table::parse", "a.rs").unwrap().line, 8);
        assert_eq!(resolve(&s, "parse@1", "a.rs").unwrap().line, 0);
        assert!(seg_matches("(*Counter).Inc", "Counter.Inc", false));
        assert!(seg_matches("(*Counter).Inc", "Inc", false));
    }

    #[test]
    fn several_matches_are_listed_with_the_path_to_use() {
        let e = resolve(&tree(), "parse", "a.rs").unwrap_err();
        assert!(e.contains("matches 2 symbols"), "{e}");
        assert!(e.contains("a.rs:1  function parse  use parse@1"), "{e}");
        assert!(e.contains("a.rs:9  method impl Table/parse  use impl Table/parse@9"), "{e}");
    }

    #[test]
    fn no_match_lists_the_closest_names() {
        let e = resolve(&tree(), "row_off", "a.rs").unwrap_err();
        assert!(e.contains("no symbol"), "{e}");
        assert!(e.contains("closest names:\n  impl Table/row_of"), "{e}");
        assert!(resolve(&tree(), "Other::row_of", "a.rs").is_err());
        assert!(resolve(&[], "x", "a.rs").unwrap_err().contains("no symbols"));
    }

    #[test]
    fn the_span_takes_doc_comments_and_attributes_above() {
        let src = "fn a() {}\n\n/// Docs.\n/// More.\n#[inline]\nfn b() {\n    1\n}\n";
        let s = Sym { name: "b".into(), kind: "function", path: vec![], line: 5, sel: json!({}), start: 5, end: (7, 1), end_pos: json!({}) };
        assert_eq!(span(src, &s, false), (2, 7));
        // A blank line cuts it off; an inner doc comment is not the symbol's.
        let src = "//! Crate docs.\nfn b() {}\n";
        let s = Sym { start: 1, end: (1, 9), ..s };
        assert_eq!(span(src, &s, false), (1, 1));
        // A range ending at column 0 stops on the line before.
        let src = "fn b() {\n}\n\nfn c() {}\n";
        let s = Sym { start: 0, end: (2, 0), ..s };
        assert_eq!(span(src, &s, false), (0, 1));
    }

    #[test]
    fn text_is_reindented_to_the_symbol() {
        assert_eq!(reindent("fn x() {\n    1\n}\n", "    ", "\n"), "    fn x() {\n        1\n    }");
        assert_eq!(reindent("        fn x() {\n            1\n\n        }", "  ", "\n"), "  fn x() {\n      1\n\n  }");
        assert_eq!(reindent("x", "", "\n"), "x");
    }

    #[test]
    fn replace_and_insert_keep_one_blank_line() {
        let src = "impl T {\n    fn a() {}\n\n    fn b() {\n        1\n    }\n}\n";
        // fn b covers lines 3..=5
        let (r, f, l) = apply(src, Op::Replace, 3, 5, "fn b() {\n    2\n}");
        assert_eq!(r, "impl T {\n    fn a() {}\n\n    fn b() {\n        2\n    }\n}\n");
        assert_eq!((f, l), (4, 6));
        let (r, f, l) = apply(src, Op::After, 3, 5, "fn c() {}");
        assert_eq!(r, "impl T {\n    fn a() {}\n\n    fn b() {\n        1\n    }\n\n    fn c() {}\n}\n");
        assert_eq!((f, l), (8, 8));
        let (r, f, l) = apply(src, Op::Before, 1, 1, "fn z() {}");
        assert_eq!(r, "impl T {\n    fn z() {}\n\n    fn a() {}\n\n    fn b() {\n        1\n    }\n}\n");
        assert_eq!((f, l), (2, 2));
    }

    #[test]
    fn a_last_line_without_newline_still_gets_the_blank_line() {
        let (r, f, l) = apply("fn a() {}", Op::After, 0, 0, "fn b() {}");
        assert_eq!(r, "fn a() {}\n\nfn b() {}\n");
        assert_eq!((f, l), (3, 3));
        let (r, _, _) = apply("fn a() {}", Op::Replace, 0, 0, "fn b() {}\n");
        assert_eq!(r, "fn b() {}");
    }

    #[test]
    fn a_parameter_is_found_in_the_signature() {
        let sig = "row_of(&self, row: usize, mut col: u8) -> usize {";
        assert_eq!(find_param(sig, "row"), Some(14));
        assert_eq!(find_param(sig, "col"), Some(30));
        assert_eq!(find_param(sig, "usize"), None);
        assert_eq!(find_param(sig, "self"), Some(8));
        // Generics with their own parentheses, nested commas.
        let sig = "map<F: Fn(i32) -> i32>(items: HashMap<K, V>, f: F)";
        assert_eq!(find_param(sig, "f"), Some(45));
        assert_eq!(find_param(sig, "V"), None);
        // Go groups names; Java puts the name last.
        assert_eq!(find_param("Sum(a, b int) int", "b"), Some(7));
        assert_eq!(find_param("Sum(a, b int) int", "a"), Some(4));
        assert_eq!(find_param("run(final String name)", "name"), Some(17));
        assert_eq!(find_param("f(x=3)", "x"), Some(2));
        assert_eq!(find_param("noparams", "x"), None);
    }
}
