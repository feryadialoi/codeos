//! `codeos verify`: the one command an agent runs after editing. It answers "is my change OK?"
//! in one call: the compile errors and warnings in the changed files, the tests of the changed
//! files (as `codeos test --changed` runs them), and the changed functions whose callers the
//! tests did not run.
//!
//! The tests run in this process; the language server part (diagnostics, changed functions,
//! callers) goes through the project's daemon as the `verify` query, so warm servers answer
//! at once and a long test run never blocks the daemon.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::calls;
use crate::cli::{Sessions, full_path};
use crate::lsp::{self, Pending};
use crate::query::{self, Output};
use crate::syntax::Language;
use crate::testcli::{self, Changed};

pub const USAGE: &str = "\
Usage:
  codeos verify [--base <ref>] [--related] [--verbose] [--timeout <seconds>] [--json] [--no-daemon]

The command to run after editing: is the change OK? For the files changed in git (uncommitted,
staged and untracked; with --base <ref>, also everything since the merge base of <ref> and HEAD)
it prints one first line, VERIFY PASSED or VERIFY FAILED with the counts, then:

  Diagnostics       errors and warnings of the changed files that have a language server
  Tests             the tests of the changed files, as `codeos test --changed` runs them; a
                    changed file with no test at all is listed as without tests (a warning)
  Shapes            the project's wanted outputs (codeos shape), each run and compared;
                    one that differs fails verify
  Untested callers  changed functions with a caller in a file the tests did not run (a file
                    a JS/TS test that ran imports, or the page route an e2e test opens by
                    URL, and what that route imports, count as run)

A note lists the tracked files the test run modified (screenshots, snapshots), to check
before git add.

--related also runs the JavaScript/TypeScript test files that import a changed source file,
directly or through other source files, up to 5 imports away (relative imports and tsconfig
paths aliases), so
the callers in those files are tested and not only listed. A test calling a URL
(`/api/cases/${id}`) counts as importing the file route that serves it (a routes folder,
or Next.js app or pages).

The Tests section names each test run; the source files the tests reached (counted as run) are
a count. Untested callers are grouped by changed function, with how many callers the tests did
and did not reach, the first 5 of them shown. --verbose lists the changed files counted, the
reached files and every untested caller.

Exit code 0 when there are no errors and every test passed (warnings, files without tests and
untested callers are listed but do not fail it), 1 otherwise, 2 for bad usage. Nothing changed: says so, exit 0.
--timeout is the limit of each test run in seconds (default 600).";

/// Changed functions examined for callers at most; the rest are counted.
pub const MAX_FUNCTIONS: usize = 20;

#[derive(Debug, Clone, PartialEq)]
pub struct Diag {
    pub path: String,
    pub line: usize,
    pub column: usize,
    pub severity: String,
    pub code: String,
    pub message: String,
    /// An error drawn on its code; empty for a warning.
    pub rendered: String,
}

/// A changed function and one caller of it in a file the tests did not run.
#[derive(Debug, Clone, PartialEq)]
pub struct Untested {
    pub function: String,
    pub path: String,
    pub line: usize,
    pub caller: String,
    pub caller_path: String,
    pub caller_line: usize,
}

/// A changed function and how many of its callers are in files the tests ran.
#[derive(Debug, Clone, PartialEq)]
pub struct Reached {
    pub function: String,
    pub path: String,
    pub line: usize,
    pub count: usize,
}

/// What the language servers had to say.
#[derive(Debug, Default, PartialEq)]
pub struct Lsp {
    pub diagnostics: Vec<Diag>,
    pub untested: Vec<Untested>,
    /// Changed functions found, and how many of them were examined (capped at MAX_FUNCTIONS).
    pub functions: usize,
    pub examined: usize,
    /// The changed functions past the cap, not examined: `name (path:line)`.
    pub skipped: Vec<String>,
    /// For each examined function with callers in files the tests ran: how many.
    pub reached: Vec<Reached>,
    /// What could not be checked: a server that is not installed, a failed query.
    pub notes: Vec<String>,
}

impl Lsp {
    pub fn errors(&self) -> usize {
        self.diagnostics.iter().filter(|d| d.severity == "error").count()
    }

    pub fn warnings(&self) -> usize {
        self.diagnostics.iter().filter(|d| d.severity == "warning").count()
    }

    pub fn to_json(&self) -> Value {
        json!({
            "diagnostics": self.diagnostics.iter().map(|d| json!({
                "path": d.path, "line": d.line, "column": d.column, "severity": d.severity, "code": d.code, "message": d.message, "rendered": d.rendered,
            })).collect::<Vec<_>>(),
            "untested_callers": self.untested.iter().map(|u| json!({
                "function": u.function, "path": u.path, "line": u.line,
                "caller": u.caller, "caller_path": u.caller_path, "caller_line": u.caller_line,
            })).collect::<Vec<_>>(),
            "functions": self.functions,
            "examined": self.examined,
            "not_examined": self.skipped,
            "reached_callers": self.reached.iter().map(|r| json!({ "function": r.function, "path": r.path, "line": r.line, "count": r.count })).collect::<Vec<_>>(),
            "notes": self.notes,
        })
    }

    pub fn from_json(v: &Value) -> Lsp {
        let s = |x: &Value| x.as_str().unwrap_or("").to_string();
        let n = |x: &Value| x.as_u64().unwrap_or(0) as usize;
        Lsp {
            diagnostics: v["diagnostics"].as_array().into_iter().flatten().map(|d| Diag { path: s(&d["path"]), line: n(&d["line"]), column: n(&d["column"]), severity: s(&d["severity"]), code: s(&d["code"]), message: s(&d["message"]), rendered: s(&d["rendered"]) }).collect(),
            untested: v["untested_callers"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|u| Untested { function: s(&u["function"]), path: s(&u["path"]), line: n(&u["line"]), caller: s(&u["caller"]), caller_path: s(&u["caller_path"]), caller_line: n(&u["caller_line"]) })
                .collect(),
            functions: n(&v["functions"]),
            examined: n(&v["examined"]),
            skipped: v["not_examined"].as_array().into_iter().flatten().map(s).collect(),
            reached: v["reached_callers"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| Reached { function: s(&r["function"]), path: s(&r["path"]), line: n(&r["line"]), count: n(&r["count"]) })
                .collect(),
            notes: v["notes"].as_array().into_iter().flatten().map(s).collect(),
        }
    }
}

/// The whole answer.
pub struct Report {
    pub files: Vec<String>,
    pub lsp: Lsp,
    pub tests: Changed,
    /// The project's shapes (wanted outputs), each run and compared: all of them, since a
    /// change anywhere can change an output.
    pub shapes: Vec<crate::shape::Checked>,
    /// With --related: the test files run because they import a changed file, directly or
    /// through other files.
    pub related: Vec<String>,
    /// Tracked files the test run modified (screenshots, snapshots): not part of the change,
    /// so not to be committed with it unless meant.
    pub written: Vec<String>,
    /// Source files the tests reached (imported, or a page an e2e test opens), counted as run
    /// for the callers; kept apart from the test runs themselves.
    pub reached: Vec<String>,
}

impl Report {
    /// No errors and every test passed.
    pub fn passed(&self) -> bool {
        self.lsp.errors() == 0 && self.tests.passed() && self.shapes.iter().all(crate::shape::Checked::passed)
    }
}

// ---- git diff ----

/// The changed line ranges (1-based, inclusive) of each file in `git diff -U0` output, by the
/// file's new path. With `deletions` a pure deletion counts as the line it was cut at (verify);
/// without, it is dropped since it has no line of its own (format).
pub fn diff_ranges(diff: &str, deletions: bool) -> Vec<(String, Vec<(usize, usize)>)> {
    let mut out: Vec<(String, Vec<(usize, usize)>)> = Vec::new();
    for l in diff.lines() {
        if let Some(path) = l.strip_prefix("+++ ") {
            // /dev/null is a deleted file: nothing left to check.
            match path.strip_prefix("b/") {
                Some(p) => out.push((p.trim_matches('"').to_string(), Vec::new())),
                None => out.push((String::new(), Vec::new())),
            }
        } else if let Some(h) = l.strip_prefix("@@ ")
            && let Some(plus) = h.split(' ').find(|p| p.starts_with('+'))
            && let Some((_, ranges)) = out.last_mut()
        {
            let spec = &plus[1..];
            let (start, count) = match spec.split_once(',') {
                Some((a, b)) => (a.parse::<usize>(), b.parse::<usize>()),
                None => (spec.parse::<usize>(), Ok(1)),
            };
            if let (Ok(start), Ok(count)) = (start, count)
                && (deletions || count > 0)
            {
                let first = start.max(1);
                ranges.push((first, if count == 0 { first } else { start + count - 1 }));
            }
        }
    }
    out.retain(|(p, _)| !p.is_empty());
    out
}

// ---- symbols ----

/// A symbol with its full line span (1-based, inclusive) and where its name is (0-based).
#[derive(Debug, Clone, PartialEq)]
pub struct Sym {
    pub name: String,
    pub function: bool,
    pub start: usize,
    pub end: usize,
    pub name_line: usize,
    pub name_char: usize,
    /// The position is the name's own (a selection range), not the start of the whole symbol.
    pub exact: bool,
}

/// DocumentSymbol trees and flat SymbolInformation lists, as a flat list of symbols.
pub fn parse_symbols(list: &Value) -> Vec<Sym> {
    let mut out = Vec::new();
    walk_symbols(list, &mut out);
    out
}

fn walk_symbols(list: &Value, out: &mut Vec<Sym>) {
    for s in list.as_array().into_iter().flatten() {
        let range = if s["location"].is_object() { &s["location"]["range"] } else { &s["range"] };
        let name_at = if s["selectionRange"].is_object() { &s["selectionRange"]["start"] } else { &range["start"] };
        let line = |v: &Value| v.as_u64().map(|n| n as usize);
        if let (Some(start), Some(end)) = (line(&range["start"]["line"]), line(&range["end"]["line"])) {
            out.push(Sym {
                name: s["name"].as_str().unwrap_or("").to_string(),
                // method, constructor, function
                function: matches!(s["kind"].as_u64(), Some(6 | 9 | 12)),
                start: start + 1,
                end: end + 1,
                name_line: line(&name_at["line"]).unwrap_or(start),
                name_char: line(&name_at["character"]).unwrap_or(0),
                exact: s["selectionRange"].is_object(),
            });
        }
        if s["children"].is_array() {
            walk_symbols(&s["children"], out);
        }
    }
}

/// The functions (by index in `syms`) that own a changed line: the innermost function of each
/// line in `ranges`. A function whose only changed lines sit in a function nested in it is not
/// listed. In symbol order.
pub fn changed_functions(syms: &[Sym], ranges: &[(usize, usize)]) -> Vec<usize> {
    let mut hit = vec![false; syms.len()];
    for &(a, b) in ranges {
        for line in a..=b {
            let owner = syms.iter().enumerate().filter(|(_, s)| s.function && s.start <= line && line <= s.end).min_by_key(|(_, s)| s.end - s.start);
            if let Some((i, _)) = owner {
                hit[i] = true;
            }
        }
    }
    (0..syms.len()).filter(|i| hit[*i]).collect()
}

/// Whether the tests ran `path`: it was one of the files they covered, or, in Go (which runs
/// a whole package), sits next to one.
pub fn is_covered(path: &str, covered: &[String]) -> bool {
    let dir = |p: &str| p.rsplit_once('/').map_or("", |(d, _)| d).to_string();
    covered.iter().any(|c| c == path || (path.ends_with(".go") && c.ends_with(".go") && dir(c) == dir(path)))
}

// ---- the language server part ----

pub fn is_whole(path: &str, untracked: &[String]) -> bool {
    untracked.iter().any(|u| u == path)
}

/// Changed line ranges per file (relative to the git root), and the untracked files.
pub type Changes = (HashMap<String, Vec<(usize, usize)>>, Vec<String>);

/// The lines changed in the repository at `top`: per file (relative to `top`) its changed line
/// ranges against HEAD, or against the merge base of `base` and HEAD, uncommitted changes
/// included; and the files git does not track, which count as changed whole.
pub fn changed_lines(top: &Path, base: Option<&str>, deletions: bool) -> Result<Changes, String> {
    let reference = match base {
        Some(b) => testcli::git(top, &["merge-base", b, "HEAD"]).map(|m| m.trim().to_string())?,
        None => "HEAD".to_string(),
    };
    let diff = testcli::git(top, &["diff", "-U0", "--no-color", "--no-ext-diff", &reference]).unwrap_or_default();
    let hunks = diff_ranges(&diff, deletions).into_iter().collect();
    let untracked = testcli::git(top, &["ls-files", "--others", "--exclude-standard", "-z"]).unwrap_or_default().split('\0').filter(|f| !f.is_empty()).map(String::from).collect();
    Ok((hunks, untracked))
}

/// Whether a diagnostic is the language server failing (its parser's result not decoding, a
/// panic, an internal error) rather than something wrong in the code.
/// postgres-language-server reports "Error decoding result: failed to decode Protobuf message:
/// ... invalid wire type" on valid ALTER TABLE statements.
pub(crate) fn server_failure(message: &str) -> bool {
    let m = message.to_lowercase();
    ["error decoding result", "failed to decode protobuf", "invalid wire type", "internal error", "panicked at", "method not found", "stack overflow"].iter().any(|p| m.contains(p))
}

/// The server half, for the daemon: `a.positional` are the changed files (absolute), `a.base`
/// the ref, `a.covered` the files the tests ran (relative to the git root).
pub fn lsp_part(sessions: &mut Sessions, a: &query::Args) -> Result<Output, String> {
    // The repository of the changed files, which need not hold the working folder.
    let first = a.positional.first().map(|f| full_path(f)).transpose()?;
    let dir = match first.as_ref().and_then(|f| f.parent()) {
        Some(d) => d.to_path_buf(),
        None => std::env::current_dir().map_err(|e| e.to_string())?,
    };
    let top = std::fs::canonicalize(testcli::git(&dir, &["rev-parse", "--show-toplevel"])?.trim()).map_err(|e| e.to_string())?;
    let mut lsp = Lsp::default();

    // Files with a server that starts.
    let mut served: Vec<PathBuf> = Vec::new();
    for f in &a.positional {
        let path = full_path(f)?;
        if Language::detect(&path).and_then(lsp::spec_for).is_none() {
            continue;
        }
        match sessions.for_path(&path).and_then(|s| s.doc(&path).map(|_| ())) {
            Ok(()) => served.push(path),
            Err(e) => lsp.notes.push(format!("{}: {e}", rel(&path, &top))),
        }
    }

    // Diagnostics: errors and warnings.
    let names: Vec<String> = served.iter().map(|p| p.display().to_string()).collect();
    if !names.is_empty() {
        match query::collect_diagnostics(sessions, &names) {
            Ok((found, _)) => {
                // The server failing on the file is no finding about the code: not checked.
                let (broken, found): (Vec<_>, Vec<_>) = found.into_iter().partition(|f| server_failure(&f.message));
                for f in broken {
                    lsp.notes.push(format!("{}:{}:{}: {}: {}", f.place.path, f.place.line, f.place.column, if f.source.is_empty() { "language server" } else { &f.source }, f.message.lines().next().unwrap_or("")));
                }
                let drawings = crate::annotate_diag::drawings(&found);
                lsp.diagnostics = found
                    .into_iter()
                    .zip(drawings)
                    .filter(|(f, _)| matches!(f.severity, "error" | "warning"))
                    .map(|(f, drawing)| Diag { path: f.place.path, line: f.place.line, column: f.place.column, severity: f.severity.to_string(), code: f.code, message: f.message.lines().next().unwrap_or("").to_string(), rendered: if f.severity == "error" { drawing } else { String::new() } })
                    .collect();
            }
            Err(e) => lsp.notes.push(format!("diagnostics: {e}")),
        }
    }

    // Changed functions and their callers.
    let (hunks, untracked) = changed_lines(&top, a.base.as_deref(), true)?;

    let mut changed: Vec<(PathBuf, Sym)> = Vec::new();
    for path in &served {
        let shown = rel(path, &top);
        // A test file's own functions (an `it(...)` callback, a Go TestX) are called by the
        // test runner, not by code to test: no callers to check, and not counted for the cap.
        if is_test_source(&shown) {
            continue;
        }
        let session = sessions.for_path(path)?;
        let doc = session.doc(path)?;
        let ranges = if is_whole(&shown, &untracked) { vec![(1, doc.len_lines().max(1))] } else { hunks.get(&shown).cloned().unwrap_or_default() };
        if ranges.is_empty() {
            continue;
        }
        let uri = lsp::path_to_uri(path);
        let result = match session.ask("textDocument/documentSymbol", |_| json!({ "textDocument": { "uri": uri } }), || Pending::References) {
            Ok(r) => r,
            Err(e) => {
                lsp.notes.push(format!("{shown}: symbols: {e}"));
                continue;
            }
        };
        let syms = parse_symbols(&result);
        for i in changed_functions(&syms, &ranges) {
            changed.push((path.clone(), syms[i].clone()));
        }
    }
    changed.sort_by(|a, b| (&a.0, a.1.start).cmp(&(&b.0, b.1.start)));
    lsp.functions = changed.len();
    lsp.skipped = changed.iter().skip(MAX_FUNCTIONS).map(|(p, s)| format!("{} ({}:{})", s.name, rel(p, &top), s.name_line + 1)).collect();
    changed.truncate(MAX_FUNCTIONS);
    lsp.examined = changed.len();

    for (path, sym) in &changed {
        let session = sessions.for_path(path)?;
        let doc = session.doc(path)?;
        let mut at = lsp::from_position(&doc, &json!({ "line": sym.name_line, "character": sym.name_char }), session.utf8());
        if !sym.exact
            && let Some(found) = (sym.name_line..sym.end.min(doc.len_lines())).find_map(|l| name_in_line(&doc.line(l).to_string(), bare_name(&sym.name)).map(|c| doc.line_to_char(l) + c))
        {
            // A flat symbol list starts at the doc comment or `pub fn`, not at the name the call hierarchy needs.
            at = found;
        }
        let at_line = doc.char_to_line(at) + 1;
        let root = session.root.clone();
        let rows = match calls::tree(session, path, &doc, at, false, 1) {
            Ok(r) => r,
            Err(e) => {
                // Each one: a function whose callers were not looked at is not "no untested callers".
                lsp.notes.push(format!("callers of {} ({}:{}): {e}", sym.name, rel(path, &top), at_line));
                continue;
            }
        };
        let mut reached = 0;
        for r in rows.iter().filter(|r| r.depth > 0) {
            let caller_path = rel(&root.join(&r.path), &top);
            // A function calling itself (a retry) is not a caller to test.
            if r.name == sym.name && caller_path == rel(path, &top) {
                continue;
            }
            if is_covered(&caller_path, &a.covered) {
                reached += 1;
            } else {
                lsp.untested.push(Untested { function: sym.name.clone(), path: rel(path, &top), line: at_line, caller: r.name.clone(), caller_path, caller_line: r.line });
            }
        }
        if reached > 0 {
            lsp.reached.push(Reached { function: sym.name.clone(), path: rel(path, &top), line: at_line, count: reached });
        }
    }
    lsp.untested.dedup();
    Ok(Output { text: String::new(), json: lsp.to_json() })
}

/// The char column of `name` in `line` as a whole word, unless the line is a comment or an
/// attribute.
/// The name as written in the source: gopls calls a method `(*Store).Create` or `Store.Get`,
/// with its receiver; the source line says `Create`.
fn bare_name(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((_, last)) if !last.is_empty() && last.chars().all(|c| c.is_alphanumeric() || c == '_') => last,
        _ => name,
    }
}

pub fn name_in_line(line: &str, name: &str) -> Option<usize> {
    let t = line.trim_start();
    if ["//", "#", "/*", "*", "@"].iter().any(|p| t.starts_with(p)) {
        return None;
    }
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let chars: Vec<char> = line.chars().collect();
    let want: Vec<char> = name.chars().collect();
    if want.is_empty() || chars.len() < want.len() {
        return None;
    }
    (0..=chars.len() - want.len()).find(|&i| chars[i..i + want.len()] == want[..] && (i == 0 || !word(chars[i - 1])) && chars.get(i + want.len()).is_none_or(|c| !word(*c)))
}

/// A test file by its name: JS/TS `.test.`/`.spec.`/`__tests__/`, Python `test_*.py`, Go
/// `_test.go`.
fn is_test_source(rel: &str) -> bool {
    rel.ends_with("_test.go") || Language::detect(Path::new(rel)).is_some_and(|l| testcli::is_test_file(l, rel))
}

fn rel(path: &Path, top: &Path) -> String {
    path.strip_prefix(top).unwrap_or(path).display().to_string()
}

// ---- running it ----

/// Each tracked file that differs from the index, with when it was last written and its size.
fn modified(top: &Path) -> HashMap<String, Option<(std::time::SystemTime, u64)>> {
    let list = testcli::git(top, &["ls-files", "-m", "-z"]).unwrap_or_default();
    list.split('\0')
        .filter(|f| !f.is_empty())
        .map(|f| (f.to_string(), std::fs::metadata(top.join(f)).ok().and_then(|m| Some((m.modified().ok()?, m.len())))))
        .collect()
}

/// The tracked files modified between `before` and `after` the test run.
fn written_by_run(before: &HashMap<String, Option<(std::time::SystemTime, u64)>>, after: &HashMap<String, Option<(std::time::SystemTime, u64)>>) -> Vec<String> {
    let mut out: Vec<String> = after.iter().filter(|(f, stamp)| before.get(*f) != Some(*stamp)).map(|(f, _)| f.clone()).collect();
    out.sort();
    out
}

/// Runs the tests here and asks the servers (the daemon, else `sessions`).
pub fn run(base: Option<&str>, dir: Option<&Path>, related: bool, timeout: Duration, local: bool, sessions: &mut Sessions) -> Result<Report, String> {
    let (top, files) = testcli::changed_files(base, dir)?;
    if files.is_empty() {
        return Ok(Report { files, lsp: Lsp::default(), tests: Changed { files: Vec::new(), outcomes: Vec::new(), untested: Vec::new() }, shapes: Vec::new(), related: Vec::new(), written: Vec::new(), reached: Vec::new() });
    }
    // The JS/TS test files that run, and what they reach: through imports, and through the
    // file routes their URLs name (an e2e test opening /panel/x runs that page). The files
    // they reach count as run, so their callers are not listed as untested. Without
    // --related only the changed test files count; with it, every test file that imports a
    // changed file (up to 5 imports away) is also run.
    let related = crate::related::find(&top, &files, |f| {
        // A test file counts when a runner's config includes it (a Playwright spec under
        // another config's folder is not run by `playwright test`).
        let path = top.join(f);
        let root = crate::cli::project_root(&path);
        (related || files.iter().any(|c| c == f))
            && Language::detect(&path).is_some_and(|l| testcli::is_test_file(l, f))
            && crate::jsrunner::runner_for(&root, path.strip_prefix(&root).unwrap_or(&path)).is_ok()
    });
    let mut to_run = files.clone();
    to_run.extend(related.tests.iter().cloned());
    let before = modified(&top);
    let mut tests = testcli::run_files(&top, &to_run, timeout);
    let written = written_by_run(&before, &modified(&top));
    tests.untested.retain(|f| !related.tested.contains(f));
    let mut reached: Vec<String> = Vec::new();
    for f in related.reached.iter().chain(&related.tested) {
        if !tests.files.contains(f) && !reached.contains(f) {
            reached.push(f.clone());
        }
    }
    let mut list: Vec<String> = files.iter().filter(|f| Language::detect(Path::new(f)).and_then(lsp::spec_for).is_some()).map(|f| top.join(f).display().to_string()).collect();
    let mut lsp = Lsp::default();
    if !list.is_empty() {
        if let Some(b) = base {
            list.extend(["--base".to_string(), b.to_string()]);
        }
        for c in tests.files.iter().chain(&reached) {
            list.extend(["--covered".to_string(), c.clone()]);
        }
        if local {
            list.push("--no-daemon".to_string());
        }
        let answer = match crate::daemon::ask("verify", &list) {
            Some(a) => a,
            None => query::args(&list).and_then(|a| query::answer("verify", &a, sessions)),
        };
        match answer {
            Ok(out) => lsp = Lsp::from_json(&out.json),
            Err(e) => lsp.notes.push(format!("language servers: {e}")),
        }
    }
    // An unreadable shape is reported by `codeos shape check`; verify goes on without it.
    let shapes = crate::shape::check(&top, &[]).unwrap_or_default();
    Ok(Report { files, lsp, tests, shapes, related: related.tests, written, reached })
}

// ---- output ----

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The first line: the verdict and the counts.
pub fn headline(r: &Report) -> String {
    if r.files.is_empty() {
        return "VERIFY PASSED  nothing changed".into();
    }
    let verdict = if r.passed() { "PASSED" } else { "FAILED" };
    let runs = r.tests.outcomes.len();
    let failed = r.tests.outcomes.iter().filter(|o| !o.passed).count();
    let tests = if runs == 0 {
        "no tests".to_string()
    } else if failed == 0 {
        format!("{} passed", plural(runs, "test run", "test runs"))
    } else {
        format!("{failed} of {} failed", plural(runs, "test run", "test runs"))
    };
    let without = if r.tests.untested.is_empty() { String::new() } else { format!(", {} without tests", plural(r.tests.untested.len(), "file", "files")) };
    let differ = r.shapes.iter().filter(|s| !s.passed()).count();
    let shapes = match (r.shapes.len(), differ) {
        (0, _) => String::new(),
        (n, 0) => format!(", {} matching", plural(n, "shape", "shapes")),
        (n, d) => format!(", {d} of {} differing", plural(n, "shape", "shapes")),
    };
    format!(
        "VERIFY {verdict}  {}, {}, {}, {tests}{without}{shapes}, {}",
        plural(r.files.len(), "file", "files"),
        plural(r.lsp.errors(), "error", "errors"),
        plural(r.lsp.warnings(), "warning", "warnings"),
        plural(r.lsp.untested.len(), "untested caller", "untested callers"),
    )
}

fn section(body: &str) -> String {
    if body.is_empty() { "  (none)\n".to_string() } else { body.lines().map(|l| if l.is_empty() { "\n".to_string() } else { format!("  {l}\n") }).collect() }
}

/// Untested callers shown for one function before the rest are counted (all with --verbose).
const CALLERS_SHOWN: usize = 5;

/// The Tests section: the verdict of the runs, each run by name, the failures, then the source
/// files the tests reached (counted as run) as a count, listed with --verbose.
fn tests_text(r: &Report, verbose: bool) -> String {
    let t = &r.tests;
    let mut out = String::new();
    if t.outcomes.is_empty() || (t.passed() && t.outcomes.iter().all(|o| o.no_tests)) {
        out.push_str(&format!("{}\n", testcli::changed_summary(&t.outcomes, &[])));
    } else {
        let failed = t.outcomes.iter().filter(|o| !o.passed).count();
        let seconds: f64 = t.outcomes.iter().map(|o| o.seconds).sum();
        let runs = plural(t.outcomes.len(), "run", "runs");
        out.push_str(&if failed == 0 { format!("PASSED {runs} in {seconds:.1} s\n") } else { format!("FAILED {failed} of {runs} in {seconds:.1} s\n") });
        for o in &t.outcomes {
            out.push_str(&format!("  {} {} in {:.1} s\n", if o.passed { "PASSED" } else { "FAILED" }, o.label, o.seconds));
        }
    }
    if !t.untested.is_empty() {
        out.push_str(&format!("Without tests (warning): {}\n", t.untested.join(", ")));
    }
    for o in t.outcomes.iter().filter(|o| !o.passed) {
        out.push('\n');
        out.push_str(&testcli::text(o));
    }
    if !r.reached.is_empty() {
        let what = plural(r.reached.len(), "source file", "source files");
        if verbose {
            out.push_str(&format!("Reached by the tests, so counted as run: {what}\n"));
            for f in &r.reached {
                out.push_str(&format!("  {f}\n"));
            }
        } else {
            out.push_str(&format!("Reached by the tests, so counted as run: {what} (--verbose lists them)\n"));
        }
    }
    out
}

/// The Untested callers section, by changed function: how many callers the tests did not
/// reach and how many they did, then the first few unreached (all with --verbose).
fn callers_text(lsp: &Lsp, verbose: bool) -> String {
    let mut out = String::new();
    let mut seen: Vec<(&str, &str, usize)> = Vec::new();
    for u in &lsp.untested {
        let key = (u.function.as_str(), u.path.as_str(), u.line);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let callers: Vec<&Untested> = lsp.untested.iter().filter(|v| (v.function.as_str(), v.path.as_str(), v.line) == key).collect();
        let reached = lsp.reached.iter().find(|r| (r.function.as_str(), r.path.as_str(), r.line) == key).map_or(0, |r| r.count);
        let counts = if reached > 0 { format!("{} not reached, {reached} reached", callers.len()) } else { plural(callers.len(), "caller not reached", "callers not reached") };
        out.push_str(&format!("{} ({}:{}): {counts}\n", u.function, u.path, u.line));
        let shown = if verbose { callers.len() } else { CALLERS_SHOWN.min(callers.len()) };
        for c in &callers[..shown] {
            out.push_str(&format!("  {}:{}  {}\n", c.caller_path, c.caller_line, c.caller));
        }
        if shown < callers.len() {
            out.push_str(&format!("  ... {} more (--verbose lists them)\n", callers.len() - shown));
        }
    }
    out
}

pub fn text(r: &Report, verbose: bool) -> String {
    let mut out = format!("{}\n", headline(r));
    if r.files.is_empty() {
        return out;
    }
    if verbose {
        out.push_str(&format!("\nChanged files ({})\n", r.files.len()));
        out.push_str(&section(&r.files.iter().map(|f| format!("{f}\n")).collect::<String>()));
    }
    out.push_str("\nDiagnostics\n");
    let mut diags = String::new();
    for d in &r.lsp.diagnostics {
        diags.push_str(&format!("{}:{}:{}  {}  {}\n{}", d.path, d.line, d.column, d.severity, d.message, d.rendered));
        if !d.rendered.is_empty() {
            diags.push('\n');
        }
    }
    for n in &r.lsp.notes {
        diags.push_str(&format!("(not checked) {n}\n"));
    }
    out.push_str(&section(diags.trim_end()));
    out.push_str("\nTests\n");
    out.push_str(&section(&tests_text(r, verbose)));
    if !r.related.is_empty() {
        out.push_str(&format!("  (--related: also ran {}, which import a changed file)\n", r.related.join(", ")));
    }
    if !r.written.is_empty() {
        out.push_str(&format!("  (the test run modified {}: check before git add)\n", plural(r.written.len(), "tracked file", "tracked files")));
        for f in &r.written {
            out.push_str(&format!("    {f}\n"));
        }
    }
    if !r.shapes.is_empty() {
        out.push_str("\nShapes\n");
        out.push_str(&section(&crate::shape::text(&r.shapes)));
    }
    out.push_str("\nUntested callers\n");
    out.push_str(&section(&callers_text(&r.lsp, verbose)));
    if r.lsp.functions > r.lsp.examined {
        let which = if r.lsp.skipped.is_empty() { String::new() } else { format!("; not examined: {}", r.lsp.skipped.join(", ")) };
        out.push_str(&format!("  (capped: callers of {} of {} changed functions examined{which})\n", r.lsp.examined, r.lsp.functions));
    }
    out
}

pub fn json(r: &Report) -> Value {
    let mut v = r.lsp.to_json();
    v["ok"] = json!(true);
    v["passed"] = json!(r.passed());
    v["files"] = json!(r.files);
    v["errors"] = json!(r.lsp.errors());
    v["warnings"] = json!(r.lsp.warnings());
    v["capped"] = json!(r.lsp.functions > r.lsp.examined);
    v["tests"] = testcli::changed_json(&r.tests);
    v["shapes"] = crate::shape::json(&r.shapes)["shapes"].clone();
    v["related"] = json!(r.related);
    v["written_by_tests"] = json!(r.written);
    v["reached_files"] = json!(r.reached);
    v
}

/// `codeos verify ...`; the exit code.
pub fn cli(args: &[String]) -> i32 {
    let mut as_json = false;
    let mut timeout = Duration::from_secs(600);
    let mut base: Option<String> = None;
    let mut local = false;
    let mut related = false;
    let mut verbose = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => as_json = true,
            "--verbose" | "-v" => verbose = true,
            "--no-daemon" => local = true,
            "--related" => related = true,
            "--base" => match it.next() {
                Some(b) => base = Some(b.clone()),
                None => {
                    eprintln!("codeos verify: --base needs a git ref\n\n{USAGE}");
                    return 2;
                }
            },
            "--timeout" => match it.next().and_then(|v| v.parse().ok()) {
                Some(s) => timeout = Duration::from_secs(s),
                None => {
                    eprintln!("codeos verify: --timeout needs seconds\n\n{USAGE}");
                    return 2;
                }
            },
            "-h" | "--help" => {
                println!("{USAGE}");
                return 0;
            }
            other => {
                eprintln!("codeos verify: unexpected {other}\n\n{USAGE}");
                return 2;
            }
        }
    }
    match run(base.as_deref(), None, related, timeout, local, &mut Sessions::default()) {
        Ok(r) => {
            if as_json {
                println!("{}", json(&r));
            } else {
                print!("{}", text(&r, verbose));
            }
            if r.passed() { 0 } else { 1 }
        }
        Err(e) => {
            if as_json {
                println!("{}", json!({ "ok": false, "error": e }));
            } else {
                eprintln!("codeos verify: {e}");
            }
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testcli::Outcome;

    const DIFF: &str = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -3 +3 @@ fn x\n-old\n+new\n@@ -10,2 +10,3 @@\n-a\n-b\n+c\n+d\n+e\n@@ -20,2 +22,0 @@\n-gone\n-gone\ndiff --git a/old.rs b/old.rs\ndeleted file mode 100644\n--- a/old.rs\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-x\n-y\n";

    #[test]
    fn a_server_failing_on_the_file_is_not_a_code_error() {
        assert!(server_failure("Error decoding result: failed to decode Protobuf message: AlterTableCmd.subtype: Node.node: RawStmt.stmt: ParseResult.stmts: invalid wire type: LengthDelimited (expected Varint)"));
        assert!(server_failure("thread 'main' panicked at src/x.rs:1:1"));
        assert!(!server_failure("syntax error at or near \"ALTR\""));
        assert!(!server_failure("mismatched types"));
    }

    #[test]
    fn diff_hunks_become_line_ranges() {
        assert_eq!(diff_ranges(DIFF, true), vec![("src/a.rs".to_string(), vec![(3, 3), (10, 12), (22, 22)])]);
        assert!(diff_ranges("", true).is_empty());
    }

    fn sym(name: &str, function: bool, start: usize, end: usize) -> Sym {
        Sym { name: name.into(), function, start, end, name_line: start - 1, name_char: 3, exact: true }
    }

    #[test]
    fn changed_lines_map_to_the_innermost_function() {
        let syms = vec![sym("Shop", false, 1, 40), sym("outer", true, 2, 20), sym("inner", true, 5, 8), sym("other", true, 22, 30)];
        // Inside inner only: outer is not listed.
        assert_eq!(changed_functions(&syms, &[(6, 6)]), vec![2]);
        // A line of outer outside inner too.
        assert_eq!(changed_functions(&syms, &[(6, 12)]), vec![1, 2]);
        // Across two functions, and a gap between them.
        assert_eq!(changed_functions(&syms, &[(19, 23)]), vec![1, 3]);
        // Outside every function (the type's own line).
        assert!(changed_functions(&syms, &[(1, 1), (21, 21), (35, 35)]).is_empty());
        assert!(changed_functions(&syms, &[]).is_empty());
    }

    #[test]
    fn symbols_parse_from_trees_and_flat_lists() {
        let tree = json!([{
            "name": "Shop", "kind": 23, "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 9, "character": 1 } },
            "selectionRange": { "start": { "line": 0, "character": 7 }, "end": { "line": 0, "character": 11 } },
            "children": [{
                "name": "total", "kind": 6, "range": { "start": { "line": 2, "character": 4 }, "end": { "line": 5, "character": 5 } },
                "selectionRange": { "start": { "line": 2, "character": 11 }, "end": { "line": 2, "character": 16 } },
            }],
        }]);
        let syms = parse_symbols(&tree);
        assert_eq!(syms.len(), 2);
        assert!(!syms[0].function);
        assert_eq!(syms[1], Sym { name: "total".into(), function: true, start: 3, end: 6, name_line: 2, name_char: 11, exact: true });
        let flat = json!([{ "name": "run", "kind": 12, "location": { "uri": "file:///p/a.go", "range": { "start": { "line": 4, "character": 0 }, "end": { "line": 7, "character": 1 } } } }]);
        assert_eq!(parse_symbols(&flat), vec![Sym { name: "run".into(), function: true, start: 5, end: 8, name_line: 4, name_char: 0, exact: false }]);
    }

    #[test]
    fn names_are_found_as_whole_words() {
        assert_eq!(name_in_line("pub fn total(a: i32) -> i32 {", "total"), Some(7));
        assert_eq!(name_in_line("fn subtotal() { total() }", "total"), Some(16));
        assert_eq!(name_in_line("x", "total"), None);
        // Go methods as gopls names them.
        assert_eq!(name_in_line("func (s *Store) Create(title string) (Task, error) {", bare_name("(*Store).Create")), Some(16));
        assert_eq!(bare_name("Store.Get"), "Get");
        assert_eq!(bare_name("total"), "total");
        assert_eq!(name_in_line("/// total of the cart", "total"), None);
        assert_eq!(name_in_line("#[inline] // total", "total"), None);
    }

    #[test]
    fn coverage_is_by_file_and_by_go_package() {
        let covered = vec!["src/a.rs".to_string(), "shop/shop_test.go".to_string()];
        assert!(is_covered("src/a.rs", &covered));
        assert!(!is_covered("src/b.rs", &covered));
        assert!(is_covered("shop/cart.go", &covered));
        assert!(!is_covered("other/cart.go", &covered));
        assert!(!is_covered("shop/x.rs", &covered));
    }

    fn outcome(passed: bool) -> Outcome {
        Outcome { label: "l".into(), command: "cargo test".into(), passed, note: None, no_tests: false, code: Some(0), seconds: 1.0, summary: None, failures: vec![], tail: vec![], tests: vec![], skipped: 0 }
    }

    fn diag(severity: &str) -> Diag {
        Diag { path: "src/a.rs".into(), line: 4, column: 9, severity: severity.into(), code: "E0308".into(), message: "mismatched types".into(), rendered: String::new() }
    }

    fn report(diags: Vec<Diag>, tests: Vec<bool>) -> Report {
        let outcomes = tests.into_iter().map(outcome).collect();
        Report { files: vec!["src/a.rs".into()], lsp: Lsp { diagnostics: diags, ..Lsp::default() }, tests: Changed { files: vec!["src/a.rs".into()], outcomes, untested: Vec::new() }, shapes: Vec::new(), related: Vec::new(), written: Vec::new(), reached: Vec::new() }
    }

    #[test]
    fn verdict_fails_on_errors_and_failed_tests_only() {
        assert!(report(vec![], vec![true]).passed());
        assert!(report(vec![], vec![]).passed());
        assert!(report(vec![diag("warning")], vec![true]).passed());
        assert!(!report(vec![diag("error")], vec![true]).passed());
        assert!(!report(vec![], vec![true, false]).passed());
        let mut r = report(vec![], vec![true]);
        r.lsp.untested.push(Untested { function: "f".into(), path: "a.rs".into(), line: 1, caller: "g".into(), caller_path: "b.rs".into(), caller_line: 2 });
        assert!(r.passed());
    }

    #[test]
    fn text_has_a_headline_and_three_sections() {
        let mut r = report(vec![diag("error"), diag("warning")], vec![true, false]);
        r.lsp.untested.push(Untested { function: "total".into(), path: "src/a.rs".into(), line: 3, caller: "main".into(), caller_path: "src/main.rs".into(), caller_line: 12 });
        r.lsp.functions = 25;
        r.lsp.examined = 20;
        let t = text(&r, false);
        assert!(t.starts_with("VERIFY FAILED  1 file, 1 error, 1 warning, 1 of 2 test runs failed, 1 untested caller\n"), "{t}");
        assert!(t.contains("\nDiagnostics\n  src/a.rs:4:9  error  mismatched types\n  src/a.rs:4:9  warning  mismatched types\n"));
        assert!(t.contains("\nTests\n  FAILED 1 of 2 runs"));
        assert!(t.contains("\nUntested callers\n  total (src/a.rs:3): 1 caller not reached\n    src/main.rs:12  main\n"), "{t}");
        assert!(t.contains("(capped: callers of 20 of 25 changed functions examined)"));
        let clean = text(&report(vec![], vec![true]), false);
        assert!(clean.starts_with("VERIFY PASSED  1 file, 0 errors, 0 warnings, 1 test run passed, 0 untested callers\n"));
        assert!(clean.contains("\nDiagnostics\n  (none)\n"));
        assert!(clean.contains("\nUntested callers\n  (none)\n"));
        let nothing = Report { files: vec![], lsp: Lsp::default(), tests: Changed { files: vec![], outcomes: vec![], untested: vec![] }, shapes: vec![], related: vec![], written: vec![], reached: vec![] };
        assert_eq!(text(&nothing, false), "VERIFY PASSED  nothing changed\n");
    }

    #[test]
    fn an_error_is_drawn_on_its_code_and_a_warning_is_a_line() {
        // spec: annotated-diagnostics.AC-012
        let mut error = diag("error");
        error.rendered = "  |\n4 | let x\n  |     ^\n".into();
        let r = report(vec![error, diag("warning")], vec![true]);
        let t = text(&r, false);
        assert!(t.contains("\nDiagnostics\n  src/a.rs:4:9  error  mismatched types\n    |\n  4 | let x\n    |     ^\n\n  src/a.rs:4:9  warning  mismatched types\n\nTests\n"), "{t}");
        // It crosses the daemon as JSON.
        assert_eq!(Lsp::from_json(&r.lsp.to_json()), r.lsp);
    }

    #[test]
    fn a_shared_function_shows_its_counts_and_the_first_callers_and_runs_are_named() {
        let mut r = report(vec![], vec![true, true]);
        r.tests.outcomes[0].label = "vitest tests/unit/nav-match.test.ts".into();
        r.tests.outcomes[1].label = "playwright tests/e2e/nav-active.spec.ts".into();
        r.reached = vec!["src/routes/a.tsx".into(), "src/components/sidebar.tsx".into()];
        for i in 0..24 {
            r.lsp.untested.push(Untested { function: "PageHeader".into(), path: "src/page-header.tsx".into(), line: 5, caller: format!("Page{i}"), caller_path: format!("src/routes/p{i}.tsx"), caller_line: 9 });
        }
        r.lsp.reached.push(Reached { function: "PageHeader".into(), path: "src/page-header.tsx".into(), line: 5, count: 12 });
        r.lsp.functions = 21;
        r.lsp.examined = 20;
        r.lsp.skipped = vec!["formatDate (src/date.ts:3)".into()];
        let t = text(&r, false);
        // The runs by name; the reached files a count, not mixed into the runs.
        assert!(t.contains("\nTests\n  PASSED 2 runs in 2.0 s\n    PASSED vitest tests/unit/nav-match.test.ts in 1.0 s\n    PASSED playwright tests/e2e/nav-active.spec.ts in 1.0 s\n"), "{t}");
        assert!(t.contains("  Reached by the tests, so counted as run: 2 source files (--verbose lists them)\n"), "{t}");
        assert!(!t.contains("src/routes/a.tsx"), "{t}");
        // One function, its counts, 5 callers, the rest counted; the skipped function named.
        assert!(t.contains("\nUntested callers\n  PageHeader (src/page-header.tsx:5): 24 not reached, 12 reached\n    src/routes/p0.tsx:9  Page0\n"), "{t}");
        assert!(t.contains("    src/routes/p4.tsx:9  Page4\n    ... 19 more (--verbose lists them)\n"), "{t}");
        assert!(!t.contains("Page5\n"), "{t}");
        assert!(t.contains("(capped: callers of 20 of 21 changed functions examined; not examined: formatDate (src/date.ts:3))"), "{t}");
        // --verbose: the changed files, the reached files and every caller.
        let v = text(&r, true);
        assert!(v.contains("\nChanged files (1)\n  src/a.rs\n"), "{v}");
        assert!(v.contains("Reached by the tests, so counted as run: 2 source files\n    src/routes/a.tsx\n"), "{v}");
        assert!(v.contains("Page23\n") && !v.contains("more (--verbose"), "{v}");
        // JSON keeps them apart too, and the server half's fields round trip.
        let j = json(&r);
        assert_eq!(j["reached_files"][1], "src/components/sidebar.tsx");
        assert_eq!(Lsp::from_json(&r.lsp.to_json()), r.lsp);
    }

    #[test]
    fn a_differing_shape_fails_verify() {
        let mut r = report(vec![], vec![true]);
        r.shapes.push(crate::shape::Checked { name: "tasks".into(), command: "sh t.sh".into(), error: None, diff: vec![(3, '+', "  \"due\": \"x\"".into())], start: None });
        assert!(!r.passed());
        let t = text(&r, false);
        assert!(t.starts_with("VERIFY FAILED  1 file, 0 errors, 0 warnings, 1 test run passed, 1 of 1 shape differing, 0 untested callers\n"), "{t}");
        assert!(t.contains("\nShapes\n  SHAPE FAILED  1 of 1 differ\n"), "{t}");
        r.shapes[0].diff.clear();
        assert!(r.passed() && text(&r, false).contains(", 1 shape matching,"));
    }

    #[test]
    fn a_changed_file_without_tests_is_a_warning() {
        let mut r = report(vec![], vec![true]);
        r.files.push("shipping/shipping.go".into());
        r.tests.untested.push("shipping/shipping.go".into());
        assert!(r.passed());
        let t = text(&r, false);
        assert!(t.starts_with("VERIFY PASSED  2 files, 0 errors, 0 warnings, 1 test run passed, 1 file without tests, 0 untested callers\n"), "{t}");
        assert!(t.contains("Without tests (warning): shipping/shipping.go\n"), "{t}");
        assert_eq!(json(&r)["tests"]["untested_files"][0], "shipping/shipping.go");
        // Only an untested file: nothing ran, still not a failure.
        let mut only = report(vec![], vec![]);
        only.tests.untested.push("a.go".into());
        assert!(only.passed() && text(&only, false).contains("1 file without tests"));
    }

    #[test]
    fn test_files_are_known_by_their_names() {
        assert!(is_test_source("tests/unit/nav-match.test.ts"));
        assert!(is_test_source("tests/e2e/nav-active.spec.ts"));
        assert!(is_test_source("src/__tests__/a.tsx"));
        assert!(is_test_source("tests/test_api.py"));
        assert!(is_test_source("store/store_test.go"));
        assert!(!is_test_source("src/components/layout/page-header.tsx"));
        assert!(!is_test_source("store/store.go"));
        assert!(!is_test_source("src/verify.rs"));
    }

    #[test]
    fn json_has_the_verdict_and_round_trips() {
        let mut r = report(vec![diag("error")], vec![true]);
        r.lsp.untested.push(Untested { function: "total".into(), path: "src/a.rs".into(), line: 3, caller: "main".into(), caller_path: "src/main.rs".into(), caller_line: 12 });
        let j = json(&r);
        assert_eq!(j["ok"], true);
        assert_eq!(j["passed"], false);
        assert_eq!(j["files"][0], "src/a.rs");
        assert_eq!(j["diagnostics"][0]["severity"], "error");
        assert_eq!(j["untested_callers"][0]["caller_path"], "src/main.rs");
        assert_eq!(j["tests"]["passed"], true);
        assert_eq!(j["tests"]["runs"].as_array().unwrap().len(), 1);
        assert_eq!(Lsp::from_json(&r.lsp.to_json()), r.lsp);
    }
}
