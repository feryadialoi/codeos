//! `codeos edit move-symbol <file> <symbol> <to-file> [--dry-run]`: moves a function, type or
//! constant (with its doc comments and attributes) to another file and fixes what refers to it
//! (specs/move-symbol.md).
//!
//! - Go: the target must be in the same package, so no reference changes; the imports the
//!   moved code needs are added and the unused ones dropped by the server's organize imports.
//! - Rust: the target is a module of the same crate. A `mod` line is added when it is missing.
//!   References that name a path (`crate::a::helper`, a `use` line, an item of a `use` group)
//!   are rewritten on the syntax tree, and references with no path get the server's quick fix
//!   `Import ...` at each new error.
//!
//! The symbol is found like `codeos edit replace` does (`symedit::resolve`), and the command
//! ends with the diagnostics of every file it touched, with the errors left listed as not fixed.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use ropey::Rope;
use serde_json::{Value, json};
use tree_sitter::Node;

use crate::cli::{Sessions, full_path};
use crate::file::File;
use crate::lsp::{self, Pending};
use crate::query::{self, Output};
use crate::symedit::{self, Sym};
use crate::syntax::Language;

/// The most rounds of import fixes: each round fixes one error per file, then asks again.
const ROUNDS: usize = 8;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Lang {
    Go,
    Rust,
}

/// The files read and the new text of those that change; nothing is written before the plan
/// is complete, so a refusal leaves every file as it was.
#[derive(Default)]
struct Files {
    orig: HashMap<PathBuf, Option<String>>,
    new: HashMap<PathBuf, String>,
}

impl Files {
    fn read(&mut self, path: &Path) -> Option<String> {
        if let Some(t) = self.new.get(path) {
            return Some(t.clone());
        }
        self.orig.entry(path.to_path_buf()).or_insert_with(|| std::fs::read_to_string(path).ok()).clone()
    }

    fn set(&mut self, path: &Path, text: String) {
        self.new.insert(path.to_path_buf(), text);
    }

    /// Writes every changed file: new ones are created with their folders.
    fn write(&mut self) -> Result<(), String> {
        let mut list: Vec<(&PathBuf, &String)> = self.new.iter().collect();
        list.sort();
        for (path, text) in list {
            if path.exists() {
                symedit::write_atomic(path, text)?;
            } else {
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
                }
                std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))?;
            }
        }
        Ok(())
    }
}

/// One text replacement by byte range.
#[derive(Clone, Debug, PartialEq)]
struct Edit {
    start: usize,
    end: usize,
    text: String,
}

/// A change made besides the move, as printed under it.
struct Note {
    path: PathBuf,
    line: usize,
    what: String,
}

fn language_of(path: &Path) -> Result<Lang, String> {
    match Language::detect(path) {
        Some(Language::Go) => Ok(Lang::Go),
        Some(Language::Rust) => Ok(Lang::Rust),
        other => Err(format!(
            "move-symbol works for Rust and Go files; {} is {}, where references cannot be fixed reliably",
            path.display(),
            other.map_or("an unknown language".to_string(), |l| l.name().to_string())
        )),
    }
}

/// `to` as a full path; the file and its folders may not exist yet.
fn target_path(to: &str) -> Result<PathBuf, String> {
    let t = PathBuf::from(to);
    let t = if t.is_absolute() { t } else { std::env::current_dir().map_err(|e| e.to_string())?.join(t) };
    let name = t.file_name().ok_or_else(|| format!("{to}: not a file name"))?.to_os_string();
    let mut dir = t.parent().map(Path::to_path_buf).unwrap_or_default();
    // The nearest folder that exists is made canonical, the rest follows as written.
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while !dir.exists() {
        let Some(last) = dir.file_name().map(|n| n.to_os_string()) else { break };
        tail.push(last);
        dir = dir.parent().map(Path::to_path_buf).unwrap_or_default();
    }
    let mut full = std::fs::canonicalize(&dir).unwrap_or(dir);
    for part in tail.iter().rev() {
        full.push(part);
    }
    Ok(full.join(name))
}

fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    starts
}

/// Whether a line sits on top of a declaration as a doc comment or an attribute.
fn is_above(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("//") || t.starts_with("/*") || t.starts_with('*') || t.starts_with("#[") || t.starts_with('@')
}

/// The index in `lines` of the line with the declaration itself, below its comments.
fn code_line(lines: &[&str]) -> usize {
    lines.iter().position(|l| !is_above(l) && !l.trim().is_empty()).unwrap_or(0)
}

/// `text` without the byte range `sb..eb`, and without the blank line the cut would double.
fn cut(text: &str, sb: usize, eb: usize) -> String {
    let (head, tail) = (&text[..sb], &text[eb..]);
    let head_blank = head.is_empty() || head.ends_with("\n\n") || head.ends_with("\r\n\r\n");
    let tail_blank = tail.starts_with('\n') || tail.starts_with("\r\n");
    if tail.is_empty() && head_blank && !head.is_empty() {
        return head.trim_end_matches(['\n', '\r']).to_string() + "\n";
    }
    let tail = if head_blank && tail_blank { tail.strip_prefix("\r\n").or_else(|| tail.strip_prefix('\n')).unwrap_or(tail) } else { tail };
    format!("{head}{tail}")
}

/// `text` added to the end of `target`, after one blank line.
fn append(target: &str, moved: &str) -> String {
    let mut out = target.to_string();
    if !out.is_empty() {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        if !out.ends_with("\n\n") {
            out.push('\n');
        }
    }
    out.push_str(moved);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// `text` with the edits applied, last first. Edits that overlap an earlier one are dropped.
fn apply_edits(text: &str, edits: &[Edit]) -> (String, Vec<Edit>) {
    let mut sorted: Vec<Edit> = edits.to_vec();
    sorted.sort_by_key(|e| (e.start, e.end));
    let mut kept: Vec<Edit> = Vec::new();
    for e in sorted {
        if kept.last().is_none_or(|k| k.end <= e.start) && !kept.contains(&e) {
            kept.push(e);
        }
    }
    let mut out = text.to_string();
    for e in kept.iter().rev() {
        out.replace_range(e.start..e.end, &e.text);
    }
    (out, kept)
}

/// Where byte `pos` of the text before `edits` is after them.
fn shifted(pos: usize, edits: &[Edit]) -> usize {
    let delta: isize = edits.iter().filter(|e| e.end <= pos).map(|e| e.text.len() as isize - (e.end - e.start) as isize).sum();
    (pos as isize + delta).max(0) as usize
}

// ---- Rust modules ----------------------------------------------------------------------

/// A Cargo crate: its `src` folder and the file of its root module.
struct Crate {
    src: PathBuf,
    root: PathBuf,
}

fn crate_of(path: &Path) -> Result<Crate, String> {
    let mut dir = path.parent();
    while let Some(d) = dir {
        if d.join("Cargo.toml").is_file() && d.join("src").is_dir() {
            let src = d.join("src");
            let root = [src.join("lib.rs"), src.join("main.rs")].into_iter().find(|p| p.is_file()).ok_or_else(|| format!("{} has no src/lib.rs or src/main.rs", d.display()))?;
            return Ok(Crate { src, root });
        }
        dir = d.parent();
    }
    Err(format!("{}: not in a Cargo crate", path.display()))
}

/// The module a file is, as the names from the crate root: `src/a/b.rs` and `src/a/b/mod.rs`
/// are `["a", "b"]`, the root file is `[]`.
fn module_of(c: &Crate, file: &Path) -> Result<Vec<String>, String> {
    let rel = file.strip_prefix(&c.src).map_err(|_| format!("{} is outside {}", file.display(), c.src.display()))?;
    let mut parts: Vec<String> = rel.components().map(|p| p.as_os_str().to_string_lossy().into_owned()).collect();
    let last = parts.pop().unwrap_or_default();
    let stem = last.strip_suffix(".rs").ok_or_else(|| format!("{} is not a Rust file", file.display()))?.to_string();
    if parts.is_empty() && (stem == "lib" || stem == "main") {
        return Ok(Vec::new());
    }
    if parts.first().is_some_and(|p| p == "bin") {
        return Err(format!("{} is the root of another binary; give a module of the crate", file.display()));
    }
    if stem != "mod" {
        parts.push(stem);
    }
    if parts.is_empty() {
        return Err(format!("{} is not a module", file.display()));
    }
    if let Some(bad) = parts.iter().find(|p| !p.chars().all(|c| c.is_alphanumeric() || c == '_') || p.chars().next().is_none_or(|c| c.is_ascii_digit())) {
        return Err(format!("{bad:?} is not a module name"));
    }
    Ok(parts)
}

/// The file of module `m` that exists, as `src/a.rs` or `src/a/mod.rs`.
fn module_file(c: &Crate, m: &[String]) -> Option<PathBuf> {
    if m.is_empty() {
        return Some(c.root.clone());
    }
    let mut dir = c.src.clone();
    for p in &m[..m.len() - 1] {
        dir.push(p);
    }
    let last = m.last()?;
    [dir.join(format!("{last}.rs")), dir.join(last).join("mod.rs")].into_iter().find(|p| p.is_file())
}

/// Whether the module file's text declares `mod name;`.
fn declares_mod(text: &str, name: &str) -> bool {
    text.lines().any(|l| {
        let mut t = l.trim();
        if let Some(rest) = t.strip_prefix("pub") {
            t = match rest.trim_start().strip_prefix('(') {
                Some(r) => r.split_once(')').map_or(rest, |(_, after)| after).trim_start(),
                None => rest.trim_start(),
            };
        }
        t.strip_prefix("mod ").is_some_and(|r| r.trim_end().strip_suffix(';').is_some_and(|n| n.trim() == name))
    })
}

/// `text` with `mod name;` added after its last top-level `mod x;`, else after the inner
/// attributes and module docs at its top.
fn add_mod_decl(text: &str, name: &str, public: bool) -> (String, usize) {
    let decl = format!("{}mod {name};", if public { "pub " } else { "" });
    let lines: Vec<&str> = text.lines().collect();
    let is_mod_line = |l: &str| {
        let t = l.trim_end();
        (t.starts_with("mod ") || t.starts_with("pub mod ") || t.starts_with("pub(crate) mod ")) && t.ends_with(';')
    };
    let (at, blank_after) = match lines.iter().rposition(|l| is_mod_line(l)) {
        Some(i) => (i + 1, false),
        None => {
            let top = lines.iter().take_while(|l| l.starts_with("//!") || l.starts_with("#![")).count();
            (top, true)
        }
    };
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    out.insert(at, decl);
    if blank_after && lines.get(at).is_some_and(|l| !l.trim().is_empty()) {
        out.insert(at + 1, String::new());
    }
    let mut s = out.join("\n");
    s.push('\n');
    (s, at + 1)
}

/// The first word of a declaration line, after `pub`-less modifiers, when it is an item that
/// takes a visibility.
fn takes_visibility(line: &str) -> bool {
    let t = line.trim_start();
    if t.starts_with("pub") {
        return false;
    }
    t.split_whitespace()
        .find(|w| !matches!(*w, "async" | "unsafe" | "extern" | "default") && !w.starts_with('"'))
        .is_some_and(|w| matches!(w.split(['<', '(']).next().unwrap_or(w), "fn" | "struct" | "enum" | "trait" | "type" | "const" | "static" | "mod" | "union"))
}

/// The path text a reference to the moved symbol gets: `crate::util`, or the crate named at
/// the front of the old path when the reference is from another crate.
fn new_prefix(first: &str, c: &Crate, module: &[String]) -> String {
    let local = matches!(first, "crate" | "self" | "super") || c.src.join(format!("{first}.rs")).exists() || c.src.join(first).join("mod.rs").exists();
    let head = if local { "crate" } else { first };
    std::iter::once(head).chain(module.iter().map(String::as_str)).collect::<Vec<_>>().join("::")
}

fn leading_space(text: &str, at: usize) -> &str {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let line = &text[start..at];
    &line[..line.len() - line.trim_start().len()]
}

/// The edits that make the references at `offsets` (byte offsets of the moved symbol's name)
/// name `module`: a path is rewritten, an item of a `use` group moves to its own `use` line.
/// A reference with no path, or in a place not understood, is left for the server's fix.
fn rust_edits(text: &str, offsets: &[usize], c: &Crate, module: &[String]) -> Vec<Edit> {
    let Some(tree) = crate::syntax::parse(Language::Rust, text.as_bytes()) else { return Vec::new() };
    let mut out = Vec::new();
    for &at in offsets {
        let Some(node) = tree.root_node().descendant_for_byte_range(at, at + 1) else { continue };
        let Some(parent) = node.parent() else { continue };
        match parent.kind() {
            "scoped_identifier" | "scoped_type_identifier" if parent.child_by_field_name("name").is_some_and(|n| n.id() == node.id()) => {
                if parent.parent().is_some_and(|g| g.kind() == "use_list") {
                    continue;
                }
                let Some(path) = parent.child_by_field_name("path") else { continue };
                let first = text[path.byte_range()].split("::").next().unwrap_or("").trim();
                out.push(Edit { start: path.start_byte(), end: path.end_byte(), text: new_prefix(first, c, module) });
            }
            "use_list" => out.extend(group_edit(text, parent, node, c, module)),
            "use_as_clause" if parent.parent().is_some_and(|l| l.kind() == "use_list") && parent.parent().is_some() => {
                if let Some(list) = parent.parent() {
                    out.extend(group_edit(text, list, parent, c, module));
                }
            }
            _ => {}
        }
    }
    out
}

/// `use a::{x, item};` becomes `use a::x;` and `use <module>::item;` on the next line.
fn group_edit(text: &str, list: Node, item: Node, c: &Crate, module: &[String]) -> Option<Edit> {
    let scoped = list.parent().filter(|n| n.kind() == "scoped_use_list")?;
    let decl = scoped.parent().filter(|n| n.kind() == "use_declaration")?;
    let path = scoped.child_by_field_name("path")?;
    let mut cur = list.walk();
    let items: Vec<Node> = list.named_children(&mut cur).collect();
    if items.iter().any(|n| n.kind().contains("comment")) {
        return None;
    }
    let old_path = &text[path.byte_range()];
    let first = old_path.split("::").next().unwrap_or("").trim();
    let moved = &text[item.byte_range()];
    let rest: Vec<&str> = items.iter().filter(|n| n.id() != item.id()).map(|n| &text[n.byte_range()]).collect();
    let mut dcur = decl.walk();
    let vis = decl.children(&mut dcur).find(|n| n.kind() == "visibility_modifier").map(|n| format!("{} ", &text[n.byte_range()])).unwrap_or_default();
    let mut lines = Vec::new();
    match rest.as_slice() {
        [] => {}
        [one] if *one != "self" => lines.push(format!("{vis}use {old_path}::{one};")),
        many => lines.push(format!("{vis}use {old_path}::{{{}}};", many.join(", "))),
    }
    lines.push(format!("{vis}use {}::{moved};", new_prefix(first, c, module)));
    let indent = leading_space(text, decl.start_byte());
    Some(Edit { start: decl.start_byte(), end: decl.end_byte(), text: lines.join(&format!("\n{indent}")) })
}

// ---- the language server ---------------------------------------------------------------

/// The code actions the server offers for `range` of `path`, of one kind.
fn code_actions(sessions: &mut Sessions, path: &Path, range: Value, diagnostics: Vec<Value>, only: &str) -> Result<Vec<Value>, String> {
    let session = sessions.for_path(path)?;
    session.doc(path)?;
    let uri = lsp::path_to_uri(path);
    let result = session.ask(
        "textDocument/codeAction",
        |_| json!({ "textDocument": { "uri": uri }, "range": range, "context": { "diagnostics": diagnostics, "only": [only] } }),
        || Pending::CodeActions,
    )?;
    Ok(result.as_array().cloned().unwrap_or_default().into_iter().filter(|a| a["disabled"].is_null()).collect())
}

/// Applies a code action's edit to the files on disk; the files it changed.
fn apply_action(sessions: &mut Sessions, via: &Path, action: &Value) -> Result<Vec<(PathBuf, usize)>, String> {
    let session = sessions.for_path(via)?;
    let mut action = action.clone();
    if action["edit"].is_null() && !action["data"].is_null() {
        let a = action.clone();
        action = session.ask("codeAction/resolve", |_| a.clone(), || Pending::Resolve)?;
    }
    if action["edit"].is_null() {
        return Err("the server's action has no edit".into());
    }
    let utf8 = session.utf8();
    let mut done = Vec::new();
    for (path, list) in lsp::workspace_edits(&action["edit"]) {
        if list.is_empty() {
            continue;
        }
        let mut f = File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        lsp::apply_edits(&mut f.text, &list, utf8);
        f.changed();
        f.save().map_err(|e| format!("{}: {e}", path.display()))?;
        let line = list[0].start["line"].as_u64().unwrap_or(0) as usize + 1;
        done.push((path, line));
    }
    Ok(done)
}

/// Go: adds the imports the moved code needs and drops the ones nothing uses any more.
fn organize_imports(sessions: &mut Sessions, path: &Path) -> Result<(), String> {
    let (text, utf8) = {
        let session = sessions.for_path(path)?;
        (session.doc(path)?, session.utf8())
    };
    let range = json!({ "start": { "line": 0, "character": 0 }, "end": lsp::to_position(&text, text.len_chars(), utf8) });
    let actions = code_actions(sessions, path, range, Vec::new(), "source.organizeImports")?;
    if let Some(action) = actions.iter().find(|a| a["kind"].as_str().is_some_and(|k| k.starts_with("source.organizeImports"))) {
        apply_action(sessions, path, action)?;
    }
    Ok(())
}

/// The import quick fix to take for an error: the only one, or the one that names the moved
/// symbol's new path.
fn choose_import<'a>(actions: &'a [Value], new_path: &str) -> Option<&'a Value> {
    let imports: Vec<&Value> = actions.iter().filter(|a| a["title"].as_str().is_some_and(|t| t.starts_with("Import "))).collect();
    match imports.as_slice() {
        [one] => Some(one),
        many => many.iter().copied().find(|a| a["title"].as_str().is_some_and(|t| t.contains(new_path))),
    }
}

/// Fixes the missing imports the move left, one error per file per round, until no error can
/// be fixed; each fix as a note.
fn fix_imports(sessions: &mut Sessions, files: &[PathBuf], new_path: &str) -> Result<Vec<Note>, String> {
    let mut notes = Vec::new();
    let mut tried: HashSet<String> = HashSet::new();
    let names: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
    for _ in 0..ROUNDS {
        let (found, _) = query::collect_diagnostics(sessions, &names)?;
        let mut fixed: HashSet<PathBuf> = HashSet::new();
        for f in found.iter().filter(|f| f.severity == "error") {
            let key = format!("{}:{}:{}:{}", f.file.display(), f.place.line, f.place.column, f.message);
            if fixed.contains(&f.file) || !tried.insert(key) {
                continue;
            }
            let actions = code_actions(sessions, &f.file, f.raw["range"].clone(), vec![f.raw.clone()], "quickfix")?;
            let Some(action) = choose_import(&actions, new_path) else { continue };
            let title = action["title"].as_str().unwrap_or("").to_string();
            for (path, line) in apply_action(sessions, &f.file, action)? {
                fixed.insert(path.clone());
                notes.push(Note { path, line, what: title.clone() });
            }
            fixed.insert(f.file.clone());
        }
        if fixed.is_empty() {
            break;
        }
    }
    Ok(notes)
}

/// The places that refer to the symbol: file and byte offset of the name, from the server.
fn references(sessions: &mut Sessions, files: &mut Files, source: &Path, rope: &Rope, sym: &Sym) -> Result<Vec<(PathBuf, usize)>, String> {
    let session = sessions.for_path(source)?;
    session.doc(source)?;
    let uri = lsp::path_to_uri(source);
    let utf8 = session.utf8();
    // Servers differ on whether the selection is the name, so the name is found in the text.
    let name_at = symedit::signature_start(rope, sym, lsp::from_position(rope, &sym.end_pos, utf8));
    let position = lsp::to_position(rope, name_at, utf8);
    let result = session.ask(
        "textDocument/references",
        |_| json!({ "textDocument": { "uri": uri }, "position": position, "context": { "includeDeclaration": false } }),
        || Pending::References,
    )?;
    let mut out = Vec::new();
    for loc in result.as_array().into_iter().flatten() {
        let Some(path) = loc["uri"].as_str().and_then(lsp::uri_to_path) else { continue };
        let Some(text) = files.read(&path) else { continue };
        let rope = Rope::from_str(&text);
        let at = lsp::from_position(&rope, &loc["range"]["start"], utf8);
        out.push((path, rope.char_to_byte(at)));
    }
    out.sort();
    out.dedup();
    Ok(out)
}

// ---- the command -----------------------------------------------------------------------

/// `codeos edit move-symbol <file> <symbol> <to-file> [--dry-run]`.
pub fn query(sessions: &mut Sessions, positional: &[String], dry_run: bool) -> Result<Output, String> {
    let [file, symbol, to] = positional else {
        return Err(format!("give <file> <symbol> <to-file>\n\n{}", symedit::USAGE));
    };
    let source = full_path(file)?;
    let lang = language_of(&source)?;
    let target = target_path(to)?;
    if target == source {
        return Err(format!("{to} is the file the symbol is in; give another file"));
    }
    if target.extension() != source.extension() {
        return Err(format!("{to} must be a {} file like {file}", source.extension().map_or(String::new(), |e| e.to_string_lossy().into_owned())));
    }
    if target.is_dir() {
        return Err(format!("{to} is a folder; give a file"));
    }

    let (rope, syms) = symedit::symbols_of(sessions, &source)?;
    let shown = sessions.for_path(&source)?.shows(&source);
    let sym = symedit::resolve(&syms, symbol, &shown)?.clone();
    if let Some(holder) = sym.path.last() {
        return Err(format!("{} is inside {holder}; move-symbol moves top-level items, not methods or fields", sym.full()));
    }
    let root = sessions.for_path(&source)?.root.clone();
    let rel = |p: &Path| p.strip_prefix(&root).unwrap_or(p).display().to_string();

    let mut files = Files::default();
    let src = rope.to_string();
    let (first, last) = symedit::span(&src, &sym, false);
    let starts = line_starts(&src);
    let (sb, eb) = (starts[first], starts.get(last + 1).copied().unwrap_or(src.len()));
    let mut moved = src[sb..eb].to_string();
    let original = moved.clone();
    let lines: Vec<&str> = original.lines().collect();
    let code = code_line(&lines);
    let mut notes: Vec<Note> = Vec::new();
    let mut touched: Vec<PathBuf> = vec![source.clone(), target.clone()];
    let mut new_path = String::new();
    let mut ref_edits: HashMap<PathBuf, Vec<Edit>> = HashMap::new();

    match lang {
        Lang::Go => {
            if target.parent() != source.parent() {
                return Err(format!("{to} is in another folder, so another Go package; move-symbol keeps a Go symbol in its package"));
            }
            let trimmed = lines.get(code).map_or("", |l| l.trim_start());
            let keyword = ["func ", "func(", "type ", "const ", "var "].iter().any(|k| trimmed.starts_with(k));
            if !keyword {
                // A member of a const, var or type group: it needs its own keyword.
                let word = match sym.kind {
                    "constant" => "const",
                    "variable" => "var",
                    _ => "type",
                };
                if word == "const" && (!trimmed.contains('=') || trimmed.contains("iota")) {
                    return Err(format!("{} is a constant whose value depends on iota or on the line above; move the whole group by hand", sym.full()));
                }
                let nl = if moved.contains("\r\n") { "\r\n" } else { "\n" };
                let body = symedit::reindent(&moved, "", nl);
                let mut out: Vec<String> = body.lines().map(String::from).collect();
                let at = code_line(&out.iter().map(String::as_str).collect::<Vec<_>>());
                out[at] = format!("{word} {}", out[at]);
                moved = out.join(nl) + nl;
            }
            let existing = files.read(&target);
            let base = match existing {
                Some(t) => t,
                None => {
                    let package = src.lines().find(|l| l.starts_with("package ")).ok_or_else(|| format!("{shown} has no package clause"))?;
                    format!("{package}\n")
                }
            };
            files.set(&target, append(&base, &moved));
            files.set(&source, cut(&src, sb, eb));
        }
        Lang::Rust => {
            let c = crate_of(&source)?;
            let ct = crate_of(&target)?;
            if c.src != ct.src {
                return Err(format!("{to} is in another crate; move-symbol moves within one crate"));
            }
            let from_module = module_of(&c, &source)?;
            let module = module_of(&c, &target)?;
            if module == from_module {
                return Err(format!("{to} is the same module as {file}"));
            }
            let refs = references(sessions, &mut files, &source, &rope, &sym)?;
            let outside = |p: &PathBuf, at: usize| !(*p == source && at >= sb && at < eb);
            let used_outside = refs.iter().any(|(p, at)| outside(p, *at));
            // A private item used from elsewhere becomes visible to the crate.
            if used_outside && lines.get(code).is_some_and(|l| takes_visibility(l)) {
                let l = lines[code];
                let at = l.len() - l.trim_start().len();
                let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
                out[code] = format!("{}pub(crate) {}", &l[..at], &l[at..]);
                let nl = if moved.contains("\r\n") { "\r\n" } else { "\n" };
                moved = out.join(nl) + nl;
                notes.push(Note { path: target.clone(), line: 0, what: format!("made {} pub(crate), since it is used outside its new module", sym.name) });
            }
            // Paths and `use` lines.
            let mut by_file: HashMap<PathBuf, Vec<usize>> = HashMap::new();
            for (p, at) in &refs {
                if outside(p, *at) {
                    by_file.entry(p.clone()).or_default().push(*at);
                }
            }
            for (p, offsets) in &by_file {
                let text = files.read(p).unwrap_or_default();
                let edits = rust_edits(&text, offsets, &c, &module);
                let (after, kept) = apply_edits(&text, &edits);
                for e in &kept {
                    let line = text[..e.start].matches('\n').count() + 1;
                    // A `use` group is rewritten whole; a path is shown in its line.
                    let shown = if e.text.contains("use ") {
                        e.text.split_whitespace().collect::<Vec<_>>().join(" ")
                    } else {
                        let at = shifted(e.start, &kept);
                        let from = after[..at].rfind('\n').map_or(0, |i| i + 1);
                        let to = after[at..].find('\n').map_or(after.len(), |i| at + i);
                        after[from..to].trim().to_string()
                    };
                    notes.push(Note { path: p.clone(), line, what: format!("now `{shown}`") });
                }
                if !edits.is_empty() {
                    ref_edits.insert(p.clone(), edits);
                }
                touched.push(p.clone());
            }
            new_path = std::iter::once("crate").chain(module.iter().map(String::as_str)).chain(std::iter::once(sym.name.as_str())).collect::<Vec<_>>().join("::");
            // The source text: path edits first (outside the symbol), then the cut.
            let edits = ref_edits.remove(&source).unwrap_or_default();
            let (edited, kept) = apply_edits(&src, &edits);
            let (nsb, neb) = (shifted(sb, &kept), shifted(eb, &kept));
            let after = cut(&edited, nsb, neb);
            files.set(&source, after);
            for (p, list) in ref_edits.drain() {
                let text = files.read(&p).unwrap_or_default();
                files.set(&p, apply_edits(&text, &list).0);
            }
            let base = files.read(&target).unwrap_or_default();
            files.set(&target, append(&base, &moved));
            // The module's file, and its `mod` line, on the text as it ends up.
            if !module.is_empty() {
                let parent = &module[..module.len() - 1];
                let parent_file = module_file(&c, parent).ok_or_else(|| format!("the module {} has no file; create it first", parent.join("::")))?;
                let name = module.last().cloned().unwrap_or_default();
                let public = c.root.file_name().is_some_and(|n| n == "lib.rs") && parent.is_empty() && lines.get(code).is_some_and(|l| l.trim_start().starts_with("pub "));
                touched.push(parent_file.clone());
                let ptext = files.read(&parent_file).unwrap_or_default();
                if !target.exists() || !declares_mod(&ptext, &name) {
                    let (with, line) = add_mod_decl(&ptext, &name, public);
                    files.set(&parent_file, with);
                    notes.push(Note { path: parent_file.clone(), line, what: format!("added `{}mod {name};`", if public { "pub " } else { "" }) });
                }
            }
        }
    }

    let kind = sym.kind;
    let head = format!("{shown}:{}-{}  {} {} {} {}\n", first + 1, last + 1, if dry_run { "would move" } else { "moved" }, kind, sym.full(), format_args!("to {}", rel(&target)));
    if dry_run {
        let mut text = head;
        for n in &notes {
            text.push_str(&format!("  would change {}{}: {}\n", rel(&n.path), if n.line > 0 { format!(":{}", n.line) } else { String::new() }, n.what));
        }
        text.push_str("  imports the server can add are only known after the move\n");
        return Ok(Output { text, json: json!({ "op": "would move", "symbol": sym.full(), "kind": kind, "from": shown, "to": rel(&target), "first": first + 1, "last": last + 1, "changes": notes_json(&notes, &rel) }) });
    }

    files.write()?;
    // The servers see the new files and the changed ones, then fix what is left.
    touched.sort();
    touched.dedup();
    touched.retain(|p| p.is_file());
    let mut all_notes = notes;
    match lang {
        Lang::Go => {
            for p in [&source, &target] {
                organize_imports(sessions, p)?;
            }
        }
        Lang::Rust => all_notes.extend(fix_imports(sessions, &touched, &new_path)?),
    }
    let names: Vec<String> = touched.iter().map(|p| p.display().to_string()).collect();
    let diag = query::diagnostics(sessions, &names)?;
    let mut text = head;
    for n in &all_notes {
        text.push_str(&format!("  {}{}  {}\n", rel(&n.path), if n.line > 0 { format!(":{}", n.line) } else { String::new() }, n.what));
    }
    let unfixed: Vec<Value> = diag.json["diagnostics"].as_array().into_iter().flatten().filter(|d| d["severity"] == "error").cloned().collect();
    if unfixed.is_empty() {
        text.push_str(&symedit::diagnostics_text(&diag));
    } else {
        text.push_str(&format!("Not fixed: {} errors, so the references there are still broken\n", unfixed.len()));
        for d in &unfixed {
            text.push_str(&format!("  {}:{}:{}  {}\n", d["path"].as_str().unwrap_or(""), d["line"], d["column"], d["message"].as_str().unwrap_or("").lines().next().unwrap_or("")));
        }
        let warnings = diag.json["warnings"].as_u64().unwrap_or(0);
        if warnings > 0 {
            text.push_str(&format!("and {warnings} warnings\n"));
        }
    }
    Ok(Output {
        text,
        json: json!({
            "op": "moved", "symbol": sym.full(), "kind": kind, "from": shown, "to": rel(&target), "first": first + 1, "last": last + 1,
            "changes": notes_json(&all_notes, &rel), "unfixed": unfixed,
            "errors": diag.json["errors"], "warnings": diag.json["warnings"], "diagnostics": diag.json["diagnostics"],
        }),
    })
}

fn notes_json(notes: &[Note], rel: &dyn Fn(&Path) -> String) -> Value {
    json!(notes.iter().map(|n| json!({ "path": rel(&n.path), "line": n.line, "what": n.what })).collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn krate() -> Crate {
        Crate { src: PathBuf::from("/nonexistent/src"), root: PathBuf::from("/nonexistent/src/lib.rs") }
    }

    #[test]
    fn a_cut_leaves_one_blank_line() {
        let t = "a\n\nSYM\n\nb\n";
        let (sb, eb) = (3, 7);
        assert_eq!(cut(t, sb, eb), "a\n\nb\n");
        assert_eq!(cut("a\n\nSYM\n", 3, 7), "a\n");
        assert_eq!(cut("SYM\n\nb\n", 0, 4), "b\n");
        assert_eq!(cut("a\nSYM\nb\n", 2, 6), "a\nb\n");
    }

    #[test]
    fn text_is_appended_after_a_blank_line() {
        assert_eq!(append("package x\n", "func f() {}\n"), "package x\n\nfunc f() {}\n");
        assert_eq!(append("", "fn f() {}"), "fn f() {}\n");
        assert_eq!(append("a\n\n", "b\n"), "a\n\nb\n");
    }

    #[test]
    fn modules_come_from_file_paths() {
        let c = krate();
        assert_eq!(module_of(&c, Path::new("/nonexistent/src/lib.rs")).unwrap(), Vec::<String>::new());
        assert_eq!(module_of(&c, Path::new("/nonexistent/src/a/b.rs")).unwrap(), ["a", "b"]);
        assert_eq!(module_of(&c, Path::new("/nonexistent/src/a/mod.rs")).unwrap(), ["a"]);
        assert!(module_of(&c, Path::new("/nonexistent/src/bin/x.rs")).is_err());
        assert!(module_of(&c, Path::new("/elsewhere/a.rs")).is_err());
    }

    #[test]
    fn mod_lines_are_found_and_added() {
        assert!(declares_mod("mod a;\npub mod util;\n", "util"));
        assert!(declares_mod("pub(crate) mod util;\n", "util"));
        assert!(!declares_mod("mod utility;\n", "util"));
        assert_eq!(add_mod_decl("mod a;\n\nfn f() {}\n", "util", false).0, "mod a;\nmod util;\n\nfn f() {}\n");
        assert_eq!(add_mod_decl("//! docs\nfn f() {}\n", "util", true).0, "//! docs\npub mod util;\n\nfn f() {}\n");
    }

    #[test]
    fn only_items_that_take_a_visibility_get_one() {
        assert!(takes_visibility("fn helper() {}"));
        assert!(takes_visibility("    async fn helper() {}"));
        assert!(takes_visibility("const MAX: u32 = 1;"));
        assert!(takes_visibility("unsafe extern \"C\" fn f() {}"));
        assert!(!takes_visibility("pub fn helper() {}"));
        assert!(!takes_visibility("impl Foo {"));
        assert!(!takes_visibility("macro_rules! m {"));
    }

    #[test]
    fn paths_and_use_lines_name_the_new_module() {
        let c = krate();
        let module = vec!["c".to_string()];
        let text = "use crate::a::helper;\nuse crate::a::{helper as h, other};\nfn f() { crate::a::helper(); super::a::helper(); }\n";
        let at = |s: &str, n: usize| text.match_indices(s).nth(n).unwrap().0;
        let offsets = [at("helper", 0), at("helper", 1), at("helper", 2), at("helper", 3)];
        let edits = rust_edits(text, &offsets, &c, &module);
        let (out, _) = apply_edits(text, &edits);
        assert_eq!(out, "use crate::c::helper;\nuse crate::a::other;\nuse crate::c::helper as h;\nfn f() { crate::c::helper(); crate::c::helper(); }\n");
        // A path from another crate keeps its first name; one that names a module of this crate does not.
        assert_eq!(new_prefix("other_crate", &c, &module), "other_crate::c");
        assert_eq!(new_prefix("super", &c, &module), "crate::c");
    }
}
