//! `codeos format <file>... [--changed] [--base <ref>]`: formats files the way the editor's
//! Format Document does, or with `--changed` only the lines changed against git, so an agent
//! never reformats code it did not write (specs/format-changed.md).
//!
//! Whole file: the file's external formatters (`src/format.rs`), else the language server's
//! `textDocument/formatting`. Changed lines: one `textDocument/rangeFormatting` per changed
//! range, all asked against the file as it was and applied last range first. A server that
//! does not offer range formatting is said so and the file is left alone: there is no
//! fallback to the whole file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ropey::Rope;
use serde_json::{Value, json};

use crate::cli::{Sessions, full_path, project_root};
use crate::file::{File, Indent};
use crate::lsp::{self, Pending, TextEdit};
use crate::query::Output;
use crate::syntax::Language;
use crate::{format, testcli, verify};

/// What happened to one file.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Saved, with the changed lines (1-based, inclusive, in the new text).
    Formatted(Vec<(usize, usize)>),
    Already,
    /// `--changed` and git shows no changed line in the file.
    NoChanged,
    Failed(String),
}

use verify::Changes;

/// `codeos format`: formats each of `files` and reports each.
pub fn query(sessions: &mut Sessions, files: &[String], changed: bool, base: Option<&str>) -> Result<Output, String> {
    if files.is_empty() {
        return Err(format!("give at least one file\n\n{}", crate::query::USAGE));
    }
    if base.is_some() && !changed {
        return Err("--base needs --changed".into());
    }
    let config = crate::config::Config::load();
    let mut repos: HashMap<PathBuf, Result<Changes, String>> = HashMap::new();
    let mut results: Vec<(String, Outcome)> = Vec::new();
    for f in files {
        let (shown, outcome) = match full_path(f) {
            Ok(path) => {
                let root = project_root(&path);
                let shown = path.strip_prefix(&root).unwrap_or(&path).display().to_string();
                let outcome = match one(sessions, &path, changed.then_some(base), &mut repos, &config) {
                    Ok(o) => o,
                    Err(e) => Outcome::Failed(e),
                };
                (shown, outcome)
            }
            Err(e) => (f.clone(), Outcome::Failed(e)),
        };
        results.push((shown, outcome));
    }
    Ok(report(&results))
}

/// Formats one file. `changed` is None for the whole file, else the `--base` (maybe none).
fn one(sessions: &mut Sessions, path: &Path, changed: Option<Option<&str>>, repos: &mut HashMap<PathBuf, Result<Changes, String>>, config: &crate::config::Config) -> Result<Outcome, String> {
    let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let old = file.text.to_string();
    let new = match changed {
        None => whole(sessions, path, &old, file.indent, config)?,
        Some(base) => {
            let ranges = match changed_ranges(path, base, &file.text, repos)? {
                r if r.is_empty() => return Ok(Outcome::NoChanged),
                r => r,
            };
            by_range(sessions, path, file.indent, &ranges)?
        }
    };
    if new == old {
        return Ok(Outcome::Already);
    }
    crate::symedit::write_atomic(path, &new)?;
    Ok(Outcome::Formatted(new_ranges(&format::line_edits(&old, &new))))
}

/// The lines of `path` (1-based, inclusive ranges) that git shows changed against `base` (HEAD
/// when none), uncommitted changes included; the whole file when git does not track it.
fn changed_ranges(path: &Path, base: Option<&str>, text: &Rope, repos: &mut HashMap<PathBuf, Result<Changes, String>>) -> Result<Vec<(usize, usize)>, String> {
    let dir = path.parent().ok_or("no folder")?;
    let top = testcli::git(dir, &["rev-parse", "--show-toplevel"]).map_err(|_| format!("{} is not inside a git repository", path.display()))?;
    let top = std::fs::canonicalize(top.trim()).map_err(|e| e.to_string())?;
    let rel = path.strip_prefix(&top).map_err(|_| format!("{} is outside its repository", path.display()))?.to_string_lossy().into_owned();
    let (hunks, untracked) = match repos.entry(top.clone()).or_insert_with(|| verify::changed_lines(&top, base, false)) {
        Ok(c) => c,
        Err(e) => return Err(e.clone()),
    };
    if verify::is_whole(&rel, untracked) {
        let lines = text.len_lines() - usize::from(text.len_chars() > 0 && text.char(text.len_chars() - 1) == '\n');
        return Ok(if lines == 0 { Vec::new() } else { vec![(1, lines)] });
    }
    Ok(hunks.get(&rel).cloned().unwrap_or_default())
}

/// The options a server formats with: the file's own indent.
fn options(indent: Indent) -> Value {
    let (tab_size, spaces) = match indent {
        Indent::Spaces(n) => (n, true),
        Indent::Tabs => (4, false),
    };
    json!({ "tabSize": tab_size, "insertSpaces": spaces, "trimTrailingWhitespace": true, "insertFinalNewline": true })
}

/// Whether the server's answer to initialize offers `provider`.
fn offers(capabilities: &Value, provider: &str) -> bool {
    !capabilities[provider].is_null() && capabilities[provider] != false
}

/// The whole file formatted, as the editor does: its external formatters when one is
/// installed, else the language server.
fn whole(sessions: &mut Sessions, path: &Path, old: &str, indent: Indent, config: &crate::config::Config) -> Result<String, String> {
    if let Some(language) = Language::detect(path) {
        let root = project_root(path);
        let commands = format::commands(language, path, &root, &config.quality.format);
        if !commands.is_empty() {
            return format::run(&commands, old, &root);
        }
    }
    let session = sessions.for_path(path)?;
    session.initialized()?;
    if !offers(session.capabilities(), "documentFormattingProvider") {
        return Err(format!("{} does not format", session.program));
    }
    let text = session.doc(path)?;
    let uri = lsp::path_to_uri(path);
    let result = session.ask("textDocument/formatting", |_| json!({ "textDocument": { "uri": uri }, "options": options(indent) }), || Pending::References)?;
    apply(&text, &lsp::text_edits(&result), session.utf8())
}

/// The file with only its `ranges` (1-based, inclusive lines) formatted by the language
/// server: one request per range against the file as it is, the edits applied last first.
/// An edit that reaches outside the ranges is dropped.
fn by_range(sessions: &mut Sessions, path: &Path, indent: Indent, ranges: &[(usize, usize)]) -> Result<String, String> {
    let session = sessions.for_path(path)?;
    session.initialized()?;
    if !offers(session.capabilities(), "documentRangeFormattingProvider") {
        return Err(format!("{} does not format ranges, so the changed lines are not formatted and nothing was changed", session.program));
    }
    let text = session.doc(path)?;
    let uri = lsp::path_to_uri(path);
    let mut edits: Vec<TextEdit> = Vec::new();
    for &(first, last) in ranges.iter().rev() {
        let end = if last < text.len_lines() { text.line_to_char(last) } else { text.len_chars() };
        let start = text.line_to_char(first - 1);
        let result = session.ask(
            "textDocument/rangeFormatting",
            |utf8| json!({ "textDocument": { "uri": uri }, "range": { "start": lsp::to_position(&text, start, utf8), "end": lsp::to_position(&text, end, utf8) }, "options": options(indent) }),
            || Pending::References,
        )?;
        edits.extend(lsp::text_edits(&result));
    }
    let edits = inside(&text, edits, ranges, session.utf8());
    apply(&text, &edits, session.utf8())
}

/// The edits that lie within `ranges`, without the ones that overlap an earlier edit or
/// change nothing.
fn inside(text: &Rope, edits: Vec<TextEdit>, ranges: &[(usize, usize)], utf8: bool) -> Vec<TextEdit> {
    let mut found: Vec<(usize, usize, TextEdit)> = edits
        .into_iter()
        .filter_map(|e| {
            let start = lsp::from_position(text, &e.start, utf8);
            let end = lsp::from_position(text, &e.end, utf8).max(start);
            // The last line an edit touches: one ending at a line's start stops on the line before.
            let first = text.char_to_line(start) + 1;
            let last = if end > start && end == text.line_to_char(text.char_to_line(end)) { text.char_to_line(end) } else { text.char_to_line(end) + 1 };
            let within = ranges.iter().any(|&(a, b)| a <= first && last.max(first) <= b);
            let same = text.slice(start..end) == e.text.as_str();
            (within && !same).then_some((start, end, e))
        })
        .collect();
    found.sort_by_key(|(s, e, _)| (*s, *e));
    let mut kept: Vec<(usize, usize, TextEdit)> = Vec::new();
    for f in found {
        if kept.last().is_none_or(|k| k.1 <= f.0 && !(k.0 == f.0 && k.1 == f.1)) {
            kept.push(f);
        }
    }
    kept.into_iter().map(|(_, _, e)| e).collect()
}

/// `text` with `edits` applied, last first so earlier positions stay valid.
fn apply(text: &Rope, edits: &[TextEdit], utf8: bool) -> Result<String, String> {
    let mut out = text.clone();
    lsp::apply_edits(&mut out, edits, utf8);
    Ok(out.to_string())
}

/// The lines of the new text that `line_edits` replaced or inserted (1-based, inclusive).
pub fn new_ranges(edits: &[(usize, usize, String)]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut delta: isize = 0;
    for (start, len, text) in edits {
        let count = text.split_inclusive('\n').count();
        let first = (*start as isize + delta) as usize + 1;
        if count > 0 {
            match out.last_mut() {
                Some(last) if last.1 + 1 >= first => last.1 = first + count - 1,
                _ => out.push((first, first + count - 1)),
            }
        }
        delta += count as isize - *len as isize;
    }
    out
}

/// `3-5, 9`
fn lines_text(ranges: &[(usize, usize)]) -> String {
    ranges.iter().map(|&(a, b)| if a == b { a.to_string() } else { format!("{a}-{b}") }).collect::<Vec<_>>().join(", ")
}

/// What each file got, as lines of text and as JSON. `ok` is false when any file failed.
pub fn report(results: &[(String, Outcome)]) -> Output {
    let mut text = String::new();
    let mut files = Vec::new();
    for (path, outcome) in results {
        let (line, status, lines, error) = match outcome {
            Outcome::Formatted(r) if r.is_empty() => ("formatted".to_string(), "formatted", json!([]), Value::Null),
            Outcome::Formatted(r) => (format!("formatted lines {}", lines_text(r)), "formatted", json!(r), Value::Null),
            Outcome::Already => ("already formatted".to_string(), "already formatted", json!([]), Value::Null),
            Outcome::NoChanged => ("no changed lines".to_string(), "no changed lines", json!([]), Value::Null),
            Outcome::Failed(e) => (format!("not formatted: {e}"), "failed", json!([]), json!(e)),
        };
        text.push_str(&format!("{path}  {line}\n"));
        files.push(json!({ "path": path, "status": status, "formatted": lines, "error": error }));
    }
    let ok = !results.iter().any(|(_, o)| matches!(o, Outcome::Failed(_)));
    Output { text, json: json!({ "ok": ok, "files": files }) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(sl: usize, sc: usize, el: usize, ec: usize, text: &str) -> TextEdit {
        TextEdit { start: json!({ "line": sl, "character": sc }), end: json!({ "line": el, "character": ec }), text: text.into() }
    }

    #[test]
    fn edited_lines_are_numbered_in_the_new_text() {
        let old = "a\nb\n  c\nd\ne\n";
        let new = "a\nb\nc\nd\nx\ny\ne\n";
        let edits = format::line_edits(old, new);
        assert_eq!(new_ranges(&edits), vec![(3, 3), (5, 6)]);
        assert_eq!(lines_text(&[(3, 3), (5, 6)]), "3, 5-6");
        assert!(new_ranges(&format::line_edits(new, new)).is_empty());
    }

    #[test]
    fn edits_outside_the_changed_lines_are_dropped() {
        let text = Rope::from_str("fn   a() {}\nfn   b() {}\nfn   c() {}\n");
        let edits = vec![edit(0, 0, 1, 0, "fn a() {}\n"), edit(1, 0, 2, 0, "fn b() {}\n"), edit(2, 0, 3, 0, "fn c() {}\n")];
        let kept = inside(&text, edits, &[(2, 2)], true);
        assert_eq!(kept.len(), 1);
        assert_eq!(apply(&text, &kept, true).unwrap(), "fn   a() {}\nfn b() {}\nfn   c() {}\n");
        // An edit that spans two lines of which one is outside does not count.
        let both = vec![edit(0, 0, 2, 0, "fn a() {}\nfn b() {}\n")];
        assert!(inside(&text, both, &[(2, 2)], true).is_empty());
    }

    #[test]
    fn two_ranges_are_edited_and_the_lines_between_stay() {
        let text = Rope::from_str("a  1\nb  2\nc  3\nd  4\ne  5\n");
        let edits = vec![edit(0, 0, 1, 0, "a 1\n"), edit(4, 0, 5, 0, "e 5\n"), edit(1, 0, 2, 0, "b 2\n")];
        let kept = inside(&text, edits, &[(1, 1), (5, 5)], true);
        assert_eq!(apply(&text, &kept, true).unwrap(), "a 1\nb  2\nc  3\nd  4\ne 5\n");
    }

    #[test]
    fn a_range_that_is_only_a_deletion_has_no_lines() {
        let diff = "+++ b/a.rs\n@@ -5,2 +4,0 @@\n-x\n-y\n@@ -9 +8 @@\n-q\n+r\n";
        assert_eq!(verify::diff_ranges(diff, false), vec![("a.rs".to_string(), vec![(8, 8)])]);
        assert_eq!(verify::diff_ranges(diff, true), vec![("a.rs".to_string(), vec![(4, 4), (8, 8)])]);
    }

    #[test]
    fn the_report_lists_each_file_and_fails_when_one_did() {
        let out = report(&[("a.rs".into(), Outcome::Formatted(vec![(3, 5), (9, 9)])), ("b.rs".into(), Outcome::Failed("no server".into())), ("c.rs".into(), Outcome::Already)]);
        assert_eq!(out.text, "a.rs  formatted lines 3-5, 9\nb.rs  not formatted: no server\nc.rs  already formatted\n");
        assert_eq!(out.json["ok"], false);
        assert_eq!(out.json["files"][0]["formatted"], json!([[3, 5], [9, 9]]));
        assert_eq!(out.json["files"][1]["error"], "no server");
        assert_eq!(report(&[("a.rs".into(), Outcome::NoChanged)]).json["ok"], true);
    }

    #[test]
    fn range_formatting_is_only_offered_when_the_server_says_so() {
        assert!(offers(&json!({ "documentRangeFormattingProvider": true }), "documentRangeFormattingProvider"));
        assert!(offers(&json!({ "documentRangeFormattingProvider": {} }), "documentRangeFormattingProvider"));
        assert!(!offers(&json!({ "documentRangeFormattingProvider": false }), "documentRangeFormattingProvider"));
        assert!(!offers(&json!({ "documentFormattingProvider": true }), "documentRangeFormattingProvider"));
    }
}
