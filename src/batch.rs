//! `codeos edit files` and the MCP tool `edit_files`: a list of edits over one or more files,
//! applied all or none (specs/batch-edits.md).
//!
//! Every file is read once and every edit is applied in memory, in order. Only when all of
//! them apply, the files are read again (a file that changed in between fails the call),
//! written as temporary files next to the originals, and renamed over them; a failing rename
//! puts the files back. The edit forms are `{file, old, new, count?, regex?}`,
//! `{file, from, to, new}`, `{file, symbol, new}`, `{file, create}` and `{file, append}`.

use std::collections::{HashMap, HashSet};
use std::io::{IsTerminal, Read, Write};
use std::path::{Component, Path, PathBuf};

use regex::Regex;
use serde_json::{Value, json};
use similar::{ChangeTag, TextDiff};

use crate::cli::Sessions;
use crate::query::{self, Output};
use crate::symedit::{self, Op};

pub const USAGE: &str = "\
Usage:
  codeos edit files [--dry-run] [--check] [--json] [--allow-outside] [--edits-file F]   (JSON on stdin)

Applies a list of edits over one or more files, all or none: when one edit fails nothing is
written. The JSON is {\"edits\": [...]} or the list itself. An edit is one of:
  {\"file\", \"old\", \"new\", \"count\"?, \"regex\"?}  replace exact text; count is how many times old must
                                            occur (default 1, or \"all\"); regex: new may use $1
  {\"file\", \"from\", \"to\", \"new\"}            replace from the start of from (once) to the end of the
                                            first to after it; put the markers in new to keep them
  {\"file\", \"symbol\", \"new\"}                 replace a symbol (a name path, as in codeos edit replace)
  {\"file\", \"create\"}                        a new file with that text
  {\"file\", \"append\"}                        add text to the end of the file
Later edits see the result of earlier ones. A missing or ambiguous old fails the call and
names the edit, with the nearest text. --dry-run prints the diff and writes nothing; --check
adds the diagnostics of the changed files. Paths stay inside the project folder, unless
--allow-outside. Line endings, permissions and symlinks are kept.";

/// The most diff lines and bytes printed, and the longest printed line; --json has all of it.
const DIFF_LINES: usize = 120;
const DIFF_BYTES: usize = 6000;
const LINE_CHARS: usize = 200;
/// The most lines named for a match that is too common.
const SHOWN_MATCHES: usize = 5;
/// Biggest file `read_file` returns.
const MAX_READ: u64 = 4 * 1024 * 1024;
const MAX_LISTED: usize = 2000;

#[derive(Debug, Clone, PartialEq)]
enum Count {
    Exactly(usize),
    All,
}

#[derive(Debug, Clone)]
enum Kind {
    Replace { old: String, new: String, count: Count, regex: bool },
    Range { from: String, to: String, new: String },
    Symbol { symbol: String, new: String },
    Create(String),
    Append(String),
}

#[derive(Debug, Clone)]
struct Edit {
    /// Its place in the request, from 1; a list of files makes one edit for each, with this number.
    index: usize,
    file: String,
    kind: Kind,
}

impl Kind {
    fn name(&self) -> &'static str {
        match self {
            Kind::Replace { regex: true, .. } => "regex",
            Kind::Replace { .. } => "replace",
            Kind::Range { .. } => "range",
            Kind::Symbol { .. } => "symbol",
            Kind::Create(_) => "create",
            Kind::Append(_) => "append",
        }
    }
}

pub struct Request {
    edits: Vec<Edit>,
    /// How many edits the request lists (a list of files in one edit counts once).
    listed: usize,
    pub dry_run: bool,
    pub check: bool,
    pub allow_outside: bool,
}

/// Where relative paths start and which folder the edits must stay in.
pub struct Place {
    pub cwd: PathBuf,
    pub root: PathBuf,
}

impl Place {
    /// The working folder, and the nearest folder with `.git` at or above it (else itself).
    pub fn here() -> Place {
        #[cfg(test)]
        if let Some((cwd, root)) = AT.with(|a| a.borrow().clone()) {
            return Place { cwd, root };
        }
        let cwd = std::fs::canonicalize(std::env::current_dir().unwrap_or_default()).unwrap_or_default();
        let root = cwd.ancestors().find(|d| d.join(".git").exists()).unwrap_or(&cwd).to_path_buf();
        Place { cwd, root }
    }
}

#[cfg(test)]
thread_local! {
    /// The project the tools of this test thread work in, instead of the working folder.
    static AT: std::cell::RefCell<Option<(PathBuf, PathBuf)>> = const { std::cell::RefCell::new(None) };
}

/// For tests: the tools of this thread work in the project at `root`.
#[cfg(test)]
pub(crate) fn pin(root: &Path) {
    AT.with(|a| *a.borrow_mut() = Some((root.to_path_buf(), root.to_path_buf())));
}

const KEYS: [&str; 10] = ["file", "old", "new", "count", "regex", "from", "to", "symbol", "create", "append"];

/// The request in a tool call's arguments.
pub fn parse(args: &Value) -> Result<Request, String> {
    let list = match args {
        Value::Array(_) => args,
        _ => &args["edits"],
    };
    let Some(items) = list.as_array().filter(|l| !l.is_empty()) else {
        return Err("edits is required: a list of at least one edit".into());
    };
    let flag = |k: &str| args.get(k).and_then(Value::as_bool).unwrap_or(false);
    let mut edits = Vec::new();
    for (i, item) in items.iter().enumerate() {
        edits.extend(parse_edit(item, i + 1).map_err(|e| format!("edit {}: {e}", i + 1))?);
    }
    Ok(Request { edits, listed: items.len(), dry_run: flag("dry_run"), check: flag("check"), allow_outside: flag("allow_outside") })
}

/// One edit of the request: several when `file` is a list.
fn parse_edit(item: &Value, index: usize) -> Result<Vec<Edit>, String> {
    let map = item.as_object().ok_or("an edit is an object such as {file, old, new}")?;
    if let Some(k) = map.keys().find(|k| !KEYS.contains(&k.as_str())) {
        return Err(format!("unknown key {k:?}; the keys are {}", KEYS.join(", ")));
    }
    let text = |k: &str| -> Result<Option<String>, String> {
        match map.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(format!("{k} must be a string")),
        }
    };
    let files: Vec<String> = match map.get("file") {
        Some(Value::String(f)) if !f.is_empty() => vec![f.clone()],
        Some(Value::Array(list)) if !list.is_empty() => list.iter().map(|f| f.as_str().filter(|f| !f.is_empty()).map(String::from).ok_or("file lists hold file names")).collect::<Result<_, _>>()?,
        _ => return Err("file is required: a path, or a list of paths for the same edit".into()),
    };
    let (old, from, symbol, create, append) = (text("old")?, text("from")?, text("symbol")?, text("create")?, text("append")?);
    let given = [old.is_some(), from.is_some(), symbol.is_some(), create.is_some(), append.is_some()].iter().filter(|g| **g).count();
    if given != 1 {
        return Err("give exactly one of old, from, symbol, create and append".into());
    }
    let need_new = |what: &str| text("new")?.ok_or_else(|| format!("new is required with {what}"));
    let kind = if let Some(old) = old {
        if old.is_empty() {
            return Err("old is empty; use append to add text to a file".into());
        }
        let count = match map.get("count") {
            None | Some(Value::Null) => Count::Exactly(1),
            Some(Value::String(s)) if s == "all" => Count::All,
            Some(v) => match v.as_u64().filter(|n| *n >= 1) {
                Some(n) => Count::Exactly(n as usize),
                None => return Err("count is a number from 1, or \"all\"".into()),
            },
        };
        Kind::Replace { old, new: need_new("old")?, count, regex: map.get("regex").and_then(Value::as_bool).unwrap_or(false) }
    } else if let Some(from) = from {
        let to = text("to")?.ok_or("to is required with from")?;
        if from.is_empty() || to.is_empty() {
            return Err("from and to must not be empty".into());
        }
        Kind::Range { from, to, new: need_new("from")? }
    } else if let Some(symbol) = symbol {
        let new = need_new("symbol")?;
        if new.trim().is_empty() {
            return Err("new is empty; a symbol edit needs its new text".into());
        }
        Kind::Symbol { symbol, new }
    } else if let Some(c) = create {
        Kind::Create(c)
    } else {
        Kind::Append(append.unwrap_or_default())
    };
    if !matches!(kind, Kind::Replace { .. }) && (map.contains_key("count") || map.contains_key("regex")) {
        return Err("count and regex go with old".into());
    }
    if matches!(kind, Kind::Create(_) | Kind::Append(_)) && map.contains_key("new") {
        return Err("create and append carry their text themselves; new is not used".into());
    }
    if !matches!(kind, Kind::Range { .. }) && map.contains_key("to") {
        return Err("to goes with from".into());
    }
    if files.len() > 1 && matches!(kind, Kind::Create(_) | Kind::Symbol { .. }) {
        return Err("a list of files goes with old, from and append, not create or symbol".into());
    }
    Ok(files.into_iter().map(|file| Edit { index, file, kind: kind.clone() }).collect())
}

/// One file as the batch sees it.
struct Doc {
    path: PathBuf,
    shown: String,
    /// The bytes read from disk; None for a file the batch creates.
    orig: Option<Vec<u8>>,
    /// The text with `\n` ends, as read and as now.
    before: String,
    text: String,
    /// The file uses `\r\n` throughout.
    crlf: bool,
    /// An edit changed `text`.
    touched: bool,
    notes: Vec<Note>,
}

struct Note {
    index: usize,
    kind: &'static str,
    replacements: usize,
    lines: Vec<usize>,
}

impl Doc {
    fn created(&self) -> bool {
        self.orig.is_none()
    }

    /// `s` as this file spells line ends.
    fn spell(&self, s: &str) -> String {
        if self.crlf { s.replace("\r\n", "\n") } else { s.to_string() }
    }

    /// The bytes to write.
    fn bytes(&self) -> Vec<u8> {
        if self.crlf { self.text.replace('\n', "\r\n").into_bytes() } else { self.text.clone().into_bytes() }
    }
}

/// The resolved path of `file`: symlinks followed, inside the project unless `outside`.
fn resolve(place: &Place, file: &str, outside: bool) -> Result<PathBuf, String> {
    let given = Path::new(file);
    let joined = if given.is_absolute() { given.to_path_buf() } else { place.cwd.join(given) };
    let full = match std::fs::canonicalize(&joined) {
        Ok(p) => p,
        Err(_) => {
            // A file to create: its deepest folder that exists, then the names below it.
            let mut rest: Vec<std::ffi::OsString> = Vec::new();
            let mut base = joined.as_path();
            loop {
                match base.file_name() {
                    Some(n) => rest.push(n.to_os_string()),
                    None => return Err(format!("{file}: not a path")),
                }
                base = base.parent().ok_or_else(|| format!("{file}: not a path"))?;
                if let Ok(real) = std::fs::canonicalize(base) {
                    let mut out = real;
                    for n in rest.iter().rev() {
                        if Path::new(n).components().any(|c| !matches!(c, Component::Normal(_))) {
                            return Err(format!("{file}: not a path"));
                        }
                        out.push(n);
                    }
                    break out;
                }
            }
        }
    };
    if full.is_dir() {
        return Err(format!("{file}: is a folder"));
    }
    if !outside && !full.starts_with(&place.root) {
        return Err(format!("{file}: outside the project folder {}; edits stay inside it (allow_outside: true lifts that for the CLI and MCP)", place.root.display()));
    }
    Ok(full)
}

fn shown(place: &Place, path: &Path) -> String {
    path.strip_prefix(&place.root).unwrap_or(path).display().to_string()
}

fn line_of(text: &str, at: usize) -> usize {
    1 + text.as_bytes()[..at].iter().filter(|b| **b == b'\n').count()
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What to show when `old` is not in `text`: lines that match when whitespace is ignored, else
/// the lines most like it.
fn nearest(text: &str, old: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let want: Vec<&str> = old.lines().take(20).collect();
    let k = want.len().max(1);
    let window = |s: usize| lines[s..(s + k).min(lines.len())].to_vec();
    let show = |s: usize| {
        window(s).iter().take(8).enumerate().map(|(i, l)| format!("    {:>5}  {l}", s + i + 1)).collect::<Vec<_>>().join("\n")
    };
    let wanted = squash(&want.join("\n"));
    if !wanted.is_empty() {
        for s in 0..lines.len() {
            let w = window(s);
            if squash(&w.join("\n")) == wanted || (k == 1 && squash(w[0]).contains(&wanted)) {
                return format!("It matches when whitespace is ignored, at line {}:\n{}", s + 1, show(s));
            }
        }
    }
    // How much of `old` (as three-character pieces) a window of lines holds.
    let grams = |s: &str| {
        let c: Vec<char> = s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase().chars().collect();
        c.windows(3).map(|w| w.iter().collect::<String>()).collect::<HashSet<String>>()
    };
    let target = grams(&want.join(" "));
    let mut best = (0.0f64, 0usize);
    for s in 0..lines.len() {
        let w = grams(&window(s).join(" "));
        if target.is_empty() || w.is_empty() {
            continue;
        }
        let both = target.intersection(&w).count() as f64;
        // Containment first, the share of the window that is `old` breaks ties.
        let score = both / target.len() as f64 + both / (w.len() as f64) * 0.01;
        if score > best.0 {
            best = (score, s);
        }
    }
    if best.0 >= 0.6 {
        format!("Nearest text, line {}:\n{}", best.1 + 1, show(best.1))
    } else {
        "No text like it in the file.".to_string()
    }
}

fn line_list(lines: &[usize]) -> String {
    let mut distinct = lines.to_vec();
    distinct.dedup();
    let shown: Vec<String> = distinct.iter().take(SHOWN_MATCHES).map(|l| l.to_string()).collect();
    let more = distinct.len().saturating_sub(SHOWN_MATCHES);
    format!("line{} {}{}", if distinct.len() == 1 { "" } else { "s" }, shown.join(", "), if more > 0 { format!(" and {more} more") } else { String::new() })
}

/// Applies one edit to the file's text in memory.
fn apply_one(doc: &mut Doc, edit: &Edit, index: usize, sessions: &mut Sessions) -> Result<(), String> {
    let mut note = Note { index, kind: edit.kind.name(), replacements: 1, lines: Vec::new() };
    match &edit.kind {
        Kind::Replace { old, new, count, regex } => {
            let (old, new) = (doc.spell(old), doc.spell(new));
            let found: Vec<usize> = if *regex {
                let re = Regex::new(&old).map_err(|e| format!("old is not a valid regex: {e}"))?;
                re.find_iter(&doc.text).map(|m| m.start()).collect()
            } else {
                doc.text.match_indices(&old).map(|(i, _)| i).collect()
            };
            let lines: Vec<usize> = found.iter().map(|i| line_of(&doc.text, *i)).collect();
            let want = match count {
                Count::Exactly(n) => Some(*n),
                Count::All => None,
            };
            if found.is_empty() {
                let what = if *regex { "the regex matches nothing".to_string() } else { "old is not in the file".to_string() };
                let hint = if *regex { String::new() } else { format!("\n{}", nearest(&doc.text, &old)) };
                return Err(format!("{what}{hint}"));
            }
            if let Some(n) = want
                && found.len() != n
            {
                return Err(format!(
                    "old occurs {} times, count is {n} ({}).\n    Make old longer so it is unique, or set count to {} or \"all\".",
                    found.len(),
                    line_list(&lines),
                    found.len()
                ));
            }
            doc.text = if *regex { Regex::new(&old).map_err(|e| e.to_string())?.replace_all(&doc.text, new.as_str()).into_owned() } else { doc.text.replace(&old, &new) };
            note.replacements = found.len();
            note.lines = lines;
        }
        Kind::Range { from, to, new } => {
            let (from, to, new) = (doc.spell(from), doc.spell(to), doc.spell(new));
            let starts: Vec<usize> = doc.text.match_indices(&from).map(|(i, _)| i).collect();
            let start = match starts.len() {
                0 => return Err(format!("from is not in the file\n{}", nearest(&doc.text, &from))),
                1 => starts[0],
                n => {
                    let lines: Vec<usize> = starts.iter().map(|i| line_of(&doc.text, *i)).collect();
                    return Err(format!("from occurs {n} times ({}); make it longer so it is unique", line_list(&lines)));
                }
            };
            let after = start + from.len();
            let Some(rel) = doc.text[after..].find(&to) else {
                return Err(format!("to is not in the file after from (line {})", line_of(&doc.text, start)));
            };
            let end = after + rel + to.len();
            note.lines = vec![line_of(&doc.text, start)];
            doc.text.replace_range(start..end, &new);
        }
        Kind::Symbol { symbol, new } => {
            if doc.touched || doc.created() {
                return Err("an earlier edit changed this file, and a symbol is found by the language server in the file on disk; put the symbol edit first, or in another call".into());
            }
            let (rope, syms) = symedit::symbols_of(sessions, &doc.path)?;
            let raw = if doc.crlf { doc.text.replace('\n', "\r\n") } else { doc.text.clone() };
            if rope != raw.as_str() {
                return Err("the file changed on disk".into());
            }
            let sym = symedit::resolve(&syms, symbol, &doc.shown)?;
            let (first, last) = symedit::span(&raw, sym, symedit::is_python(&doc.path));
            let (changed, from, _) = symedit::apply(&raw, Op::Replace, first, last, new);
            doc.text = if doc.crlf { changed.replace("\r\n", "\n") } else { changed };
            note.lines = vec![from];
        }
        Kind::Create(_) => return Err("the file is already created by an earlier edit".into()),
        Kind::Append(add) => {
            let add = doc.spell(add);
            if !doc.text.is_empty() && !doc.text.ends_with('\n') {
                doc.text.push('\n');
            }
            note.lines = vec![doc.text.lines().count() + 1];
            doc.text.push_str(&add);
        }
    }
    doc.touched = true;
    doc.notes.push(note);
    Ok(())
}

fn read_doc(place: &Place, path: PathBuf) -> Result<Doc, String> {
    let shown = shown(place, &path);
    let bytes = std::fs::read(&path).map_err(|e| format!("{shown}: {e}"))?;
    let text = String::from_utf8(bytes.clone()).map_err(|_| format!("{shown}: not a UTF-8 text file; edit_files only changes text"))?;
    let crlf = text.contains("\r\n") && text.matches('\n').count() == text.matches("\r\n").count();
    let text = if crlf { text.replace("\r\n", "\n") } else { text };
    Ok(Doc { path, shown, orig: Some(bytes), before: text.clone(), text, crlf, touched: false, notes: Vec::new() })
}

/// The files after the edits, or the reason the call fails.
fn plan(req: &Request, place: &Place, sessions: &mut Sessions) -> Result<Vec<Doc>, String> {
    let mut docs: Vec<Doc> = Vec::new();
    let mut at: HashMap<PathBuf, usize> = HashMap::new();
    let mut failures: Vec<String> = Vec::new();
    let mut failed: HashSet<PathBuf> = HashSet::new();
    for edit in &req.edits {
        let index = edit.index;
        let fail = |why: String, failures: &mut Vec<String>| failures.push(format!("edit {index} ({}, {}): {why}", edit.file, edit.kind.name()));
        let path = match resolve(place, &edit.file, req.allow_outside) {
            Ok(p) => p,
            Err(e) => {
                fail(e, &mut failures);
                continue;
            }
        };
        if failed.contains(&path) {
            continue;
        }
        let i = match at.get(&path) {
            Some(i) => *i,
            None => {
                let doc = if let Kind::Create(text) = &edit.kind {
                    if path.exists() {
                        fail("the file exists; create makes new files (use old and new to change it)".into(), &mut failures);
                        failed.insert(path);
                        continue;
                    }
                    let text = text.replace("\r\n", "\n");
                    Doc { shown: shown(place, &path), path: path.clone(), orig: None, before: String::new(), text, crlf: false, touched: true, notes: vec![Note { index, kind: "create", replacements: 1, lines: vec![1] }] }
                } else {
                    match read_doc(place, path.clone()) {
                        Ok(d) => d,
                        Err(e) => {
                            fail(e, &mut failures);
                            failed.insert(path);
                            continue;
                        }
                    }
                };
                docs.push(doc);
                at.insert(path.clone(), docs.len() - 1);
                if matches!(edit.kind, Kind::Create(_)) {
                    continue;
                }
                docs.len() - 1
            }
        };
        if let Err(e) = apply_one(&mut docs[i], edit, index, sessions) {
            fail(e, &mut failures);
            failed.insert(path);
        }
    }
    if failures.is_empty() {
        Ok(docs)
    } else {
        Err(format!(
            "Nothing was changed: {} failure{} in {} edit{}.\n{}",
            failures.len(),
            if failures.len() == 1 { "" } else { "s" },
            req.listed,
            if req.listed == 1 { "" } else { "s" },
            failures.join("\n")
        ))
    }
}

fn sibling(path: &Path, tag: &str) -> PathBuf {
    path.with_file_name(format!(".{}.codeos-{tag}-{}", path.file_name().and_then(|n| n.to_str()).unwrap_or("file"), std::process::id()))
}

/// Writes the changed files: all or none. `fail_at` makes the commit of that file fail, to
/// test the way back.
fn commit(docs: &[&Doc], fail_at: Option<usize>) -> Result<(), String> {
    // Nothing changed on disk since the read.
    for d in docs {
        match &d.orig {
            Some(bytes) => {
                if std::fs::read(&d.path).ok().as_ref() != Some(bytes) {
                    return Err(format!("{}: changed on disk while the edits were applied; nothing was written, run the call again", d.shown));
                }
            }
            None => {
                if d.path.exists() {
                    return Err(format!("{}: appeared on disk while the edits were applied; nothing was written", d.shown));
                }
            }
        }
    }
    let mut made_dirs: Vec<PathBuf> = Vec::new();
    let mut staged: Vec<PathBuf> = Vec::new();
    let cleanup = |staged: &[PathBuf], dirs: &[PathBuf]| {
        for t in staged {
            let _ = std::fs::remove_file(t);
        }
        for d in dirs.iter().rev() {
            let _ = std::fs::remove_dir(d);
        }
    };
    for d in docs {
        let step = (|| -> std::io::Result<()> {
            if d.created()
                && let Some(parent) = d.path.parent()
            {
                let mut missing: Vec<&Path> = parent.ancestors().take_while(|a| !a.exists()).collect();
                missing.reverse();
                std::fs::create_dir_all(parent)?;
                made_dirs.extend(missing.into_iter().map(Path::to_path_buf));
            }
            let tmp = sibling(&d.path, "edit");
            staged.push(tmp.clone());
            let mut out = std::fs::File::create_new(&tmp)?;
            out.write_all(&d.bytes())?;
            if !d.created() {
                out.set_permissions(std::fs::metadata(&d.path)?.permissions())?;
            }
            out.sync_all()
        })();
        if let Err(e) = step {
            cleanup(&staged, &made_dirs);
            return Err(format!("{}: {e}; nothing was changed", d.shown));
        }
    }
    // Rename each over its file, keeping the old one by a second name until all are done.
    let mut done: Vec<(&Doc, Option<PathBuf>)> = Vec::new();
    for (i, d) in docs.iter().enumerate() {
        let tmp = sibling(&d.path, "edit");
        let step = (|| -> std::io::Result<Option<PathBuf>> {
            if fail_at == Some(i) {
                return Err(std::io::Error::other("write failed (test)"));
            }
            if d.created() {
                std::fs::rename(&tmp, &d.path)?;
                return Ok(None);
            }
            let bak = sibling(&d.path, "old");
            let _ = std::fs::remove_file(&bak);
            if std::fs::hard_link(&d.path, &bak).is_err() {
                std::fs::copy(&d.path, &bak)?;
            }
            if let Err(e) = std::fs::rename(&tmp, &d.path) {
                let _ = std::fs::remove_file(&bak);
                return Err(e);
            }
            Ok(Some(bak))
        })();
        match step {
            Ok(bak) => done.push((d, bak)),
            Err(e) => {
                let mut stuck = Vec::new();
                for (back, bak) in done.iter().rev() {
                    let undone = match bak {
                        Some(b) => std::fs::rename(b, &back.path),
                        None => std::fs::remove_file(&back.path),
                    };
                    if undone.is_err() {
                        stuck.push(back.shown.clone());
                    }
                }
                cleanup(&staged, &made_dirs);
                let tail = if stuck.is_empty() { "the files are as they were".to_string() } else { format!("could not put back: {}", stuck.join(", ")) };
                return Err(format!("{}: {e}; {tail}", d.shown));
            }
        }
    }
    for (_, bak) in done {
        if let Some(b) = bak {
            let _ = std::fs::remove_file(b);
        }
    }
    Ok(())
}

struct Changes {
    path: String,
    added: usize,
    removed: usize,
    diff: String,
}

fn changes(d: &Doc) -> Changes {
    let diff = TextDiff::from_lines(&d.before, &d.text);
    let (mut added, mut removed) = (0, 0);
    for c in diff.iter_all_changes() {
        match c.tag() {
            ChangeTag::Insert => added += 1,
            ChangeTag::Delete => removed += 1,
            ChangeTag::Equal => {}
        }
    }
    let old = if d.created() { "/dev/null".to_string() } else { format!("a/{}", d.shown) };
    let text = diff.unified_diff().context_radius(2).header(&old, &format!("b/{}", d.shown)).to_string();
    Changes { path: d.shown.clone(), added, removed, diff: text }
}

/// Runs the edits. `use_daemon` asks the project's daemon for diagnostics (the command line),
/// else the sessions of this process answer.
pub fn run(req: &Request, place: &Place, sessions: &mut Sessions, use_daemon: bool) -> Result<Output, String> {
    run_with(req, place, sessions, use_daemon, None)
}

fn run_with(req: &Request, place: &Place, sessions: &mut Sessions, use_daemon: bool, fail_at: Option<usize>) -> Result<Output, String> {
    let docs = plan(req, place, sessions).map_err(|e| e.to_string());
    let docs = match docs {
        Ok(d) => d,
        Err(e) => return Ok(Output { text: format!("{e}\n"), json: json!({ "ok": false, "error": e }) }),
    };
    let changed: Vec<&Doc> = docs.iter().filter(|d| d.touched && (d.created() || d.text != d.before)).collect();
    if !req.dry_run && !changed.is_empty() {
        commit(&changed, fail_at)?;
    }
    let all: Vec<Changes> = changed.iter().map(|d| changes(d)).collect();
    let edits = req.listed;
    let mut text = format!(
        "{edits} edit{} over {} file{} {}\n",
        if edits == 1 { "" } else { "s" },
        docs.len(),
        if docs.len() == 1 { "" } else { "s" },
        if req.dry_run { "checked, dry run: nothing was written" } else if changed.is_empty() { "applied: no file changed" } else { "applied" }
    );
    for d in &docs {
        for n in &d.notes {
            let lines = if n.lines.is_empty() { String::new() } else { format!(", {}", line_list(&n.lines)) };
            text.push_str(&format!("  {:>3}  {}  {}  {} replacement{}{lines}\n", n.index, d.shown, n.kind, n.replacements, if n.replacements == 1 { "" } else { "s" }));
        }
    }
    let (mut lines_left, mut bytes_left, mut cut) = (DIFF_LINES, DIFF_BYTES, false);
    'diffs: for c in &all {
        for line in c.diff.lines() {
            let line: String = if line.chars().count() > LINE_CHARS { line.chars().take(LINE_CHARS).chain("...".chars()).collect() } else { line.to_string() };
            if lines_left == 0 || line.len() + 1 > bytes_left {
                cut = true;
                break 'diffs;
            }
            text.push_str(&line);
            text.push('\n');
            lines_left -= 1;
            bytes_left -= line.len() + 1;
        }
    }
    if cut {
        text.push_str("(diff cut; --json has all of it)\n");
    }
    let files: Vec<Value> = docs
        .iter()
        .map(|d| {
            let c = all.iter().find(|c| c.path == d.shown);
            json!({
                "path": d.shown, "created": d.created(),
                "edits": d.notes.iter().map(|n| json!({ "index": n.index, "kind": n.kind, "replacements": n.replacements, "lines": n.lines })).collect::<Vec<_>>(),
                "added": c.map_or(0, |c| c.added), "removed": c.map_or(0, |c| c.removed), "diff": c.map_or("", |c| c.diff.as_str()),
            })
        })
        .collect();
    let mut out = json!({ "ok": true, "dry_run": req.dry_run, "files": files });
    if req.check && !req.dry_run {
        let (checked, mut skipped): (Vec<&&Doc>, Vec<String>) = {
            let (a, b): (Vec<&&Doc>, Vec<&&Doc>) = changed.iter().partition(|d| has_server(&d.path));
            (a, b.iter().map(|d| d.shown.clone()).collect())
        };
        let (mut errors, mut warnings, mut items, mut shown_text) = (0, 0, Vec::new(), String::new());
        // One file at a time, so a server that is missing or fails costs only its own files.
        for d in checked {
            let names = vec![d.path.display().to_string()];
            let diag = if use_daemon { crate::daemon::ask("diagnostics", &names).unwrap_or_else(|| query::diagnostics(sessions, &names)) } else { query::diagnostics(sessions, &names) };
            match diag {
                Ok(diag) => {
                    errors += diag.json["errors"].as_u64().unwrap_or(0);
                    warnings += diag.json["warnings"].as_u64().unwrap_or(0);
                    items.extend(diag.json["diagnostics"].as_array().cloned().unwrap_or_default());
                    shown_text.push_str(&diag.text);
                }
                Err(e) => skipped.push(format!("{} ({})", d.shown, e.lines().next().unwrap_or(""))),
            }
        }
        let checked_any = errors + warnings > 0 || !shown_text.is_empty() || skipped.len() < changed.len();
        if checked_any {
            let diag = Output { text: shown_text, json: json!({ "errors": errors, "warnings": warnings }) };
            text.push_str(&symedit::diagnostics_text(&diag));
            out["errors"] = json!(errors);
            out["warnings"] = json!(warnings);
            out["diagnostics"] = json!(items);
        }
        if !skipped.is_empty() {
            text.push_str(&format!("Not checked (no language server): {}\n", skipped.join(", ")));
            out["not_checked"] = json!(skipped);
        }
    }
    Ok(Output { text, json: out })
}

fn has_server(path: &Path) -> bool {
    crate::syntax::Language::detect(path).and_then(crate::lsp::spec_for).is_some()
}

/// The MCP tool `edit_files`, and `tools.edit_files` in a program.
pub fn tool(args: &Value, sessions: &mut Sessions) -> Result<Output, String> {
    run(&parse(args)?, &Place::here(), sessions, false)
}

/// `read_file` for a program: a project file's text.
pub fn read_file(args: &Value) -> Result<Output, String> {
    let place = Place::here();
    let place = &place;
    let file = args["file"].as_str().filter(|f| !f.is_empty()).ok_or("file is required")?;
    let path = resolve(place, file, false)?;
    let size = std::fs::metadata(&path).map_err(|e| format!("{file}: {e}"))?.len();
    if size > MAX_READ {
        return Err(format!("{file}: {size} bytes, more than {MAX_READ}"));
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("{file}: {e}"))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{file}: not a UTF-8 text file"))?;
    let shown = shown(place, &path);
    Ok(Output { text: text.clone(), json: json!({ "path": shown, "text": text }) })
}

/// `list_files` for a program: the project's files git does not ignore, matching `pattern`.
pub fn list_files(args: &Value) -> Result<Output, String> {
    let place = Place::here();
    let matcher = match args["pattern"].as_str().filter(|p| !p.is_empty()) {
        Some(p) => Some(globset::Glob::new(p).map_err(|e| format!("pattern: {e}"))?.compile_matcher()),
        None => None,
    };
    let mut found: Vec<String> = Vec::new();
    let walk = ignore::WalkBuilder::new(&place.root).hidden(false).parents(false).git_global(false).require_git(false).filter_entry(|e| e.file_name() != ".git").build();
    for entry in walk.flatten() {
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let rel = entry.path().strip_prefix(&place.root).unwrap_or(entry.path()).display().to_string();
        if matcher.as_ref().is_none_or(|m| m.is_match(&rel)) {
            found.push(rel);
        }
    }
    found.sort();
    let truncated = found.len() > MAX_LISTED;
    found.truncate(MAX_LISTED);
    Ok(Output { text: found.join("\n"), json: json!({ "files": found, "truncated": truncated }) })
}

/// `codeos edit files ...`: the exit code.
pub fn cli(list: &[String]) -> i32 {
    if list.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return 0;
    }
    let (mut dry_run, mut check, mut as_json, mut outside) = (false, false, false, false);
    let mut from_file = None;
    let mut it = list.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--dry-run" => dry_run = true,
            "--check" => check = true,
            "--json" => as_json = true,
            "--allow-outside" => outside = true,
            "--edits-file" => from_file = it.next().cloned(),
            other => {
                eprintln!("codeos edit files: unknown argument {other}\n\n{USAGE}");
                return 2;
            }
        }
    }
    let input = match &from_file {
        Some(f) => std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}")),
        None if std::io::stdin().is_terminal() => Err("give the edits as JSON on stdin or with --edits-file".to_string()),
        None => {
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s).map(|_| s).map_err(|e| format!("stdin: {e}"))
        }
    };
    let result = input.and_then(|s| serde_json::from_str::<Value>(&s).map_err(|e| format!("the edits are not JSON: {e}"))).and_then(|mut v| {
        if v.is_array() {
            v = json!({ "edits": v });
        }
        for (k, on) in [("dry_run", dry_run), ("check", check), ("allow_outside", outside)] {
            if on {
                v[k] = json!(true);
            }
        }
        run(&parse(&v)?, &Place::here(), &mut Sessions::default(), true)
    });
    query::print("edit files", as_json, result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static N: AtomicUsize = AtomicUsize::new(0);

    fn at(p: &Place) {
        pin(&p.root);
    }

    /// A project folder (with a `.git` marker) under the temp folder.
    fn project() -> Place {
        let dir = std::env::temp_dir().join(format!("codeos-batch-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        Place { cwd: dir.clone(), root: dir }
    }

    fn write(p: &Place, name: &str, text: &str) {
        let path = p.root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(p: &Place, name: &str) -> String {
        std::fs::read_to_string(p.root.join(name)).unwrap()
    }

    fn go(p: &Place, edits: Value) -> Result<Output, String> {
        go_with(p, json!({ "edits": edits }), None)
    }

    fn go_with(p: &Place, args: Value, fail_at: Option<usize>) -> Result<Output, String> {
        run_with(&parse(&args)?, p, &mut Sessions::default(), false, fail_at)
    }

    /// The error text of a call that fails whole.
    fn refused(out: Result<Output, String>) -> String {
        let out = out.unwrap();
        assert_eq!(out.json["ok"], false, "{}", out.text);
        out.text
    }

    fn files_of(p: &Place) -> Vec<String> {
        let mut all: Vec<String> = Vec::new();
        let mut stack = vec![p.root.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                if e.file_name() == ".git" {
                    continue;
                }
                if e.path().is_dir() { stack.push(e.path()) } else { all.push(e.path().strip_prefix(&p.root).unwrap().display().to_string()) }
            }
        }
        all.sort();
        all
    }

    #[test]
    fn edits_over_three_files_with_every_form() {
        // spec: batch-edits.AC-001
        // spec: batch-edits.FL-001
        let p = project();
        write(&p, "a.rs", "fn one() {}\nfn two() {}\n");
        write(&p, "b.toml", "name = \"x\"\n[a]\nk = 1\n[b]\nk = 2\n");
        write(&p, "c.md", "# Title\nbody");
        let out = go(
            &p,
            json!([
                { "file": "a.rs", "old": "fn one() {}", "new": "fn one() -> u8 { 1 }" },
                { "file": "b.toml", "from": "[a]", "to": "k = 1\n", "new": "[a]\nk = 10\n" },
                { "file": "c.md", "append": "tail\n" },
                { "file": "sub/new.txt", "create": "hello\n" },
            ]),
        )
        .unwrap();
        assert_eq!(out.json["ok"], true, "{}", out.text);
        assert_eq!(read(&p, "a.rs"), "fn one() -> u8 { 1 }\nfn two() {}\n");
        assert_eq!(read(&p, "b.toml"), "name = \"x\"\n[a]\nk = 10\n[b]\nk = 2\n");
        assert_eq!(read(&p, "c.md"), "# Title\nbody\ntail\n");
        assert_eq!(read(&p, "sub/new.txt"), "hello\n");
        assert!(out.text.contains("+fn one() -> u8 { 1 }"), "{}", out.text);
        assert_eq!(files_of(&p), ["a.rs", "b.toml", "c.md", "sub/new.txt"]);
    }

    #[test]
    fn count_says_how_many_matches_are_wanted() {
        // spec: batch-edits.AC-002
        let p = project();
        write(&p, "f.txt", "x x x\n");
        for count in [json!(1), json!(2)] {
            let e = refused(go(&p, json!([{ "file": "f.txt", "old": "x", "new": "y", "count": count }])));
            assert!(e.contains("old occurs 3 times") && e.contains("edit 1 (f.txt, replace)") && e.contains("Nothing was changed"), "{e}");
            assert_eq!(read(&p, "f.txt"), "x x x\n");
        }
        go(&p, json!([{ "file": "f.txt", "old": "x", "new": "y", "count": 3 }])).unwrap();
        assert_eq!(read(&p, "f.txt"), "y y y\n");
        write(&p, "g.txt", "x x\nx\n");
        go(&p, json!([{ "file": "g.txt", "old": "x", "new": "z", "count": "all" }])).unwrap();
        assert_eq!(read(&p, "g.txt"), "z z\nz\n");
    }

    #[test]
    fn a_regex_puts_its_groups_back() {
        // spec: batch-edits.AC-003
        let p = project();
        write(&p, "f.rs", "let a = old(1);\nlet b = old(22);\n");
        go(&p, json!([{ "file": "f.rs", "old": "old\\((\\d+)\\)", "new": "new($1, 0)", "regex": true, "count": 2 }])).unwrap();
        assert_eq!(read(&p, "f.rs"), "let a = new(1, 0);\nlet b = new(22, 0);\n");
        let e = refused(go(&p, json!([{ "file": "f.rs", "old": "(", "new": "", "regex": true }])));
        assert!(e.contains("not a valid regex"), "{e}");
    }

    #[test]
    fn a_range_runs_from_marker_to_marker() {
        // spec: batch-edits.AC-004
        let p = project();
        write(&p, "f.rs", "a\nSTART\nmiddle\nEND\nz\nEND\n");
        go(&p, json!([{ "file": "f.rs", "from": "START", "to": "END", "new": "START\nnew\nEND" }])).unwrap();
        assert_eq!(read(&p, "f.rs"), "a\nSTART\nnew\nEND\nz\nEND\n");
        write(&p, "g.rs", "END\nSTART\n");
        let e = refused(go(&p, json!([{ "file": "g.rs", "from": "START", "to": "END", "new": "" }])));
        assert!(e.contains("to is not in the file after from"), "{e}");
        let e = refused(go(&p, json!([{ "file": "g.rs", "from": "MISSING", "to": "END", "new": "" }])));
        assert!(e.contains("from is not in the file"), "{e}");
        write(&p, "h.rs", "S\nS\nE\n");
        let e = refused(go(&p, json!([{ "file": "h.rs", "from": "S", "to": "E", "new": "" }])));
        assert!(e.contains("from occurs 2 times"), "{e}");
    }

    #[test]
    fn a_list_of_files_gets_the_same_edit() {
        // spec: batch-edits.AC-021
        let p = project();
        for n in ["a.md", "b.md", "c.md"] {
            write(&p, n, "Old name, old name.\n");
        }
        let out = go(&p, json!([{ "file": ["a.md", "b.md", "c.md"], "old": "Old name", "new": "New name" }])).unwrap();
        assert!(out.text.starts_with("1 edit over 3 files applied"), "{}", out.text);
        assert_eq!(read(&p, "c.md"), "New name, old name.\n");
        let e = refused(go(&p, json!([{ "file": ["a.md", "b.md"], "old": "Old name", "new": "x" }])));
        assert!(e.contains("2 failures in 1 edit") && e.contains("edit 1 (a.md, replace)") && e.contains("edit 1 (b.md, replace)"), "{e}");
        assert!(parse(&json!({ "edits": [{ "file": ["a", "b"], "create": "x" }] })).is_err());
        assert_eq!(read(&p, "a.md"), "New name, old name.\n");
    }

    #[test]
    fn a_later_edit_sees_what_an_earlier_one_wrote() {
        // spec: batch-edits.AC-005
        let p = project();
        write(&p, "f.txt", "one\n");
        go(&p, json!([{ "file": "f.txt", "old": "one", "new": "two" }, { "file": "f.txt", "old": "two", "new": "three" }, { "file": "f.txt", "append": "four" }])).unwrap();
        assert_eq!(read(&p, "f.txt"), "three\nfour");
    }

    #[test]
    fn a_missing_old_shows_the_nearest_text() {
        // spec: batch-edits.AC-006
        let p = project();
        write(&p, "f.rs", "fn a() {}\nlet total = compute_the_sum(items);\nfn z() {}\n");
        let e = refused(go(&p, json!([{ "file": "f.rs", "old": "let total = compute_the_total(items);", "new": "" }])));
        assert!(e.contains("old is not in the file") && e.contains("Nearest text, line 2") && e.contains("compute_the_sum"), "{e}");
        write(&p, "g.md", "A long line that says Review Agent Work in the middle of the text.\n");
        let e = refused(go(&p, json!([{ "file": "g.md", "old": "Review Agent Wrok", "new": "" }])));
        assert!(e.contains("Nearest text, line 1") && e.contains("Review Agent Work"), "{e}");
        let e = refused(go(&p, json!([{ "file": "f.rs", "old": "zebra crossing", "new": "" }])));
        assert!(e.contains("No text like it"), "{e}");
    }

    #[test]
    fn a_whitespace_difference_is_named() {
        // spec: batch-edits.AC-007
        let p = project();
        write(&p, "f.rs", "fn f() {\n    let a = 1;\n    let b = 2;\n}\n");
        let e = refused(go(&p, json!([{ "file": "f.rs", "old": "let a = 1;\n  let b = 2;", "new": "" }])));
        assert!(e.contains("matches when whitespace is ignored, at line 2"), "{e}");
    }

    #[test]
    fn a_common_old_names_its_lines() {
        // spec: batch-edits.AC-008
        let p = project();
        write(&p, "f.txt", "x\nx\ny\nx\nx\n");
        let e = refused(go(&p, json!([{ "file": "f.txt", "old": "x", "new": "z" }])));
        assert!(e.contains("occurs 4 times") && e.contains("lines 1, 2, 4, 5"), "{e}");
    }

    #[test]
    fn a_failing_last_edit_changes_nothing() {
        // spec: batch-edits.AC-009
        // spec: batch-edits.FL-001
        let p = project();
        write(&p, "a.txt", "a\n");
        write(&p, "b.txt", "b\n");
        let e = refused(go(
            &p,
            json!([
                { "file": "a.txt", "old": "a", "new": "A" },
                { "file": "new/c.txt", "create": "c" },
                { "file": "b.txt", "old": "b", "new": "B" },
                { "file": "b.txt", "old": "not there", "new": "x" },
            ]),
        ));
        assert!(e.contains("edit 4 (b.txt, replace)") && e.contains("1 failure in 4 edits"), "{e}");
        assert_eq!((read(&p, "a.txt"), read(&p, "b.txt")), ("a\n".to_string(), "b\n".to_string()));
        assert_eq!(files_of(&p), ["a.txt", "b.txt"]);
    }

    #[test]
    fn a_dry_run_shows_the_diff_and_writes_nothing() {
        // spec: batch-edits.AC-010
        // spec: batch-edits.FL-001
        let p = project();
        write(&p, "a.txt", "a\nb\n");
        let out = go_with(&p, json!({ "edits": [{ "file": "a.txt", "old": "b", "new": "B" }, { "file": "n.txt", "create": "x" }], "dry_run": true }), None).unwrap();
        assert!(out.text.contains("dry run: nothing was written") && out.text.contains("-b") && out.text.contains("+B"), "{}", out.text);
        assert_eq!(out.json["files"][0]["added"], 1);
        assert_eq!(read(&p, "a.txt"), "a\nb\n");
        assert_eq!(files_of(&p), ["a.txt"]);
    }

    #[test]
    fn a_long_diff_is_cut_in_the_answer_but_whole_in_json() {
        // spec: batch-edits.AC-010
        let p = project();
        write(&p, "big.txt", &"line with old text\n".repeat(400));
        write(&p, "wide.txt", &format!("{}old\n", "x".repeat(500)));
        let out = go(&p, json!([{ "file": "big.txt", "old": "old", "new": "new", "count": "all" }, { "file": "wide.txt", "old": "old", "new": "new" }])).unwrap();
        assert!(out.text.len() < 7000 && out.text.contains("(diff cut; --json has all of it)"), "{} bytes", out.text.len());
        assert_eq!(out.json["files"][0]["added"], 400);
        assert!(out.json["files"][0]["diff"].as_str().unwrap().lines().count() > 400);
        let wide = go(&p, json!([{ "file": "wide.txt", "old": "new", "new": "again" }])).unwrap();
        assert!(wide.text.lines().all(|l| l.chars().count() <= 210), "{}", wide.text);
    }

    #[test]
    fn check_lists_files_without_a_language_server() {
        // spec: batch-edits.AC-011
        let p = project();
        write(&p, "data.log", "[package]\nname = \"a\"\n");
        write(&p, "n.txt", "x\n");
        let out = go_with(&p, json!({ "edits": [{ "file": "data.log", "old": "\"a\"", "new": "\"b\"" }, { "file": "n.txt", "append": "y\n" }], "check": true }), None).unwrap();
        assert!(out.text.contains("Not checked (no language server): data.log, n.txt"), "{}", out.text);
        assert_eq!(out.json["not_checked"], json!(["data.log", "n.txt"]));
    }

    #[test]
    fn a_failing_rename_puts_the_files_back() {
        // spec: batch-edits.AC-012
        // spec: batch-edits.FL-001
        let p = project();
        write(&p, "a.txt", "a\n");
        write(&p, "b.txt", "b\n");
        let args = json!({ "edits": [{ "file": "a.txt", "old": "a", "new": "A" }, { "file": "new.txt", "create": "n" }, { "file": "b.txt", "old": "b", "new": "B" }] });
        for fail_at in [1, 2] {
            let e = go_with(&p, args.clone(), Some(fail_at)).err().unwrap();
            assert!(e.contains("the files are as they were"), "{e}");
            assert_eq!((read(&p, "a.txt"), read(&p, "b.txt")), ("a\n".to_string(), "b\n".to_string()), "fail_at {fail_at}");
            assert_eq!(files_of(&p), ["a.txt", "b.txt"], "fail_at {fail_at}");
        }
        go_with(&p, args, None).unwrap();
        assert_eq!((read(&p, "a.txt"), read(&p, "b.txt"), read(&p, "new.txt")), ("A\n".into(), "B\n".into(), "n".into()));
        assert_eq!(files_of(&p), ["a.txt", "b.txt", "new.txt"]);
    }

    #[test]
    fn a_file_changed_after_the_read_fails_the_call() {
        // spec: batch-edits.AC-013
        let p = project();
        write(&p, "a.txt", "a\n");
        let req = parse(&json!({ "edits": [{ "file": "a.txt", "old": "a", "new": "A" }] })).unwrap();
        let docs = plan(&req, &p, &mut Sessions::default()).unwrap();
        write(&p, "a.txt", "changed by someone\n");
        let refs: Vec<&Doc> = docs.iter().collect();
        let e = commit(&refs, None).err().unwrap();
        assert!(e.contains("changed on disk"), "{e}");
        assert_eq!(read(&p, "a.txt"), "changed by someone\n");
        assert_eq!(files_of(&p), ["a.txt"]);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_and_modes_are_kept() {
        // spec: batch-edits.AC-014
        use std::os::unix::fs::{PermissionsExt, symlink};
        let p = project();
        write(&p, "real.sh", "echo a\n");
        std::fs::set_permissions(p.root.join("real.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        symlink("real.sh", p.root.join("link.sh")).unwrap();
        go(&p, json!([{ "file": "link.sh", "old": "a", "new": "b" }])).unwrap();
        assert!(std::fs::symlink_metadata(p.root.join("link.sh")).unwrap().file_type().is_symlink());
        assert_eq!(read(&p, "real.sh"), "echo b\n");
        assert_eq!(std::fs::metadata(p.root.join("real.sh")).unwrap().permissions().mode() & 0o777, 0o755);
    }

    #[test]
    fn line_ends_final_newlines_and_encodings_are_respected() {
        // spec: batch-edits.AC-015
        let p = project();
        write(&p, "crlf.txt", "one\r\ntwo\r\n");
        go(&p, json!([{ "file": "crlf.txt", "old": "one\ntwo", "new": "1\n2\n3" }, { "file": "crlf.txt", "append": "end\n" }])).unwrap();
        assert_eq!(read(&p, "crlf.txt"), "1\r\n2\r\n3\r\nend\r\n");
        write(&p, "bare.txt", "no newline");
        go(&p, json!([{ "file": "bare.txt", "old": "no", "new": "No" }])).unwrap();
        assert_eq!(read(&p, "bare.txt"), "No newline");
        std::fs::write(p.root.join("latin.txt"), [0x63u8, 0x61, 0x66, 0xe9]).unwrap();
        let e = refused(go(&p, json!([{ "file": "bare.txt", "old": "No", "new": "Yes" }, { "file": "latin.txt", "old": "caf", "new": "x" }])));
        assert!(e.contains("latin.txt: not a UTF-8"), "{e}");
        assert_eq!(read(&p, "bare.txt"), "No newline");
    }

    #[test]
    fn paths_stay_inside_the_project() {
        // spec: batch-edits.AC-016
        let p = project();
        let outside = std::env::temp_dir().join(format!("codeos-batch-out-{}", std::process::id()));
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("x.txt"), "x\n").unwrap();
        let abs = outside.join("x.txt").display().to_string();
        let e = refused(go(&p, json!([{ "file": abs, "old": "x", "new": "y" }])));
        assert!(e.contains("outside the project folder"), "{e}");
        let e = refused(go(&p, json!([{ "file": "../codeos-batch-nope.txt", "create": "x" }])));
        assert!(e.contains("outside the project folder"), "{e}");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, p.root.join("out")).unwrap();
            let e = refused(go(&p, json!([{ "file": "out/x.txt", "old": "x", "new": "y" }])));
            assert!(e.contains("outside the project folder"), "{e}");
        }
        assert_eq!(std::fs::read_to_string(outside.join("x.txt")).unwrap(), "x\n");
        go_with(&p, json!({ "edits": [{ "file": abs, "old": "x", "new": "y" }], "allow_outside": true }), None).unwrap();
        assert_eq!(std::fs::read_to_string(outside.join("x.txt")).unwrap(), "y\n");
        std::fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn bad_requests_name_the_edit() {
        let p = project();
        for (edit, why) in [
            (json!({ "file": "a", "old": "x" }), "new is required"),
            (json!({ "file": "a", "old": "x", "new": "", "typo": 1 }), "unknown key"),
            (json!({ "file": "a", "old": "x", "from": "y", "new": "" }), "exactly one of"),
            (json!({ "file": "a", "old": "x", "new": "", "count": 0 }), "count is a number"),
            (json!({ "file": "a", "create": "x", "new": "y" }), "carry their text"),
        ] {
            let e = parse(&json!({ "edits": [edit] })).err().unwrap();
            assert!(e.starts_with("edit 1:") && e.contains(why), "{e}");
        }
        assert!(parse(&json!({ "edits": [] })).is_err());
        drop(p);
    }

    #[test]
    fn create_refuses_an_existing_file() {
        let p = project();
        write(&p, "a.txt", "a\n");
        let e = refused(go(&p, json!([{ "file": "a.txt", "create": "b" }])));
        assert!(e.contains("the file exists"), "{e}");
    }

    #[test]
    fn project_files_are_listed_and_read() {
        // spec: batch-edits.AC-018
        let p = project();
        write(&p, "docs/a.md", "# a\n");
        write(&p, "docs/b.md", "# b\n");
        write(&p, "src/x.rs", "fn x() {}\n");
        at(&p);
        let listed = list_files(&json!({ "pattern": "**/*.md" })).unwrap();
        assert_eq!(listed.json["files"], json!(["docs/a.md", "docs/b.md"]));
        assert_eq!(list_files(&json!({})).unwrap().json["files"].as_array().unwrap().len(), 3);
        assert_eq!(read_file(&json!({ "file": "docs/a.md" })).unwrap().json["text"], "# a\n");
        let e = read_file(&json!({ "file": "../outside.txt" })).err().unwrap();
        assert!(e.contains("outside the project folder"), "{e}");
    }
}
