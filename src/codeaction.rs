//! `codeos fix`: the language server's code actions (quick fixes and refactors) for agents,
//! the same actions the editor lists in Refactor / Quick Fix (`Space a`). Listing numbers them;
//! `--apply` runs one, writes the files and reports the lines changed and the diagnostics
//! after (specs/code-actions.md).

use std::path::PathBuf;
use std::time::Duration;

use ropey::Rope;
use serde_json::{Value, json};

use crate::actions;
use crate::cli::{Sessions, char_at, full_path, parse_target};
use crate::lsp;
use crate::query::{self, Output};

pub const USAGE: &str = "\
Usage:
  codeos fix <file>:<line>:<column> [--end <line>:<column>] [--json]
      List the quick fixes and refactors the language server offers there (at the
      position, or over the range up to --end), numbered, with kind, title and the
      diagnostic each fixes
  codeos fix <file>:<line>:<column> [--end <line>:<column>] --apply <number|exact title>
      Run one: the files are saved, and the lines changed and the diagnostics after
      are printed

Positions count from 1, columns in characters. A title must match exactly; the number is
the one the listing shows (preferred fixes first, then quick fixes, then refactors).";

/// What the command line asked for.
#[derive(Debug, PartialEq)]
pub struct Opts {
    pub target: String,
    pub end: Option<String>,
    pub apply: Option<String>,
    pub json: bool,
}

pub fn parse(list: &[String]) -> Result<Opts, String> {
    let mut opts = Opts { target: String::new(), end: None, apply: None, json: false };
    let mut it = list.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => opts.json = true,
            // The command always answers in this process; accepted so scripts can pass it to every command.
            "--no-daemon" => {}
            "--end" => opts.end = Some(it.next().ok_or("--end needs <line>:<column>")?.clone()),
            "--apply" => opts.apply = Some(it.next().ok_or("--apply needs a number or an exact title")?.clone()),
            f if f.starts_with("--") => return Err(format!("unknown option {f}")),
            _ if opts.target.is_empty() => opts.target = a.clone(),
            _ => return Err("give one <file>:<line>:<column>".into()),
        }
    }
    if opts.target.is_empty() {
        return Err("give one <file>:<line>:<column>".into());
    }
    Ok(opts)
}

/// `codeos fix ...`; the exit code.
pub fn run(list: &[String]) -> i32 {
    if list.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return 0;
    }
    let opts = match parse(list) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("codeos fix: {e}\n\n{USAGE}");
            return 2;
        }
    };
    query::print("fix", opts.json, query(&mut Sessions::default(), &opts))
}

/// The answer: the listing, or with `--apply` the result of running one action.
pub fn query(sessions: &mut Sessions, opts: &Opts) -> Result<Output, String> {
    let found = actions_at(sessions, opts)?;
    match &opts.apply {
        None => Ok(listing(&found)),
        Some(which) => {
            let i = pick(&found.actions, which, &found.shown)?;
            apply(sessions, &found, i)
        }
    }
}

/// The actions at a position, with what it takes to run one.
struct Found {
    path: PathBuf,
    /// `file:line:column` as shown, with the end of a range.
    shown: String,
    actions: Vec<Value>,
    text: Rope,
    utf8: bool,
    program: String,
}

fn parse_end(end: &str) -> Result<(usize, usize), String> {
    let mut parts = end.splitn(2, ':');
    match (parts.next().and_then(|l| l.parse().ok()), parts.next().and_then(|c| c.parse().ok())) {
        (Some(l), Some(c)) => Ok((l, c)),
        _ => Err(format!("{end:?} is not <line>:<column>")),
    }
}

fn actions_at(sessions: &mut Sessions, opts: &Opts) -> Result<Found, String> {
    let (file, line, col) = parse_target(&opts.target)?;
    let path = full_path(&file)?;
    let session = sessions.for_path(&path)?;
    let text = session.doc(&path)?;
    let a = char_at(&text, line, col)?;
    let (b, end_shown) = match &opts.end {
        Some(e) => {
            let (l, c) = parse_end(e)?;
            (char_at(&text, l, c)?, format!("-{l}:{c}"))
        }
        None => (a, String::new()),
    };
    if b < a {
        return Err("--end is before the start".into());
    }
    // Servers list their diagnostics after loading and checking; the problems that touch the
    // range go along so the server can offer their fixes, as the editor does.
    session.settle(Duration::from_secs(3))?;
    let utf8 = session.utf8();
    let touching: Vec<Value> = query::raw_diagnostics(session, &path)
        .into_iter()
        .filter(|d| lsp::from_position(&text, &d["range"]["start"], utf8) <= b && lsp::from_position(&text, &d["range"]["end"], utf8) >= a)
        .collect();
    let result = actions::request(session, &path, &text, (a, b), &touching, None)?;
    Ok(Found {
        shown: format!("{}:{line}:{col}{end_shown}", session.shows(&path)),
        actions: lsp::order_code_actions(&result),
        program: session.program.clone(),
        path,
        text,
        utf8,
    })
}

/// The kind as shown: a bare Command has none.
fn kind_of(action: &Value) -> &str {
    action["kind"].as_str().filter(|k| !k.is_empty()).unwrap_or("other")
}

/// The line and column, 1-based, of an LSP position.
fn place(text: &Rope, position: &Value, utf8: bool) -> (usize, usize) {
    let at = lsp::from_position(text, position, utf8);
    let line = text.char_to_line(at);
    (line + 1, at - text.line_to_char(line) + 1)
}

fn severity(n: u64) -> &'static str {
    match n {
        1 => "error",
        2 => "warning",
        3 => "info",
        _ => "hint",
    }
}

/// The diagnostics an action says it fixes: line, column, severity and the first line of the message.
fn fixes(found: &Found, action: &Value) -> Vec<Value> {
    action["diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|d| {
            let (line, column) = place(&found.text, &d["range"]["start"], found.utf8);
            let message = d["message"].as_str().unwrap_or("").lines().next().unwrap_or("");
            json!({ "line": line, "column": column, "severity": severity(d["severity"].as_u64().unwrap_or(1)), "message": message })
        })
        .collect()
}

fn listing(found: &Found) -> Output {
    let json_actions: Vec<Value> = found
        .actions
        .iter()
        .enumerate()
        .map(|(i, a)| {
            json!({
                "number": i + 1, "kind": kind_of(a), "title": a["title"].as_str().unwrap_or(""),
                "preferred": a["isPreferred"].as_bool().unwrap_or(false), "diagnostics": fixes(found, a),
            })
        })
        .collect();
    let json = json!({ "server": found.program, "target": found.shown, "actions": json_actions });
    Output { text: actions_text(&found.shown, &json_actions), json }
}

/// The listing as text: one numbered action per line, the diagnostic it fixes after it.
fn actions_text(shown: &str, actions: &[Value]) -> String {
    if actions.is_empty() {
        return format!("No code actions at {shown}\n");
    }
    let kind_width = actions.iter().map(|a| a["kind"].as_str().unwrap_or("").len()).max().unwrap_or(0);
    let number_width = actions.len().to_string().len();
    let mut out = format!("{} code action{} at {shown}\n", actions.len(), if actions.len() == 1 { "" } else { "s" });
    for a in actions {
        let fixed: Vec<String> = a["diagnostics"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|d| format!("{}:{} {}", d["line"], d["column"], d["message"].as_str().unwrap_or("")))
            .collect();
        let fixes = if fixed.is_empty() { String::new() } else { format!("  [fixes {}]", fixed.join("; ")) };
        out.push_str(&format!(
            "  {:>number_width$}  {:<kind_width$}  {}{fixes}\n",
            a["number"],
            a["kind"].as_str().unwrap_or(""),
            a["title"].as_str().unwrap_or("")
        ));
    }
    out
}

/// The index of the action `which` names: its number in the listing, or its exact title.
fn pick(actions: &[Value], which: &str, shown: &str) -> Result<usize, String> {
    let list = || {
        let rows: Vec<Value> = actions.iter().enumerate().map(|(i, a)| json!({ "number": i + 1, "kind": kind_of(a), "title": a["title"] })).collect();
        actions_text(shown, &rows)
    };
    if actions.is_empty() {
        return Err(format!("no code actions at {shown}"));
    }
    if let Ok(n) = which.trim().parse::<usize>() {
        return if (1..=actions.len()).contains(&n) {
            Ok(n - 1)
        } else {
            Err(format!("there is no action {n}: {} at that position\n{}", actions.len(), list()))
        };
    }
    let matches: Vec<usize> = (0..actions.len()).filter(|&i| actions[i]["title"].as_str() == Some(which)).collect();
    match matches.as_slice() {
        [i] => Ok(*i),
        [] => Err(format!("no action is titled \"{which}\"; titles must match exactly ({} at that position)\n{}", actions.len(), list())),
        many => Err(format!(
            "{} actions are titled \"{which}\": numbers {}; apply one by its number",
            many.len(),
            many.iter().map(|i| (i + 1).to_string()).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// Runs action `i`: resolves it, writes its edit, runs its command and writes the edits the
/// server sends for that, then reports the files and the diagnostics after.
fn apply(sessions: &mut Sessions, found: &Found, i: usize) -> Result<Output, String> {
    let session = sessions.for_path(&found.path)?;
    let title = found.actions[i]["title"].as_str().unwrap_or("").to_string();
    let kind = kind_of(&found.actions[i]).to_string();
    let root = session.root.clone();
    // Resolve, edit, command and the command's applyEdit: the shared code `codeos imports` uses.
    let changed = actions::run(session, &found.actions[i])?;
    if changed.is_empty() {
        return Err(format!("\"{title}\" changed no file (the server ran it without an edit; some actions only work inside an editor)"));
    }
    let changes: Vec<Change> = changed
        .iter()
        .filter_map(|c| {
            let (first, last, added, removed) = changed_lines(&c.before.to_string(), &c.after.to_string())?;
            let shown = c.path.strip_prefix(&root).unwrap_or(&c.path).display().to_string();
            Some(Change { path: c.path.clone(), shown, first, last, added, removed })
        })
        .collect();

    // The files the server can check, for the diagnostics after the edit.
    let checkable: Vec<String> = changes.iter().filter(|c| sessions.list.iter().any(|s| s.serves(&c.path))).map(|c| c.path.display().to_string()).collect();
    let diag = if checkable.is_empty() { None } else { Some(query::diagnostics(sessions, &checkable)?) };

    let mut text = format!("Applied: {title} ({})\n", found.program);
    for c in &changes {
        text.push_str(&format!("  {}\n", c.line()));
    }
    let errors = diag.as_ref().map_or(Value::Null, |d| d.json["errors"].clone());
    let warnings = diag.as_ref().map_or(Value::Null, |d| d.json["warnings"].clone());
    let list = diag.as_ref().map_or(json!([]), |d| d.json["diagnostics"].clone());
    if let Some(d) = &diag {
        text.push_str(&crate::symedit::diagnostics_text(d));
    }
    Ok(Output {
        text,
        json: json!({
            "action": title, "kind": kind, "server": found.program,
            "files": changes.iter().map(|c| json!({ "path": c.shown, "first": c.first, "last": c.last, "added": c.added, "removed": c.removed })).collect::<Vec<_>>(),
            "errors": errors, "warnings": warnings, "diagnostics": list,
        }),
    })
}

/// One file's change.
struct Change {
    path: PathBuf,
    shown: String,
    first: usize,
    last: usize,
    added: usize,
    removed: usize,
}

impl Change {
    fn line(&self) -> String {
        let lines = if self.first >= self.last { format!("line {}", self.first) } else { format!("lines {}-{}", self.first, self.last) };
        format!("{}  {lines} (+{} -{})", self.shown, self.added, self.removed)
    }
}

/// The lines that differ between two texts: the first and last changed line in the new text
/// (1-based; the line before a pure removal), and the lines added and removed. None when the
/// texts are equal.
fn changed_lines(old: &str, new: &str) -> Option<(usize, usize, usize, usize)> {
    if old == new {
        return None;
    }
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..].iter().rev().zip(b[prefix..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (removed, added) = (a.len() - prefix - suffix, b.len() - prefix - suffix);
    let first = prefix + 1;
    let last = (prefix + added).max(first);
    Some((first, last, added, removed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actions() -> Vec<Value> {
        vec![
            json!({ "title": "Add import: strings", "kind": "quickfix" }),
            json!({ "title": "Extract into variable", "kind": "refactor.extract" }),
            json!({ "title": "Extract into variable", "kind": "refactor.extract" }),
        ]
    }

    #[test]
    fn arguments_take_a_range_an_action_and_json() {
        let list: Vec<String> = ["a.go:3:4", "--end", "5:6", "--apply", "2", "--json", "--no-daemon"].iter().map(|s| s.to_string()).collect();
        let o = parse(&list).unwrap();
        assert_eq!(o, Opts { target: "a.go:3:4".into(), end: Some("5:6".into()), apply: Some("2".into()), json: true });
        assert!(parse(&[]).is_err());
        assert!(parse(&["a:1:1".into(), "b:1:1".into()]).is_err());
        assert!(parse(&["a:1:1".into(), "--bad".into()]).is_err());
        assert!(parse(&["a:1:1".into(), "--apply".into()]).is_err());
    }

    #[test]
    fn an_action_is_picked_by_number_or_exact_title() {
        // spec: code-actions.AC-005
        let a = actions();
        assert_eq!(pick(&a, "1", "a.go:1:1"), Ok(0));
        assert_eq!(pick(&a, "Add import: strings", "a.go:1:1"), Ok(0));
        let out_of_range = pick(&a, "9", "a.go:1:1").unwrap_err();
        assert!(out_of_range.contains("there is no action 9: 3 at that position") && out_of_range.contains("Add import: strings"), "{out_of_range}");
        let none = pick(&a, "add import", "a.go:1:1").unwrap_err();
        assert!(none.contains("no action is titled") && none.contains("Extract into variable"), "{none}");
        let twice = pick(&a, "Extract into variable", "a.go:1:1").unwrap_err();
        assert!(twice.contains("numbers 2, 3"), "{twice}");
        assert!(pick(&[], "1", "a.go:1:1").unwrap_err().contains("no code actions"));
    }

    #[test]
    fn changed_lines_are_the_ones_between_the_common_ends() {
        assert_eq!(changed_lines("a\nb\nc\n", "a\nb\nc\n"), None);
        assert_eq!(changed_lines("a\nb\nc\n", "a\nX\nY\nc\n"), Some((2, 3, 2, 1)));
        assert_eq!(changed_lines("a\nb\nc\n", "a\nc\n"), Some((2, 2, 0, 1)));
        assert_eq!(changed_lines("", "a\nb\n"), Some((1, 2, 2, 0)));
    }

    #[test]
    fn the_listing_numbers_actions_and_names_what_they_fix() {
        let rows = vec![
            json!({ "number": 1, "kind": "quickfix", "title": "Add import: strings", "diagnostics": [{ "line": 5, "column": 9, "message": "undefined: strings" }] }),
            json!({ "number": 2, "kind": "refactor.extract", "title": "Extract into variable", "diagnostics": [] }),
        ];
        let text = actions_text("a.go:5:9", &rows);
        assert_eq!(
            text,
            "2 code actions at a.go:5:9\n  1  quickfix          Add import: strings  [fixes 5:9 undefined: strings]\n  2  refactor.extract  Extract into variable\n"
        );
    }
}
