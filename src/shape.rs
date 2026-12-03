//! Shapes: program by showing the result. A shape is a command (a request, a CLI run, a script)
//! and the output wanted from it. `codeos shape new` runs the command and saves what it prints
//! today; the person edits that file into what it should print (add a field, drop one, change a
//! message); `codeos shape check` says, line by line, how today's output differs from the
//! wanted one, which is the agent's task: change the code until the check passes.
//!
//! The files live in the project, `.codeos/shapes/<name>.cmd` (the command, run with `sh` in
//! the project's top folder) and `<name>.out` (the wanted output). In the wanted output `{{any}}`
//! stands for any text on that line: timestamps, generated ids.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub const USAGE: &str = "\
Usage: codeos shape new <name> [--force] -- <command...>
       codeos shape check [<name>...] [--json]
       codeos shape list

Program by showing the result. A shape is a command and the output wanted from it.

new    Runs the command in the project's top folder and saves what it prints (stdout) as the
       wanted output, .codeos/shapes/<name>.out, next to the command in <name>.cmd. Edit the
       .out file into what the command should print: add a field, remove one, change a value.
       Write {{any}} for text that changes on every run (a timestamp, a generated id).
check  Runs each shape's command (all of them without names) and compares its output with the
       wanted one. Prints SHAPE PASSED, or SHAPE FAILED with each difference: `+` a line the
       output should have, `-` a line it has but should not. Exit code 1 when one differs.
list   The shapes and their commands.

The difference is a task for an agent (the MCP tool shape_check gives it the same): change the
code until the check passes. codeos verify runs the shapes too.";

const DIR: &str = ".codeos/shapes";
const ANY: &str = "{{any}}";
const TIMEOUT: Duration = Duration::from_secs(120);

/// The project's top folder from `from` (a folder or file in it; the current folder when None):
/// git's, else that folder.
pub fn top(from: Option<&Path>) -> PathBuf {
    let cwd = from
        .map(|p| if p.is_file() { p.parent().unwrap_or(p).to_path_buf() } else { p.to_path_buf() })
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(&cwd)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()))
        .unwrap_or(cwd)
}

/// One shape compared with its command's output today.
pub struct Checked {
    pub name: String,
    pub command: String,
    /// The command could not run, or exited with an error: why, and its stderr's tail.
    pub error: Option<String>,
    /// The differences, in order: (line in the wanted output, `+` wanted / `-` unwanted, text).
    pub diff: Vec<(usize, char, String)>,
    /// Where the first difference is: the heading line above it in the wanted output (a line
    /// that starts at the left edge with a word or `#`, such as `### POST /tasks`), with its
    /// number. Later differences often follow from the first, so it is where to start.
    pub start: Option<(usize, String)>,
}

impl Checked {
    pub fn passed(&self) -> bool {
        self.error.is_none() && self.diff.is_empty()
    }
}

/// Every shape in `top`, by name.
pub fn names(top: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(top.join(DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".cmd").map(str::to_string))
        .collect();
    out.sort();
    out
}

/// Runs `command` with `sh` in `top`: its stdout, or why it failed (exit code, timeout) with
/// the end of its stderr. Stdout only: a server's log on stderr is no part of the result.
fn run(command: &str, top: &Path) -> Result<String, String> {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(command)
        .current_dir(top)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("sh: {e}"))?;
    let mut stdout = child.stdout.take().ok_or("no stdout")?;
    let mut stderr = child.stderr.take().ok_or("no stderr")?;
    let out = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        s
    });
    let err = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if started.elapsed() < TIMEOUT => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    let tail = || err.lines().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
    match status {
        None => Err(format!("timed out after {} s\n{}", TIMEOUT.as_secs(), tail())),
        Some(s) if !s.success() => Err(format!("exited with {}\n{}", s.code().map_or("a signal".into(), |c| format!("code {c}")), tail())),
        Some(_) => Ok(out),
    }
}

/// Whether a line of output matches a wanted line, where `{{any}}` stands for any text.
fn matches(wanted: &str, got: &str) -> bool {
    if !wanted.contains(ANY) {
        return wanted == got;
    }
    let parts: Vec<&str> = wanted.split(ANY).collect();
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !got.starts_with(first) || !got[first.len()..].ends_with(last) || got.len() < first.len() + last.len() {
        return false;
    }
    let mut rest = &got[first.len()..got.len() - last.len()];
    for p in &parts[1..parts.len() - 1] {
        match rest.find(p) {
            Some(i) => rest = &rest[i + p.len()..],
            None => return false,
        }
    }
    true
}

/// The differences between the wanted lines and the output's, smallest first (longest common
/// subsequence): `+` a wanted line the output lacks, `-` an output line not wanted. Each has
/// the line number in the wanted output it is at or before.
pub fn diff(wanted: &[&str], got: &[&str]) -> Vec<(usize, char, String)> {
    let (n, m) = (wanted.len(), got.len());
    let mut lcs = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if matches(wanted[i], got[j]) { lcs[i + 1][j + 1] + 1 } else { lcs[i + 1][j].max(lcs[i][j + 1]) };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < n || j < m {
        if i < n && j < m && matches(wanted[i], got[j]) {
            i += 1;
            j += 1;
        } else if j < m && (i == n || lcs[i][j + 1] >= lcs[i + 1][j]) {
            out.push((i + 1, '-', got[j].to_string()));
            j += 1;
        } else {
            out.push((i + 1, '+', wanted[i].to_string()));
            i += 1;
        }
    }
    out
}

/// The heading over `line` (1-based) in `wanted`: the nearest line at or above it that starts
/// with `#` (a script's `### POST /tasks`), else the nearest that starts at the left edge with
/// a letter or digit; JSON braces and indented lines are no heading.
fn heading(wanted: &[&str], line: usize) -> Option<(usize, String)> {
    let last = line.min(wanted.len());
    let find = |is: &dyn Fn(char) -> bool| (1..=last).rev().find(|&n| wanted[n - 1].chars().next().is_some_and(is)).map(|n| (n, wanted[n - 1].to_string()));
    find(&|c| c == '#').or_else(|| find(&|c: char| c.is_alphanumeric()))
}

/// Checks the shapes named (all without names) in `top`.
pub fn check(top: &Path, only: &[String]) -> Result<Vec<Checked>, String> {
    let all = names(top);
    for n in only {
        if !all.contains(n) {
            return Err(format!("no shape {n} (codeos shape list)"));
        }
    }
    let dir = top.join(DIR);
    let mut out = Vec::new();
    for name in all.into_iter().filter(|n| only.is_empty() || only.contains(n)) {
        let command = std::fs::read_to_string(dir.join(format!("{name}.cmd"))).map_err(|e| format!("{name}.cmd: {e}"))?.trim().to_string();
        let wanted = std::fs::read_to_string(dir.join(format!("{name}.out"))).map_err(|e| format!("{name}.out: {e}"))?;
        let lines: Vec<&str> = wanted.lines().collect();
        let (error, diff) = match run(&command, top) {
            Ok(got) => (None, diff(&lines, &got.lines().collect::<Vec<_>>())),
            Err(e) => (Some(e), Vec::new()),
        };
        let start = diff.first().and_then(|(line, _, _)| heading(&lines, *line));
        out.push(Checked { name, command, error, diff, start });
    }
    Ok(out)
}

/// The report: one line per shape, then each difference.
pub fn text(checks: &[Checked]) -> String {
    if checks.is_empty() {
        return "No shapes (codeos shape new <name> -- <command>)\n".into();
    }
    let failed = checks.iter().filter(|c| !c.passed()).count();
    let mut out = if failed == 0 { format!("SHAPE PASSED  {} of {}\n", checks.len(), checks.len()) } else { format!("SHAPE FAILED  {failed} of {} differ\n", checks.len()) };
    for c in checks {
        if c.passed() {
            out.push_str(&format!("\n{}  matches  ({})\n", c.name, c.command));
            continue;
        }
        if let Some(e) = &c.error {
            out.push_str(&format!("\n{}  did not run  ({})\n", c.name, c.command));
            for l in e.lines() {
                out.push_str(&format!("  {l}\n"));
            }
            continue;
        }
        let lines = if c.diff.len() == 1 { "1 line differs".to_string() } else { format!("{} lines differ", c.diff.len()) };
        out.push_str(&format!("\n{}  {lines}  ({}; wanted output {DIR}/{}.out)\n", c.name, c.command, c.name));
        if let Some((n, h)) = &c.start {
            out.push_str(&format!("  start here: the first difference is under line {n}, {h}; later ones often follow from it\n"));
        }
        for (line, sign, text) in &c.diff {
            out.push_str(&format!("  {sign} {line:>4}  {text}\n"));
        }
    }
    if failed > 0 {
        out.push_str("\n+ a line the output should have, - a line it has but should not; change the code, not the .out file.\n");
    }
    out
}

pub fn json(checks: &[Checked]) -> Value {
    json!({
        "ok": true,
        "passed": checks.iter().all(Checked::passed),
        "shapes": checks.iter().map(|c| json!({
            "name": c.name, "command": c.command, "passed": c.passed(), "error": c.error,
            "diff": c.diff.iter().map(|(l, s, t)| json!({ "line": l, "want": *s == '+', "text": t })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

/// `codeos shape ...`; the exit code.
pub fn cli(args: &[String]) -> i32 {
    let top = top(None);
    match args.first().map(String::as_str) {
        Some("new") => {
            let Some(name) = args.get(1).filter(|n| !n.starts_with('-')) else {
                eprintln!("codeos shape new: give a name\n\n{USAGE}");
                return 2;
            };
            if !name.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') {
                eprintln!("codeos shape new: a name is letters, digits, - and _");
                return 2;
            }
            let force = args.iter().any(|a| a == "--force");
            let Some(sep) = args.iter().position(|a| a == "--") else {
                eprintln!("codeos shape new: give the command after --\n\n{USAGE}");
                return 2;
            };
            let command = args[sep + 1..].join(" ");
            if command.trim().is_empty() {
                eprintln!("codeos shape new: the command after -- is empty");
                return 2;
            }
            let dir = top.join(DIR);
            let out_path = dir.join(format!("{name}.out"));
            if out_path.exists() && !force {
                eprintln!("codeos shape new: {} exists (--force replaces it, and your edits to it)", out_path.display());
                return 1;
            }
            let got = match run(&command, &top) {
                Ok(o) => o,
                Err(e) => {
                    eprintln!("codeos shape new: the command {e}");
                    return 1;
                }
            };
            if let Err(e) = std::fs::create_dir_all(&dir)
                .and_then(|_| std::fs::write(dir.join(format!("{name}.cmd")), format!("{command}\n")))
                .and_then(|_| std::fs::write(&out_path, &got))
            {
                eprintln!("codeos shape new: {e}");
                return 1;
            }
            println!("saved {} ({} lines): edit it into the output you want, then codeos shape check {name}", out_path.display(), got.lines().count());
            0
        }
        Some("check") => {
            let as_json = args.iter().any(|a| a == "--json");
            let only: Vec<String> = args[1..].iter().filter(|a| !a.starts_with("--")).cloned().collect();
            match check(&top, &only) {
                Ok(c) => {
                    if as_json {
                        println!("{}", json(&c));
                    } else {
                        print!("{}", text(&c));
                    }
                    i32::from(!c.iter().all(Checked::passed))
                }
                Err(e) => {
                    eprintln!("codeos shape check: {e}");
                    2
                }
            }
        }
        Some("list") => {
            let dir = top.join(DIR);
            for n in names(&top) {
                let cmd = std::fs::read_to_string(dir.join(format!("{n}.cmd"))).unwrap_or_default();
                println!("{n}  {}", cmd.trim());
            }
            0
        }
        Some("-h" | "--help") => {
            println!("{USAGE}");
            0
        }
        _ => {
            eprintln!("{USAGE}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_stands_for_any_text_on_its_line() {
        assert!(matches("a", "a") && !matches("a", "b"));
        assert!(matches(r#"  "created_at": "{{any}}","#, r#"  "created_at": "2026-12-03T10:00:00Z","#));
        assert!(!matches(r#"  "created_at": "{{any}}","#, r#"  "updated_at": "x","#));
        assert!(matches("id {{any}} at {{any}}", "id 7 at noon"));
        assert!(!matches("ab{{any}}ba", "aba"));
    }

    #[test]
    fn the_diff_says_what_to_add_and_what_to_drop() {
        let wanted = ["{", "  \"title\": \"a\",", "  \"due\": \"2026-12-10\"", "}"];
        let got = ["{", "  \"title\": \"a\",", "  \"done\": false", "}"];
        assert_eq!(diff(&wanted, &got), vec![(3, '-', "  \"done\": false".into()), (3, '+', "  \"due\": \"2026-12-10\"".into())]);
        assert!(diff(&wanted, &wanted).is_empty());
    }

    #[test]
    fn the_heading_over_a_line_is_where_to_start() {
        let wanted = ["### POST /tasks", "status 201", "{", "  \"id\": 1,", "}", "", "### GET /tasks"];
        assert_eq!(heading(&wanted, 4), Some((1, "### POST /tasks".into())));
        assert_eq!(heading(&["status 201", "{", "  x"], 3), Some((1, "status 201".into())));
        assert_eq!(heading(&wanted, 7), Some((7, "### GET /tasks".into())));
        assert_eq!(heading(&["{", "  x"], 2), None);
    }

    #[test]
    fn new_saves_and_check_compares() {
        let dir = std::env::temp_dir().join(format!("codeos-shape-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(DIR)).unwrap();
        std::fs::write(dir.join(DIR).join("hello.cmd"), "printf 'hi\\nthere\\n'\n").unwrap();
        std::fs::write(dir.join(DIR).join("hello.out"), "hi\nthere\n").unwrap();
        assert!(check(&dir, &[]).unwrap()[0].passed());
        std::fs::write(dir.join(DIR).join("hello.out"), "hi\nyou\n").unwrap();
        let c = check(&dir, &["hello".into()]).unwrap();
        assert_eq!(c[0].diff, vec![(2, '-', "there".into()), (2, '+', "you".into())]);
        assert!(text(&c).starts_with("SHAPE FAILED  1 of 1 differ\n"));
        // Plain text: every line is a heading, so the start is the differing line itself.
        assert_eq!(c[0].start, Some((2, "you".into())));
        std::fs::write(dir.join(DIR).join("hello.cmd"), "echo oops >&2; exit 3\n").unwrap();
        let c = check(&dir, &[]).unwrap();
        assert!(c[0].error.as_deref().is_some_and(|e| e.starts_with("exited with code 3\noops")), "{:?}", c[0].error);
        assert!(check(&dir, &["nope".into()]).is_err());
        std::fs::remove_dir_all(dir).ok();
    }
}
