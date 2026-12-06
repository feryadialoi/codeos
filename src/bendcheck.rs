//! A language server for Bend 2 files: `codeos bend-check-server`. bend-language-server reads
//! Bend 1 syntax and marks every line of a Bend 2 file as wrong, so when `bend version` says
//! 2 or later CodeOS starts this one instead. On open and on save it runs
//! `bend <file> --check-only` in the file's folder and turns the first error Bend prints into
//! a diagnostic. Bend names no file for an error, so the error goes to the file of that folder
//! whose line matches the one Bend shows (an error in an imported file is found while checking
//! the file that imports it).

use std::collections::HashSet;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::lsp::{path_to_uri, read_message, uri_to_path, which};

/// The major version of the `bend` found ("bend 2.0.40" gives 2).
pub fn major() -> Option<u32> {
    let bend = which("bend")?;
    let out = Command::new(bend).arg("version").stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    String::from_utf8_lossy(&out.stdout).trim().strip_prefix("bend ")?.split('.').next()?.parse().ok()
}

/// One problem Bend reported: where (0-based line and columns) and what.
#[derive(Debug, PartialEq)]
pub struct Problem {
    pub line: usize,
    pub start: usize,
    pub end: usize,
    /// 1 error, 3 information.
    pub severity: u8,
    pub message: String,
    /// The text of the line Bend showed, to find the file it is in.
    pub source_line: Option<String>,
}

/// Reads what `bend --check-only` printed. None when the check passed.
pub fn parse(output: &str) -> Option<Problem> {
    if !output.contains("SOME PROOFS FAIL") && !output.contains("Error") {
        return None;
    }
    let lines: Vec<&str> = output.lines().collect();
    let mut message: Vec<String> = Vec::new();
    let mut location = None;
    let mut todo = false;
    let mut section = "";
    for (i, raw) in lines.iter().enumerate() {
        let line = raw.trim_end();
        if let Some(rest) = line.strip_prefix("Error:") {
            section = "error";
            let rest = rest.trim();
            if !rest.is_empty() {
                todo |= rest.contains("TODO");
                message.push(rest.to_string());
            }
            continue;
        }
        if line.starts_with("Context:") {
            section = "context";
            continue;
        }
        if let Some(name) = line.strip_prefix("Location:") {
            section = "location";
            let name = name.trim();
            if !name.is_empty() {
                message.push(format!("in {name}"));
            }
            continue;
        }
        if section == "error"
            && let Some(item) = line.strip_prefix("- ")
        {
            // "- expected : Nat" reads "expected: Nat".
            message.push(match item.split_once(" : ") {
                Some((k, v)) => format!("{}: {}", k.trim(), v.trim()),
                None => item.trim().to_string(),
            });
            continue;
        }
        if section == "error" && !line.is_empty() && !line.contains('|') {
            message.push(line.trim().to_string());
        }
        // "14>|     case 1n+p Nil{}:" marks the line, the next one has the carets.
        if let Some(bar) = line.find(">|")
            && let Ok(n) = line[..bar].trim().parse::<usize>()
        {
            let text = line.get(bar + 3..).unwrap_or("").to_string();
            let (start, end) = lines
                .get(i + 1)
                .and_then(|next| {
                    let bar = next.find('|')?;
                    let from = next.find('^')?;
                    let to = next.rfind('^')? + 1;
                    let at = |k: usize| next[..k].chars().count().saturating_sub(next[..bar].chars().count() + 2);
                    Some((at(from), at(to)))
                })
                .unwrap_or((0, 0));
            location = Some((n.saturating_sub(1), start, end, text));
        }
    }
    if message.is_empty() {
        message.push("the check failed".into());
    }
    let (line, start, end, source_line) = match location {
        Some((l, s, e, t)) => (l, s, e, Some(t)),
        None => (0, 0, 0, None),
    };
    Some(Problem { line, start, end, severity: if todo { 3 } else { 1 }, message: message.join("\n"), source_line })
}

fn diagnostic(line: usize, start: usize, end: usize, severity: u8, message: &str) -> Value {
    json!({
        "range": { "start": { "line": line, "character": start }, "end": { "line": line, "character": end.max(start) } },
        "severity": severity,
        "source": "bend",
        "message": message,
    })
}

/// Checks `file`: the diagnostic and the file it belongs to. An error in a file it imports
/// also marks `file`'s first line, naming where the error is.
fn check(file: &Path) -> Vec<(PathBuf, Value)> {
    let Some(bend) = which("bend") else { return Vec::new() };
    let dir = file.parent().unwrap_or(Path::new("."));
    let Ok(out) = Command::new(bend).arg(file.file_name().unwrap_or_default()).arg("--check-only").current_dir(dir).stdin(Stdio::null()).output() else {
        return Vec::new();
    };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let Some(p) = parse(&text) else { return Vec::new() };
    let target = p.source_line.as_ref().and_then(|line| owner(file, p.line, line)).unwrap_or_else(|| file.to_path_buf());
    let mut found = vec![(target.clone(), diagnostic(p.line, p.start, p.end, p.severity, &p.message))];
    if target != file {
        let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let first = p.message.lines().next().unwrap_or("");
        found.push((file.to_path_buf(), diagnostic(0, 0, 0, p.severity, &format!("{name} line {} fails: {first}", p.line + 1))));
    }
    found
}

/// The file whose line `n` is `text`: the checked one first, then the other .bend files of
/// its folder.
fn owner(file: &Path, n: usize, text: &str) -> Option<PathBuf> {
    let has = |p: &Path| std::fs::read_to_string(p).ok().is_some_and(|s| s.lines().nth(n).is_some_and(|l| l.trim_end() == text.trim_end()));
    if has(file) {
        return Some(file.to_path_buf());
    }
    let dir = file.parent()?;
    let mut others: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "bend") && p != file).collect();
    others.sort();
    others.into_iter().find(|p| has(p))
}

fn send(out: &mut impl Write, msg: &Value) {
    let body = msg.to_string();
    let _ = write!(out, "Content-Length: {}\r\n\r\n{}", body.len(), body);
    let _ = out.flush();
}

/// The server's loop, on stdin and stdout.
pub fn serve() -> i32 {
    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let mut out = std::io::stdout();
    // Files that got diagnostics, cleared when a later check of their folder passes.
    let mut marked: HashSet<PathBuf> = HashSet::new();
    // The Bend files open in the editor: a save checks every one of them in its folder, since
    // a change to a model can break the proof that imports it.
    let mut open: HashSet<PathBuf> = HashSet::new();
    let publish = |out: &mut std::io::Stdout, file: &Path, diags: Vec<Value>| {
        send(out, &json!({ "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": { "uri": path_to_uri(file), "diagnostics": diags } }));
    };
    while let Some(msg) = read_message(&mut reader) {
        let method = msg["method"].as_str().unwrap_or("");
        let id = msg.get("id").cloned();
        match method {
            "initialize" => send(
                &mut out,
                &json!({ "jsonrpc": "2.0", "id": id, "result": {
                    "capabilities": { "textDocumentSync": { "openClose": true, "change": 0, "save": { "includeText": false } } },
                    "serverInfo": { "name": "codeos bend-check-server" }
                }}),
            ),
            "shutdown" => send(&mut out, &json!({ "jsonrpc": "2.0", "id": id, "result": null })),
            "exit" => return 0,
            "textDocument/didClose" => {
                let Some(path) = msg["params"]["textDocument"]["uri"].as_str().and_then(uri_to_path) else { continue };
                open.remove(&path);
            }
            "textDocument/didOpen" | "textDocument/didSave" => {
                let Some(path) = msg["params"]["textDocument"]["uri"].as_str().and_then(uri_to_path) else { continue };
                open.insert(path.clone());
                let dir = path.parent().map(Path::to_path_buf);
                let mut files: Vec<PathBuf> = open.iter().filter(|p| p.parent().map(Path::to_path_buf) == dir).cloned().collect();
                files.sort();
                // Each file's diagnostics from every check, without the same one twice.
                let mut by_file: Vec<(PathBuf, Vec<Value>)> = files.iter().map(|f| (f.clone(), Vec::new())).collect();
                for f in &files {
                    for (target, d) in check(f) {
                        match by_file.iter_mut().find(|(p, _)| *p == target) {
                            Some((_, list)) if !list.contains(&d) => list.push(d),
                            Some(_) => {}
                            None => by_file.push((target, vec![d])),
                        }
                    }
                }
                // Marks the folder had that these checks no longer report are cleared.
                for p in marked.iter().filter(|p| p.parent().map(Path::to_path_buf) == dir) {
                    if !by_file.iter().any(|(f, _)| f == p) {
                        by_file.push((p.clone(), Vec::new()));
                    }
                }
                for (file, diags) in by_file {
                    if diags.is_empty() {
                        marked.remove(&file);
                    } else {
                        marked.insert(file.clone());
                    }
                    publish(&mut out, &file, diags);
                }
            }
            _ => {
                // Any other request gets an empty answer, so the editor never waits on it.
                if id.is_some() && !method.is_empty() {
                    send(&mut out, &json!({ "jsonrpc": "2.0", "id": id, "result": null }));
                }
            }
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_type_error_with_its_place() {
        let out = "SOME PROOFS FAIL\nError:\n- expected : Nat\n- observed : String\nLocation: max_limit\n6 | def max_limit() -> Nat:\n7>|   \"x\"\n  |   ^^^\n8 | \n";
        let p = parse(out).unwrap();
        assert_eq!((p.line, p.start, p.end, p.severity), (6, 2, 5, 1));
        assert_eq!(p.message, "expected: Nat\nobserved: String\nin max_limit");
        assert_eq!(p.source_line.as_deref(), Some("  \"x\""));
    }

    #[test]
    fn an_unknown_name_skips_the_context() {
        let out = "SOME PROOFS FAIL\nError:\n- expected : a defined name\n- observed : limitx\nContext:\n- p : Nat\n- h : Nat\nLocation: limit\n16 |     case 1n+p Con{h, t}:\n17>|       h <> limitx(p, t)\n   |            ^^^^^^\n18 | \n";
        let p = parse(out).unwrap();
        assert_eq!((p.line, p.start, p.end), (16, 11, 17));
        assert_eq!(p.message, "expected: a defined name\nobserved: limitx\nin limit");
    }

    #[test]
    fn todos_are_information_and_a_pass_is_nothing() {
        let p = parse("SOME PROOFS FAIL\nError: 5 TODOs found.\nThe code is incomplete, and not a valid proof yet.\n").unwrap();
        assert_eq!((p.line, p.severity), (0, 3));
        assert_eq!(p.message, "5 TODOs found.\nThe code is incomplete, and not a valid proof yet.");
        assert!(parse("ALL PROOFS CHECK\nUse --verdict for mathematical validity.\n").is_none());
    }
}
