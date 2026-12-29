//! `codeos problems`: every error and warning in the project in one call, like an IDE's
//! Problems view (specs/project-problems.md). A server that answers `workspace/diagnostic` is
//! asked once; for the others every source file of the project is opened in its server and the
//! diagnostics are collected as `codeos diagnostics` does (rust-analyzer's `cargo check`
//! results come with them: it pushes them for the whole crate once it has loaded).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::cli::{Sessions, full_path, project_root};
use crate::lsp::{self, Pending};
use crate::annotate_diag;
use crate::query::{Found, Output, Texts, collect_diagnostics, found_json, found_of, sort_found};
use crate::syntax::Language;

/// Problems listed; the count line still counts all of them.
pub const CAP: usize = 500;

/// Errors drawn on their code; the later ones are a line each.
const DRAWN: usize = 20;

/// The files of `dir` a language server can check, from the file list Go to File uses
/// (`.gitignore` honored, `.git` left out).
pub(crate) fn source_files(dir: &Path) -> Vec<PathBuf> {
    crate::palette::project_paths(dir).into_iter().filter(|p| Language::detect(p).and_then(lsp::spec_for).is_some()).collect()
}

/// Whether a server answers `workspace/diagnostic`, from its capabilities.
pub(crate) fn supports_workspace(capabilities: &Value) -> bool {
    capabilities["diagnosticProvider"]["workspaceDiagnostics"] == true
}

/// The files and diagnostics in a `workspace/diagnostic` report (`unchanged` items carry none).
pub(crate) fn workspace_items(report: &Value) -> Vec<(PathBuf, Vec<Value>)> {
    report["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["kind"] != "unchanged")
        .filter_map(|r| Some((lsp::uri_to_path(r["uri"].as_str()?)?, r["items"].as_array().cloned().unwrap_or_default())))
        .collect()
}

/// What `codeos problems` knows of one server and project while it opens files.
enum State {
    /// The server did not start; its files are skipped.
    Failed,
    /// The server reports the whole project; this file started it.
    Whole(PathBuf),
    /// The files opened in it, to be checked one by one.
    Files(Vec<PathBuf>),
}

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// The answer: the first `cap` problems as lines, the count line, and what was not checked.
pub(crate) fn render(found: &[Found], notes: &[String], servers: &[String], cap: usize) -> Output {
    let errors = found.iter().filter(|f| f.severity == "error").count();
    let warnings = found.iter().filter(|f| f.severity == "warning").count();
    let files = found.iter().map(|f| f.place.path.as_str()).collect::<BTreeSet<_>>().len();
    let shown = found.len().min(cap);
    // Drawn: the first errors of those listed.
    let mut drawings = annotate_diag::drawings(&found[..shown]);
    let mut drawn = 0;
    let mut left = 0;
    for (f, d) in found.iter().zip(&mut drawings) {
        if f.severity != "error" || drawn == DRAWN {
            left += usize::from(f.severity == "error" && !d.is_empty());
            d.clear();
        }
        drawn += usize::from(!d.is_empty());
    }
    let mut text = annotate_diag::text(&found[..shown], &drawings);
    if !drawings.last().is_none_or(String::is_empty) {
        text.push('\n');
    }
    text.push_str(&format!("{}, {} in {}\n", plural(errors, "error"), plural(warnings, "warning"), plural(files, "file")));
    if left > 0 {
        text.push_str(&format!("Only the first {DRAWN} errors are drawn: codeos diagnostics <file> draws the rest\n"));
    }
    if found.len() > cap {
        text.push_str(&format!("Showing the first {cap} of {} problems\n", found.len()));
    }
    for n in notes {
        text.push_str(&format!("not checked: {n}\n"));
    }
    let json = json!({
        "servers": servers,
        "errors": errors,
        "warnings": warnings,
        "files": files,
        "total": found.len(),
        "shown": shown,
        "truncated": found.len() > cap,
        "notes": notes,
        "problems": found.iter().zip(&drawings).map(|(f, d)| found_json(f, d)).collect::<Vec<_>>(),
    });
    Output { text, json }
}

/// Every error and warning under `dir` (the current folder by default), `severity` being
/// `error` or `warning` to list only those.
pub fn query(sessions: &mut Sessions, dir: Option<&str>, severity: Option<&str>) -> Result<Output, String> {
    let dir = full_path(dir.unwrap_or("."))?;
    if !dir.is_dir() {
        return Err(format!("{}: not a folder", dir.display()));
    }
    let files = source_files(&dir);
    if files.is_empty() {
        return Err(format!("no file with a language server in {}", dir.display()));
    }

    // Open the files, one state per server and project.
    let mut states: BTreeMap<(&'static str, PathBuf), State> = BTreeMap::new();
    let mut notes: BTreeSet<String> = BTreeSet::new();
    let mut unread = 0;
    let mut roots: HashMap<PathBuf, PathBuf> = HashMap::new();
    for path in files {
        let Some(spec) = Language::detect(&path).and_then(lsp::spec_for).map(|s| s.name) else { continue };
        let root = roots.entry(path.parent().unwrap_or(&dir).to_path_buf()).or_insert_with(|| project_root(&path)).clone();
        let key = (spec, root);
        if matches!(states.get(&key), Some(State::Failed | State::Whole(_))) {
            continue;
        }
        let session = match sessions.for_path(&path) {
            Ok(s) => s,
            Err(e) => {
                notes.insert(format!("{spec}: {e}"));
                states.insert(key, State::Failed);
                continue;
            }
        };
        if session.doc(&path).is_err() {
            unread += 1;
            continue;
        }
        match states.get_mut(&key) {
            Some(State::Files(list)) => list.push(path),
            _ => match session.loaded() {
                Ok(()) if supports_workspace(session.capabilities()) => {
                    states.insert(key, State::Whole(path));
                }
                Ok(()) => {
                    states.insert(key, State::Files(vec![path]));
                }
                Err(e) => {
                    notes.insert(format!("{spec}: {e}"));
                    states.insert(key, State::Failed);
                }
            },
        }
    }
    if unread > 0 {
        notes.insert(format!("{} could not be read", plural(unread, "file")));
    }
    if states.values().all(|s| matches!(s, State::Failed)) {
        return Err(notes.into_iter().collect::<Vec<_>>().join("\n"));
    }

    // Ask: the files of a server that has no project report one by one, per project.
    let mut raw: Vec<Found> = Vec::new();
    let mut servers: BTreeSet<String> = BTreeSet::new();
    let mut by_root: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
    let mut whole: Vec<(&str, PathBuf)> = Vec::new();
    for ((spec, root), state) in &states {
        match state {
            State::Files(list) => by_root.entry(root.clone()).or_default().extend(list.iter().map(|p| p.display().to_string())),
            State::Whole(first) => whole.push((spec, first.clone())),
            State::Failed => {}
        }
    }
    // A cold server (or a machine under load) can be quiet for a few seconds between loading
    // and its first check: wait for a longer quiet than `collect_diagnostics` does, once. A
    // warm server with nothing new is not waited for.
    for ((spec, root), state) in &states {
        if let State::Files(list) = state
            && let Err(e) = sessions.for_path(&list[0]).and_then(|s| s.settle(Duration::from_secs(8)))
        {
            notes.insert(format!("{spec}: {} {e}", root.display()));
        }
    }
    for (root, names) in by_root {
        match collect_diagnostics(sessions, &names) {
            Ok((list, names)) => {
                servers.extend(names);
                raw.extend(list);
            }
            Err(e) => {
                notes.insert(format!("{}: {e}", root.display()));
            }
        }
    }
    for (spec, first) in whole {
        match workspace_problems(sessions, &first) {
            Ok((program, list)) => {
                servers.insert(program);
                raw.extend(list);
            }
            Err(e) => {
                notes.insert(format!("{spec}: {e}"));
            }
        }
    }

    // Errors and warnings under dir, paths relative to it; a server failing is no finding.
    let mut found: Vec<Found> = Vec::new();
    for mut f in raw {
        if !matches!(f.severity, "error" | "warning") || severity.is_some_and(|s| s != f.severity) {
            continue;
        }
        if crate::verify::server_failure(&f.message) {
            notes.insert(format!("{}: {}", if f.source.is_empty() { "language server" } else { &f.source }, f.message.lines().next().unwrap_or("")));
            continue;
        }
        if f.rebase(&dir) {
            found.push(f);
        }
    }
    sort_found(&mut found);
    let notes: Vec<String> = notes.into_iter().collect();
    Ok(render(&found, &notes, &servers.into_iter().collect::<Vec<_>>(), CAP))
}

/// The server's `workspace/diagnostic` report for its project: the server's name and the
/// diagnostics, once it has loaded and its checks have gone quiet.
fn workspace_problems(sessions: &mut Sessions, first: &Path) -> Result<(String, Vec<Found>), String> {
    let session = sessions.for_path(first)?;
    session.settle(Duration::from_secs(3))?;
    let report = session.ask("workspace/diagnostic", |_| json!({ "previousResultIds": [] }), || Pending::References)?;
    let mut texts = Texts::new(session);
    let mut out = Vec::new();
    for (path, items) in workspace_items(&report) {
        out.extend(items.iter().filter(|d| !annotate_diag::repeats(d, &items)).map(|d| found_of(session, &mut texts, &path, d)));
    }
    Ok((session.program.clone(), out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::Place;

    fn found(path: &str, line: usize, severity: &'static str) -> Found {
        Found { place: Place { path: path.into(), line, column: 1, text: String::new() }, span: None, related: Vec::new(), root: PathBuf::new(), base: PathBuf::new(), file: PathBuf::new(), raw: Value::Null, severity, code: String::new(), source: "rustc".into(), message: format!("problem {line}") }
    }

    #[test]
    fn the_files_checked_are_the_go_to_file_list_with_a_language_server() {
        // spec: project-problems.AC-005
        let dir = std::env::temp_dir().join(format!("codeos-problems-files-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("build")).unwrap();
        std::fs::create_dir_all(dir.join("pkg")).unwrap();
        std::fs::write(dir.join(".gitignore"), "build/\n").unwrap();
        for f in ["main.go", "pkg/util.go", "build/gen.go", "notes.txt"] {
            std::fs::write(dir.join(f), "package x\n").unwrap();
        }
        let mut names: Vec<String> = source_files(&dir).iter().map(|p| p.strip_prefix(&dir).unwrap().display().to_string()).collect();
        std::fs::remove_dir_all(&dir).ok();
        names.sort();
        assert_eq!(names, ["main.go", "pkg/util.go"]);
    }

    #[test]
    fn more_than_500_problems_show_500_and_say_so() {
        // spec: project-problems.AC-006
        let many: Vec<Found> = (1..=600).map(|i| found("src/a.rs", i, if i % 2 == 0 { "error" } else { "warning" })).collect();
        let out = render(&many, &[], &[], CAP);
        let lines: Vec<&str> = out.text.lines().collect();
        assert_eq!(lines.len(), 502, "500 problems, the count line, the cut line");
        assert_eq!(lines[500], "300 errors, 300 warnings in 1 file");
        assert_eq!(lines[501], "Showing the first 500 of 600 problems");
        assert_eq!((out.json["total"].clone(), out.json["shown"].clone(), out.json["truncated"].clone()), (json!(600), json!(500), json!(true)));
        assert_eq!(out.json["problems"].as_array().unwrap().len(), 500);

        let few = render(&many[..500], &[], &[], CAP);
        assert!(!few.text.contains("Showing the first"), "{}", few.text);
        assert_eq!(few.json["truncated"], false);
    }

    #[test]
    fn the_first_20_errors_are_drawn_and_the_rest_are_lines() {
        // spec: annotated-diagnostics.AC-011
        let text = ropey::Rope::from_str("let x = 1;\n");
        let drawn = |i: usize, severity| Found { span: Some(crate::annotate_diag::Span { text: text.clone(), start: 4, end: 5 }), ..found("src/a.rs", i, severity) };
        let mut many: Vec<Found> = (1..=30).map(|i| drawn(i, "error")).collect();
        many.insert(0, drawn(1, "warning"));
        let out = render(&many, &[], &[], CAP);
        assert_eq!(out.text.matches("let x = 1;").count(), 20, "{}", out.text);
        assert_eq!(out.text.lines().filter(|l| l.starts_with("src/a.rs:")).count(), 31);
        assert!(out.text.ends_with("30 errors, 1 warning in 1 file\nOnly the first 20 errors are drawn: codeos diagnostics <file> draws the rest\n"), "{}", out.text);
        assert_eq!(out.json["problems"].as_array().unwrap().iter().filter(|p| p["rendered"].is_string()).count(), 20);

        let few = render(&many[1..3], &[], &[], CAP);
        assert!(!few.text.contains("Only the first") && few.text.ends_with("^\n\n2 errors, 0 warnings in 1 file\n"), "{}", few.text);
    }

    #[test]
    fn the_count_line_agrees_in_number() {
        // spec: project-problems.AC-001
        let out = render(&[found("src/util.rs", 3, "error"), found("src/util.rs", 5, "warning")], &[], &["rust-analyzer".into()], CAP);
        assert_eq!(out.text.lines().last(), Some("1 error, 1 warning in 1 file"));
        assert_eq!(render(&[], &[], &[], CAP).text, "0 errors, 0 warnings in 0 files\n");
        let two = render(&[found("a.go", 1, "error"), found("b.go", 1, "error")], &["go: boom".into()], &[], CAP);
        assert_eq!(two.text.lines().nth(2), Some("2 errors, 0 warnings in 2 files"));
        assert_eq!(two.text.lines().last(), Some("not checked: go: boom"));
    }

    #[test]
    fn a_server_with_a_project_report_is_asked_for_it_and_one_without_is_not() {
        // spec: project-problems.AC-008
        assert!(supports_workspace(&json!({ "diagnosticProvider": { "identifier": "x", "workspaceDiagnostics": true } })));
        // rust-analyzer's answer, and a server with no pull diagnostics (gopls).
        assert!(!supports_workspace(&json!({ "diagnosticProvider": { "identifier": "rust-analyzer", "workspaceDiagnostics": false } })));
        assert!(!supports_workspace(&json!({})));

        let report = json!({ "items": [
            { "kind": "full", "uri": "file:///p/a.py", "items": [{ "message": "a is not defined", "severity": 1 }] },
            { "kind": "unchanged", "uri": "file:///p/b.py", "resultId": "1" },
            { "kind": "full", "uri": "file:///p/c.py", "items": [{ "message": "unused", "severity": 2 }] },
        ] });
        let items = workspace_items(&report);
        let paths: Vec<String> = items.iter().map(|(p, _)| p.display().to_string()).collect();
        assert_eq!(paths, ["/p/a.py", "/p/c.py"]);
        assert_eq!(items[0].1[0]["message"], "a is not defined");
    }
}
