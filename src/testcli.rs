//! `codeos test`: runs the test at a position, or a file's tests, with the project's own tool
//! (cargo, go, pytest, jest, vitest, bun, robot, Karate), and answers what an agent needs: passed or failed,
//! where each failure is (`path:line`) with its message, and a short output tail. The command
//! is the one the editor's Run Test builds, so both always agree on what "this test" means.

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::syntax::Language;
use crate::testrun::{self, Scope};

pub const USAGE: &str = "\
Usage:
  codeos test <file>:<line> [--json] [--timeout <seconds>]   The test at that line
  codeos test <file> [--json] [--timeout <seconds>]          Every test in the file
  codeos test --changed [--base <ref>] [--json] [--timeout <seconds>]
                                                             The tests of the files changed in git

Runs it with the project's own tool (cargo test, go test, pytest, jest, vitest, bun test, robot,
Karate through Maven and the project's runner class, or the karate command) and
prints PASSED or FAILED, each failure as path:line with its message, and the output's tail
when something failed. Exit code 0 when the tests passed, 1 when not (or none ran), 2 for bad
usage. --timeout defaults to 600 seconds.

--changed runs the tests of the files changed in git (uncommitted, staged and untracked; with
--base <ref>, also everything since the merge base of <ref> and HEAD): a test file runs its
tests, a Rust source file runs its module's tests, a Go file runs its whole package once,
Robot suites and Karate feature files of a project run together in one run.
Other source files, deleted files and unknown languages are skipped. It prints one summary
line, then each failing run. Exit code 0 when all passed or nothing ran, 1 when any failed.";

/// A failure: where, and what it said.
#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub place: String,
    pub message: Vec<String>,
}

#[derive(Debug)]
pub struct Outcome {
    pub label: String,
    pub command: String,
    pub passed: bool,
    /// Why it did not pass when no failure says it: no test matched, a timeout.
    pub note: Option<String>,
    /// It ran cleanly but found no test at all (a package without test files, a filter that
    /// matched nothing). A test asked for by name fails then; a changed file is untested.
    pub no_tests: bool,
    pub code: Option<i32>,
    pub seconds: f64,
    pub summary: Option<String>,
    pub failures: Vec<Failure>,
    pub tail: Vec<String>,
    /// Each test's own result, where the tool names them (go test -v, cargo test).
    pub tests: Vec<TestResult>,
    /// Tests that were skipped or ignored, so did not prove anything.
    pub skipped: usize,
}

/// One test's result in a run: `status` is passed, failed or skipped.
#[derive(Debug, Clone, PartialEq)]
pub struct TestResult {
    pub name: String,
    pub status: &'static str,
}

/// Each test's result, for the tools that print one line per test: `--- PASS: TestA` (go test
/// -v, subtests included) and `test m::a ... ok` (cargo test).
pub fn test_results(language: Language, output: &str) -> Vec<TestResult> {
    if language == Language::Robot {
        return robot_results(output).into_iter().map(|(name, status, _)| TestResult { name: name.to_string(), status }).collect();
    }
    let mut out = Vec::new();
    for l in output.lines() {
        let t = l.trim();
        let found = match language {
            Language::Go => [("--- PASS: ", "passed"), ("--- FAIL: ", "failed"), ("--- SKIP: ", "skipped")]
                .iter()
                .find_map(|(p, s)| t.strip_prefix(p).map(|rest| (rest.split_whitespace().next().unwrap_or("").to_string(), *s))),
            Language::Rust => t.strip_prefix("test ").and_then(|rest| rest.split_once(" ... ")).map(|(name, res)| {
                let s = if res.starts_with("ok") {
                    "passed"
                } else if res.starts_with("ignored") {
                    "skipped"
                } else {
                    "failed"
                };
                (name.trim().to_string(), s)
            }),
            _ => None,
        };
        if let Some((name, status)) = found
            && !name.is_empty()
        {
            out.push(TestResult { name, status });
        }
    }
    out
}

/// Robot Framework's tests in its console output: `Name    | PASS |` (FAIL, SKIP), each with
/// the message lines under it up to the next rule. A suite's own line is the same but has
/// its count (`3 tests, 1 passed, 1 failed`) under it, so it is left out.
fn robot_results(output: &str) -> Vec<(&str, &'static str, Vec<&str>)> {
    let lines: Vec<&str> = output.lines().collect();
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim_end();
        let Some((name, status)) = [("| PASS |", "passed"), ("| FAIL |", "failed"), ("| SKIP |", "skipped")].iter().find_map(|(mark, s)| t.strip_suffix(mark).map(|n| (n.trim(), *s))) else {
            continue;
        };
        let message: Vec<&str> = lines[i + 1..].iter().take_while(|m| !m.starts_with("-----") && !m.starts_with("=====")).copied().collect();
        let suite = message.first().is_some_and(|m| {
            let mut w = m.split_whitespace();
            w.next().is_some_and(|n| n.parse::<usize>().is_ok()) && matches!(w.next(), Some("test," | "tests," | "task," | "tasks,"))
        });
        if !suite && !name.is_empty() {
            out.push((name, status, message));
        }
    }
    out
}

/// Where Karate says a failure is: `classpath:demo/math.feature:9` or a path from the
/// project, as `path:line` from the project root.
fn karate_place(at: &str, root: &Path) -> Option<String> {
    let (file, line) = at.trim().rsplit_once(':')?;
    line.parse::<usize>().ok()?;
    if !file.ends_with(".feature") {
        return None;
    }
    let file = match file.strip_prefix("classpath:") {
        Some(rel) => ["src/test/java", "src/test/resources", "src/main/java", "src/main/resources"]
            .iter()
            .map(|d| format!("{d}/{rel}"))
            .find(|p| root.join(p).is_file())
            .unwrap_or_else(|| rel.to_string()),
        None => file.to_string(),
    };
    Some(format!("{file}:{line}"))
}

/// How many tests were skipped: counted from the per-test results, or read from the summary
/// of pytest, jest, vitest and bun ("2 skipped", "2 skip").
pub fn skipped_count(output: &str, tests: &[TestResult]) -> usize {
    if !tests.is_empty() {
        return tests.iter().filter(|t| t.status == "skipped").count();
    }
    let mut most = 0;
    for l in output.lines() {
        let words: Vec<&str> = l.split(|c: char| c.is_whitespace() || c == ',' || c == '|').filter(|w| !w.is_empty()).collect();
        for w in words.windows(2) {
            if matches!(w[1].trim_end_matches(['.', ')']), "skipped" | "skip")
                && let Ok(n) = w[0].trim_start_matches('(').parse::<usize>()
            {
                most = most.max(n);
            }
        }
    }
    most
}

/// `<file>[:<line>[:<col>]]`: the file and the 1-based line, if given.
fn target(arg: &str) -> (String, Option<usize>) {
    let mut parts = arg.rsplitn(3, ':').collect::<Vec<_>>();
    parts.reverse();
    match parts.as_slice() {
        [f, l, c] if l.parse::<usize>().is_ok() && c.parse::<usize>().is_ok() => (f.to_string(), l.parse().ok()),
        [f, l, c] if c.parse::<usize>().is_ok() => (format!("{f}:{l}"), c.parse().ok()),
        [f, l] if l.parse::<usize>().is_ok() => (f.to_string(), l.parse().ok()),
        _ => (arg.to_string(), None),
    }
}

/// Runs `command` in `root`, both streams in one, killing it after `timeout`.
fn run_shell(command: &str, root: &Path, timeout: Duration) -> (Option<i32>, String, bool) {
    let child = Command::new("sh")
        .arg("-c")
        .arg(format!("exec 2>&1; {command}"))
        .current_dir(root)
        .env("CARGO_TERM_COLOR", "never")
        .env("NO_COLOR", "1")
        .env("FORCE_COLOR", "0")
        .env("CI", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .process_group(0)
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return (None, format!("could not start: {e}"), false),
    };
    let mut out = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(o) = out.as_mut() {
            let _ = o.read_to_string(&mut s);
        }
        s
    });
    let running = crate::proctree::Running::start();
    let until = Instant::now() + timeout;
    let (code, timed_out) = loop {
        match child.try_wait() {
            Ok(Some(status)) => break (status.code(), false),
            Ok(None) if Instant::now() >= until => {
                // The whole tree: cargo and its test binary, node and the servers it started.
                crate::proctree::stop(&mut child);
                break (None, true);
            }
            Ok(None) => {
                if let Some(sig) = crate::proctree::signaled() {
                    // codeos was stopped (Ctrl-C, a closed terminal): the run goes with it.
                    crate::proctree::stop(&mut child);
                    std::process::exit(128 + sig);
                }
                std::thread::sleep(Duration::from_millis(50))
            }
            Err(_) => break (None, false),
        }
    };
    drop(running);
    (code, reader.join().unwrap_or_default(), timed_out)
}


/// `path:line[:col]` at the start of `s`, made relative to `root`; with the rest of `s`.
fn place_in(s: &str, root: &Path) -> Option<(String, String)> {
    let s = s.trim();
    let mut parts = s.splitn(4, ':');
    let path = parts.next()?;
    let line = parts.next()?.trim();
    if path.is_empty() || line.is_empty() || !line.chars().all(|c| c.is_ascii_digit()) || !path.contains('.') {
        return None;
    }
    let mut rest = parts.collect::<Vec<_>>();
    let col = rest.first().filter(|c| !c.is_empty() && c.chars().all(|ch| ch.is_ascii_digit())).map(|c| c.to_string());
    if col.is_some() {
        rest.remove(0);
    }
    let shown = Path::new(path).strip_prefix(root).map(|p| p.display().to_string()).unwrap_or_else(|_| path.to_string());
    let at = match col {
        Some(c) => format!("{shown}:{line}:{c}"),
        None => format!("{shown}:{line}"),
    };
    Some((at, rest.join(":").trim().to_string()))
}

/// The failures in a test tool's output, by what each tool prints.
pub fn failures(language: Language, output: &str, root: &Path) -> Vec<Failure> {
    let lines: Vec<&str> = output.lines().collect();
    let mut out: Vec<Failure> = Vec::new();
    match language {
        Language::Rust => {
            // thread 'tests::x' (123) panicked at src/lib.rs:27:9:
            // assertion `left == right` failed
            //   left: 6000
            for (i, l) in lines.iter().enumerate() {
                let Some(at) = l.find("panicked at ") else { continue };
                let rest = l[at + "panicked at ".len()..].trim_end_matches(':');
                let Some((place, inline)) = place_in(rest, root) else { continue };
                let mut message: Vec<String> = Vec::new();
                if !inline.is_empty() {
                    message.push(inline);
                }
                for m in lines.iter().skip(i + 1) {
                    if m.trim().is_empty() || m.starts_with("note: ") || m.starts_with("stack backtrace") || m.starts_with("test ") || m.starts_with("thread ") {
                        break;
                    }
                    message.push(m.trim_end().to_string());
                }
                out.push(Failure { place, message });
            }
        }
        Language::Go => {
            //     shop_test.go:8: got 6000
            // panic: too much ... then goroutine stacks with \t/path/file.go:15 +0x..
            let mut in_fail = false;
            for (i, l) in lines.iter().enumerate() {
                if l.starts_with("--- FAIL") {
                    in_fail = true;
                    continue;
                }
                if l.starts_with("--- PASS") || l.starts_with("=== RUN") {
                    in_fail = false;
                }
                let t = l.trim_start();
                if (l.starts_with("    ") || in_fail) && t.contains(".go:")
                    && let Some((place, msg)) = place_in(t, root)
                    && !msg.starts_with('+')
                {
                    let mut message = vec![msg];
                    // Continuation lines are indented deeper.
                    let depth = l.len() - t.len();
                    for m in lines.iter().skip(i + 1) {
                        let d = m.len() - m.trim_start().len();
                        if m.trim().is_empty() || d <= depth {
                            break;
                        }
                        message.push(m.trim().to_string());
                    }
                    out.push(Failure { place, message });
                }
                if let Some(p) = l.strip_prefix("panic: ") {
                    // The first frame in the project's own files.
                    let place = lines.iter().skip(i + 1).filter_map(|m| m.trim().split(' ').next()).find_map(|m| {
                        let (pl, _) = place_in(m, root)?;
                        (!pl.starts_with('/') && pl.contains(".go:")).then_some(pl)
                    });
                    out.push(Failure { place: place.unwrap_or_else(|| "panic".into()), message: vec![format!("panic: {p}")] });
                }
            }
        }
        Language::Python => {
            // test_shop.py:6: AssertionError, with the E lines above it.
            for (i, l) in lines.iter().enumerate() {
                if l.starts_with(' ') || !l.contains(".py:") {
                    continue;
                }
                let Some((place, kind)) = place_in(l, root) else { continue };
                if kind.is_empty() || kind.contains(' ') && !kind.ends_with("Error") {
                    continue;
                }
                let mut message: Vec<String> = lines[..i].iter().rev().skip_while(|m| m.trim().is_empty()).take_while(|m| m.starts_with("E ") || m.trim() == "E").map(|m| m[1..].trim().to_string()).collect();
                message.reverse();
                if message.is_empty() {
                    message.push(kind);
                }
                out.push(Failure { place, message });
            }
        }
        Language::Robot => {
            // The place is the test's name here; `locate_robot` turns it into path:line.
            for (name, status, message) in robot_results(output) {
                if status == "failed" {
                    out.push(Failure { place: name.to_string(), message: message.iter().map(|m| m.trim_end().to_string()).filter(|m| !m.is_empty()).collect() });
                }
            }
        }
        Language::Gherkin => {
            // >>> failed features:
            // match failed: EQUALS ... (message lines)
            // classpath:demo/math.feature:9
            // <<<
            let mut inside = false;
            let mut message: Vec<String> = Vec::new();
            for l in &lines {
                let t = l.trim_end();
                if t.starts_with(">>> failed features:") {
                    inside = true;
                    continue;
                }
                if !inside {
                    continue;
                }
                if t == "<<<" {
                    break;
                }
                match karate_place(t, root) {
                    Some(place) => out.push(Failure { place, message: std::mem::take(&mut message) }),
                    None if !t.trim().is_empty() => message.push(t.to_string()),
                    None => {}
                }
            }
        }
        _ => {
            // jest / vitest / bun: a message, then a stack with (path:line:col) or at path:line:col.
            let mut message: Vec<String> = Vec::new();
            for l in &lines {
                let t = l.trim();
                let is_message = t.starts_with("error:") || t.starts_with("Expected") || t.starts_with("Received") || t.starts_with("AssertionError") || t.starts_with("Error:") || t.starts_with("● ") || t.starts_with("FAIL ") && !t.contains('/');
                if is_message {
                    message.push(t.to_string());
                    continue;
                }
                if message.is_empty() {
                    continue;
                }
                let inside = t.find('(').map(|a| t[a + 1..].trim_end_matches(')')).or_else(|| t.strip_prefix("at ")).or_else(|| t.strip_prefix("❯ "));
                if let Some(at) = inside
                    && !at.contains("node_modules")
                    && let Some((place, _)) = place_in(at, root)
                {
                    out.push(Failure { place, message: std::mem::take(&mut message) });
                }
            }
        }
    }
    out.dedup_by(|a, b| a.place == b.place && a.message == b.message);
    out
}

/// The tool's own summary line, if it printed one.
fn summary(output: &str) -> Option<String> {
    // Karate's totals: `scenarios:    3 | passed:     2 | failed: 1`, the last one printed.
    if let Some(l) = output.lines().rev().map(str::trim).find(|l| l.starts_with("scenarios:") && l.contains("| passed:")) {
        return Some(l.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    let starts = ["test result:", "Tests:", "Ran ", " Test Files", "Test Files"];
    output
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| {
            starts.iter().any(|s| l.starts_with(s.trim()))
                || (l.starts_with('=') && (l.contains(" passed") || l.contains(" failed")))
                || l.starts_with("ok  ") || l.starts_with("FAIL\t") || l.starts_with("FAIL ") && l.contains('\t')
                || (l.contains(" pass") && l.contains(" fail") && l.chars().next().is_some_and(|c| c.is_ascii_digit()))
                || (l.ends_with("s") && (l.contains(" passed in ") || l.contains(" failed in ")))
        })
        .map(String::from)
}

/// Whether the run found no test to run: a filter that matched nothing.
fn nothing_ran(language: Language, output: &str, code: Option<i32>) -> bool {
    match language {
        Language::Rust => output.contains("running 0 tests") && !output.lines().any(|l| l.starts_with("running ") && !l.starts_with("running 0 ")),
        Language::Go => output.contains("no tests to run") || output.contains("[no test files]"),
        Language::Python => code == Some(5) || output.contains("no tests ran"),
        Language::Robot => output.contains("contains no tests"),
        // A line with no scenario on it runs nothing and passes.
        Language::Gherkin => summary(output).is_some_and(|s| s.starts_with("scenarios: 0 ")),
        _ => output.contains("No tests found") || output.contains("No test files found") || output.contains("0 pass\n") && output.contains("0 fail"),
    }
}

/// Runs the test (with a line) or the file's tests.
pub fn run(file: &str, line: Option<usize>, timeout: Duration) -> Result<Outcome, String> {
    let path = crate::cli::full_path(file)?;
    let language = Language::detect(&path).ok_or_else(|| format!("{file}: unknown language"))?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{file}: {e}"))?;
    let root = crate::cli::project_root(&path);
    let rel = path.strip_prefix(&root).unwrap_or(&path).to_path_buf();
    let scope = if line.is_some() { Scope::Here } else { Scope::File };
    let (command, label) = testrun::command(language, &root, &rel, &text, line.unwrap_or(1).saturating_sub(1), scope).map_err(|e| {
        if line.is_some() && e.starts_with("No test at the cursor") {
            format!("no test at {file}:{}; leave out the line to run the file's tests", line.unwrap_or(1))
        } else if line.is_some() && e.starts_with("No target at the cursor") {
            format!("no make target at {file}:{}; leave out the line to run the default goal", line.unwrap_or(1))
        } else {
            e
        }
    })?;
    let mut outcome = run_command(language, &root, command, label, timeout);
    if language == Language::Robot {
        locate_robot(&mut outcome, &root, &[rel.to_string_lossy().into_owned()]);
    }
    Ok(outcome)
}

/// Robot names a failed test but not its file: finds each name in `files` (paths in `root`)
/// and makes the place `path:line` of the test's name.
fn locate_robot(o: &mut Outcome, root: &Path, files: &[String]) {
    let tests: Vec<(String, String, usize)> = files
        .iter()
        .filter_map(|f| Some((f, std::fs::read_to_string(root.join(f)).ok()?)))
        .flat_map(|(f, text)| crate::robot::tests(&text).into_iter().map(move |(name, line, _)| (f.clone(), name, line)))
        .collect();
    for failure in &mut o.failures {
        if let Some((f, _, line)) = tests.iter().find(|(_, name, _)| *name == failure.place) {
            failure.place = format!("{f}:{}", line + 1);
        }
    }
}

/// Runs a built test command in `root` and reads its output.
fn run_command(language: Language, root: &Path, command: String, label: String, timeout: Duration) -> Outcome {
    let started = Instant::now();
    let (code, output, timed_out) = run_shell(&command, root, timeout);
    let seconds = started.elapsed().as_secs_f64();
    let failures = failures(language, &output, root);
    let none = nothing_ran(language, &output, code);
    let passed = code == Some(0) && !timed_out && !none;
    let note = if let Some(hint) = (!passed && language == Language::Python).then(|| crate::testrun::missing_pytest(root, &output)).flatten() {
        Some(hint)
    } else if timed_out {
        Some(format!("timed out after {} s (--timeout)", timeout.as_secs()))
    } else if none {
        Some("no test ran: no test matched, or there are none".into())
    } else if !passed && failures.is_empty() {
        Some(format!("exited with code {}", code.map_or("?".into(), |c| c.to_string())))
    } else {
        None
    };
    let all: Vec<String> = output.lines().map(str::to_string).collect();
    let keep = if passed { 0 } else { 40 };
    let tail = all[all.len().saturating_sub(keep)..].to_vec();
    let no_tests = none && !timed_out && failures.is_empty();
    let tests = test_results(language, &output);
    let skipped = skipped_count(&output, &tests);
    Outcome { label, command, passed, note, no_tests, code, seconds, summary: summary(&output), failures, tail, tests, skipped }
}

/// The paths in `git status --porcelain -z` output that still exist after the change: a
/// rename counts as its new name, a deletion not at all.
pub fn parse_porcelain(out: &str) -> Vec<String> {
    let mut files = Vec::new();
    let mut entries = out.split('\0').filter(|e| !e.is_empty());
    while let Some(e) = entries.next() {
        let (Some(status), Some(path)) = (e.get(..2), e.get(3..)) else { continue };
        // A rename or copy is followed by its old name as an entry of its own.
        if status.contains(['R', 'C']) {
            entries.next();
        }
        if !status.contains('D') {
            files.push(path.to_string());
        }
    }
    files
}

/// Runs git in `dir`; its stdout, or its complaint.
pub(crate) fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().map_err(|e| format!("could not run git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!("git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// The git root of `dir` (the working folder when None) and the changed files (paths inside
/// it): uncommitted ones, and with `base` also everything changed since the merge base of
/// `base` and HEAD.
pub(crate) fn changed_files(base: Option<&str>, dir: Option<&Path>) -> Result<(PathBuf, Vec<String>), String> {
    let cwd = match dir {
        Some(d) => crate::cli::full_path(&d.to_string_lossy())?,
        None => std::env::current_dir().map_err(|e| e.to_string())?,
    };
    let top = PathBuf::from(
        git(&cwd, &["rev-parse", "--show-toplevel"])
            .map_err(|_| format!("{} is not inside a git repository: run it in the repository, or give root (a folder in it)", cwd.display()))?
            .trim(),
    );
    let mut files = parse_porcelain(&git(&top, &["status", "--porcelain", "-z", "-uall"])?);
    if let Some(base) = base {
        let merge_base = git(&top, &["merge-base", base, "HEAD"])?;
        let diff = git(&top, &["diff", "--name-only", "-z", "--diff-filter=d", merge_base.trim()])?;
        files.extend(diff.split('\0').filter(|f| !f.is_empty()).map(String::from));
    }
    files.sort();
    files.dedup();
    files.retain(|f| top.join(f).is_file());
    Ok((top, files))
}

/// A test run to make, and the changed files that asked for it.
#[derive(Debug, PartialEq)]
pub struct Planned {
    pub root: PathBuf,
    pub command: String,
    pub label: String,
    pub language: Language,
    pub files: Vec<String>,
}

/// Whether `rel` is a test file by its name, for the languages where a source file has no
/// tests of its own to run.
pub(crate) fn is_test_file(language: Language, rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    match language {
        Language::Python => name.starts_with("test_") || name.ends_with("_test.py") || name == "tests.py",
        Language::JavaScript | Language::TypeScript | Language::Tsx => name.contains(".test.") || name.contains(".spec.") || rel.contains("__tests__/"),
        _ => false,
    }
}

/// The runs for the changed files (absolute paths in `files`), the same commands `codeos test
/// <file>` builds, with identical commands made one. Go runs a package once with no -run
/// filter, so a changed source file is covered as well as a changed test file. A Python or JS
/// source file that is no test file, a Makefile and unknown languages are skipped.
pub fn plan(files: &[PathBuf]) -> Vec<Planned> {
    let mut runs: Vec<Planned> = Vec::new();
    // JS/TS test files of one runner in one project run together: one command, so a build
    // step in the project's script (vite build before Playwright) happens once.
    let mut js: Vec<(PathBuf, crate::jsrunner::Runner, Language, Vec<String>)> = Vec::new();
    let mut suites: Vec<(PathBuf, Language, Vec<String>)> = Vec::new();
    for path in files {
        let Some(language) = Language::detect(path) else { continue };
        let root = crate::cli::project_root(path);
        let rel = path.strip_prefix(&root).unwrap_or(path).to_path_buf();
        let shown = rel.display().to_string();
        if matches!(language, Language::JavaScript | Language::TypeScript | Language::Tsx) {
            if !is_test_file(language, &shown) {
                continue;
            }
            let Ok(runner) = crate::jsrunner::runner_for(&root, &rel) else { continue };
            match js.iter_mut().find(|(r, k, _, _)| *r == root && *k == runner) {
                Some((_, _, _, list)) => list.push(shown),
                None => js.push((root, runner, language, vec![shown])),
            }
            continue;
        }
        // Robot suites and feature files of one project run together too: one robot run, one
        // Maven start. A Robot file with no tests (a resource, only keywords) is skipped.
        if matches!(language, Language::Robot | Language::Gherkin) {
            if language == Language::Robot && std::fs::read_to_string(path).map_or(true, |t| crate::robot::tests(&t).is_empty()) {
                continue;
            }
            match suites.iter_mut().find(|(r, l, _)| *r == root && *l == language) {
                Some((_, _, list)) => list.push(shown),
                None => suites.push((root, language, vec![shown])),
            }
            continue;
        }
        let built = match language {
            Language::Go => {
                let dir = rel.parent().map(|d| d.to_string_lossy().to_string()).unwrap_or_default();
                let pkg = if dir.is_empty() { "./".to_string() } else { format!("./{dir}") };
                Ok((format!("go test {pkg} -v"), if dir.is_empty() { ".".into() } else { dir }))
            }
            Language::Rust => std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| testrun::command(language, &root, &rel, &t, 0, Scope::File)),
            Language::Python if is_test_file(language, &shown) => {
                std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| testrun::command(language, &root, &rel, &t, 0, Scope::File))
            }
            _ => continue,
        };
        let Ok((command, label)) = built else { continue };
        match runs.iter_mut().find(|r| r.root == root && r.command == command) {
            Some(r) => r.files.push(shown),
            None => runs.push(Planned { root, command, label, language, files: vec![shown] }),
        }
    }
    for (root, runner, language, files) in js {
        let command = crate::jsrunner::command_many(&root, runner, &files);
        let label = if files.len() == 1 { files[0].clone() } else { format!("{} test files", files.len()) };
        runs.push(Planned { root, command, label, language, files });
    }
    for (root, language, files) in suites {
        let command = if language == Language::Robot { Ok(testrun::robot_command(&root, &files, None)) } else { testrun::karate_command(&root, &files) };
        let Ok(command) = command else { continue };
        let label = if files.len() == 1 { files[0].clone() } else { format!("{} test files", files.len()) };
        runs.push(Planned { root, command, label, language, files });
    }
    runs
}

/// The one summary line of a `--changed` run: the verdict, the count and the files.
pub fn changed_summary(outcomes: &[Outcome], files: &[String]) -> String {
    if outcomes.is_empty() {
        return "No changed files with tests".into();
    }
    let failed = outcomes.iter().filter(|o| !o.passed).count();
    if failed == 0 && outcomes.iter().all(|o| o.no_tests) {
        return "No tests ran".into();
    }
    let seconds: f64 = outcomes.iter().map(|o| o.seconds).sum();
    let runs = if outcomes.len() == 1 { "run" } else { "runs" };
    let list = files.join(", ");
    if failed == 0 {
        format!("PASSED {} {runs} in {seconds:.1} s  ({list})", outcomes.len())
    } else {
        format!("FAILED {failed} of {} {runs} in {seconds:.1} s  ({list})", outcomes.len())
    }
}

/// What `--changed` ran: the files it covered and each run's outcome.
pub struct Changed {
    pub files: Vec<String>,
    pub outcomes: Vec<Outcome>,
    /// Changed files whose run found no test at all: a warning, not a failure.
    pub untested: Vec<String>,
}

impl Changed {
    pub fn passed(&self) -> bool {
        self.outcomes.iter().all(|o| o.passed)
    }
}

/// Runs the tests of the files changed in git, one run per distinct command.
pub fn run_changed(base: Option<&str>, dir: Option<&Path>, timeout: Duration) -> Result<Changed, String> {
    let (top, files) = changed_files(base, dir)?;
    Ok(run_files(&top, &files, timeout))
}

/// Runs the tests of `files` (paths inside `top`), one run per distinct command.
pub(crate) fn run_files(top: &Path, files: &[String], timeout: Duration) -> Changed {
    let paths: Vec<PathBuf> = files.iter().map(|f| top.join(f)).collect();
    let mut covered: Vec<String> = Vec::new();
    let mut outcomes = Vec::new();
    let mut untested = Vec::new();
    for p in plan(&paths) {
        let mut o = run_command(p.language, &p.root, p.command, p.label, timeout);
        if p.language == Language::Robot {
            locate_robot(&mut o, &p.root, &p.files);
        }
        if o.no_tests {
            untested.extend(p.files.iter().filter(|f| !untested.contains(*f)).cloned().collect::<Vec<_>>());
            continue;
        }
        for f in &p.files {
            if !covered.contains(f) {
                covered.push(f.clone());
            }
        }
        outcomes.push(o);
    }
    Changed { files: covered, outcomes, untested }
}

/// The `--changed` report: the summary line, then each failing run as `codeos test` shows it.
pub fn changed_text(c: &Changed) -> String {
    let mut out = format!("{}\n", changed_summary(&c.outcomes, &c.files));
    if !c.untested.is_empty() {
        out.push_str(&format!("Without tests (warning): {}\n", c.untested.join(", ")));
    }
    for o in c.outcomes.iter().filter(|o| !o.passed) {
        out.push('\n');
        out.push_str(&text(o));
    }
    out
}

pub fn changed_json(c: &Changed) -> Value {
    json!({
        "ok": true,
        "passed": c.passed(),
        "files": c.files,
        "untested_files": c.untested,
        "runs": c.outcomes.iter().map(to_json).collect::<Vec<_>>(),
    })
}

pub fn text(o: &Outcome) -> String {
    let verdict = if o.passed { "PASSED" } else { "FAILED" };
    let mut out = format!("{verdict} {} in {:.1} s  ({})\n", o.label, o.seconds, o.command);
    if let Some(n) = &o.note {
        out.push_str(&format!("  {n}\n"));
    }
    for f in &o.failures {
        let mut lines = f.message.iter();
        out.push_str(&format!("  {}  {}\n", f.place, lines.next().map_or("", String::as_str)));
        for m in lines.take(12) {
            out.push_str(&format!("      {m}\n"));
        }
    }
    if let Some(s) = &o.summary {
        out.push_str(&format!("  {s}\n"));
    }
    if !o.tail.is_empty() {
        out.push_str(&format!("\nOutput (last {} lines):\n", o.tail.len()));
        for l in &o.tail {
            out.push_str(&format!("  {l}\n"));
        }
    }
    out
}

pub fn to_json(o: &Outcome) -> Value {
    json!({
        "ok": true,
        "passed": o.passed,
        "label": o.label,
        "command": o.command,
        "note": o.note,
        "no_tests": o.no_tests,
        "exit_code": o.code,
        "seconds": (o.seconds * 10.0).round() / 10.0,
        "summary": o.summary,
        "failures": o.failures.iter().map(|f| json!({ "place": f.place, "message": f.message })).collect::<Vec<_>>(),
        "tests": o.tests.iter().map(|t| json!({ "name": t.name, "status": t.status })).collect::<Vec<_>>(),
        "skipped": o.skipped,
        "output": o.tail,
    })
}

/// `codeos test ...`; the exit code.
pub fn cli(args: &[String]) -> i32 {
    let mut as_json = false;
    let mut timeout = Duration::from_secs(600);
    let mut positional = Vec::new();
    let mut changed = false;
    let mut base: Option<String> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => as_json = true,
            "--changed" => changed = true,
            "--base" => match it.next() {
                Some(b) => base = Some(b.clone()),
                None => {
                    eprintln!("codeos test: --base needs a git ref\n\n{USAGE}");
                    return 2;
                }
            },
            "--timeout" => match it.next().and_then(|v| v.parse().ok()) {
                Some(s) => timeout = Duration::from_secs(s),
                None => {
                    eprintln!("codeos test: --timeout needs seconds\n\n{USAGE}");
                    return 2;
                }
            },
            "-h" | "--help" => {
                println!("{USAGE}");
                return 0;
            }
            s if s.starts_with('-') => {
                eprintln!("codeos test: unknown option {s}\n\n{USAGE}");
                return 2;
            }
            _ => positional.push(a.clone()),
        }
    }
    if changed || base.is_some() {
        if !changed || !positional.is_empty() {
            eprintln!("codeos test: --changed takes no file, and --base goes with --changed\n\n{USAGE}");
            return 2;
        }
        return match run_changed(base.as_deref(), None, timeout) {
            Ok(c) => {
                if as_json {
                    println!("{}", changed_json(&c));
                } else {
                    print!("{}", changed_text(&c));
                }
                if c.passed() { 0 } else { 1 }
            }
            Err(e) => {
                if as_json {
                    println!("{}", json!({ "ok": false, "error": e }));
                } else {
                    eprintln!("codeos test: {e}");
                }
                1
            }
        };
    }
    let [arg] = positional.as_slice() else {
        eprintln!("{USAGE}");
        return 2;
    };
    let (file, line) = target(arg);
    match run(&file, line, timeout) {
        Ok(o) => {
            if as_json {
                println!("{}", to_json(&o));
            } else {
                print!("{}", text(&o));
            }
            if o.passed { 0 } else { 1 }
        }
        Err(e) => {
            if as_json {
                println!("{}", json!({ "ok": false, "error": e }));
            } else {
                eprintln!("codeos test: {e}");
            }
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_test_result_is_read_with_skips() {
        let go = "=== RUN   TestA\n--- PASS: TestA (0.00s)\n=== RUN   TestB\n    b_test.go:9: not on CI\n--- SKIP: TestB (0.00s)\n--- FAIL: TestC (0.01s)\n    --- PASS: TestC/sub (0.00s)\nFAIL\n";
        let r = test_results(Language::Go, go);
        let got: Vec<(&str, &str)> = r.iter().map(|t| (t.name.as_str(), t.status)).collect();
        assert_eq!(got, [("TestA", "passed"), ("TestB", "skipped"), ("TestC", "failed"), ("TestC/sub", "passed")]);
        assert_eq!(skipped_count(go, &r), 1);

        let rust = "running 3 tests\ntest a::x ... ok\ntest a::y ... ignored, needs bend\ntest a::z ... FAILED\n\ntest result: FAILED. 1 passed; 1 failed; 1 ignored\n";
        let r = test_results(Language::Rust, rust);
        let got: Vec<(&str, &str)> = r.iter().map(|t| (t.name.as_str(), t.status)).collect();
        assert_eq!(got, [("a::x", "passed"), ("a::y", "skipped"), ("a::z", "failed")]);

        // Tools without a line per test: the summary's count.
        assert_eq!(skipped_count("2 passed, 1 skipped in 0.03s\n", &[]), 1);
        assert_eq!(skipped_count("Tests:       1 skipped, 4 passed, 5 total\n", &[]), 1);
        assert_eq!(skipped_count(" 3 pass\n 2 skip\n 0 fail\n", &[]), 2);
        assert_eq!(skipped_count("4 passed in 0.02s\n", &[]), 0);
    }

    #[test]
    fn targets_take_an_optional_line_and_column() {
        assert_eq!(target("src/a.rs:12"), ("src/a.rs".to_string(), Some(12)));
        assert_eq!(target("src/a.rs:12:5"), ("src/a.rs".to_string(), Some(12)));
        assert_eq!(target("src/a.rs"), ("src/a.rs".to_string(), None));
    }

    #[test]
    fn rust_panics_become_failures() {
        let out = "running 1 test\ntest tests::t ... FAILED\n\nfailures:\n\n---- tests::t stdout ----\n\nthread 'tests::t' (38) panicked at src/lib.rs:27:9:\nassertion `left == right` failed\n  left: 6000\n right: 6001\nnote: run with `RUST_BACKTRACE=1`\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored\n";
        let f = failures(Language::Rust, out, Path::new("/p"));
        assert_eq!(f, vec![Failure { place: "src/lib.rs:27:9".into(), message: vec!["assertion `left == right` failed".into(), "  left: 6000".into(), " right: 6001".into()] }]);
        assert_eq!(summary(out).as_deref(), Some("test result: FAILED. 0 passed; 1 failed; 0 ignored"));
        assert!(nothing_ran(Language::Rust, "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out\n", Some(0)));
        assert!(!nothing_ran(Language::Rust, "running 0 tests\nrunning 1 test\n", Some(0)));
    }

    #[test]
    fn go_errors_and_panics_become_failures() {
        let out = "=== RUN   TestTotal\n    shop_test.go:8: got 6000\n        want 6001\n--- FAIL: TestTotal (0.00s)\nFAIL\nFAIL\tshop\t0.2s\n";
        let f = failures(Language::Go, out, Path::new("/p"));
        assert_eq!(f, vec![Failure { place: "shop_test.go:8".into(), message: vec!["got 6000".into(), "want 6001".into()] }]);
        let panic = "--- FAIL: TestTotal (0.00s)\npanic: too much [recovered]\n\ngoroutine 7 [running]:\ntesting.tRunner.func1()\n\t/usr/local/go/src/testing/testing.go:1734 +0x2a\nshop.Total(...)\n\t/p/shop.go:15 +0x84\n";
        let f = failures(Language::Go, panic, Path::new("/p"));
        assert_eq!(f.last().unwrap(), &Failure { place: "shop.go:15".into(), message: vec!["panic: too much [recovered]".into()] });
    }

    #[test]
    fn pytest_and_js_failures() {
        let py = "    def test_total():\n>       assert total(items) == 6001\nE       AssertionError: assert 6000 == 6001\nE        +  where 6000 = total([])\n\ntest_shop.py:6: AssertionError\n=== short test summary info ===\nFAILED test_shop.py::test_total - AssertionError\n1 failed in 0.04s\n";
        let f = failures(Language::Python, py, Path::new("/p"));
        assert_eq!(f, vec![Failure { place: "test_shop.py:6".into(), message: vec!["AssertionError: assert 6000 == 6001".into(), "+  where 6000 = total([])".into()] }]);
        assert_eq!(summary(py).as_deref(), Some("1 failed in 0.04s"));
        let bun = "shop.test.ts:\n4 |   expect(total()).toBe(6001);\nerror: expect(received).toBe(expected)\n\nExpected: 6001\nReceived: 6000\n\n      at <anonymous> (/p/shop.test.ts:4:19)\n(fail) total [0.20ms]\n\n 0 pass\n 1 fail\n";
        let f = failures(Language::TypeScript, bun, Path::new("/p"));
        assert_eq!(f, vec![Failure { place: "shop.test.ts:4:19".into(), message: vec!["error: expect(received).toBe(expected)".into(), "Expected: 6001".into(), "Received: 6000".into()] }]);
    }

    #[test]
    fn porcelain_lists_existing_files() {
        let out = " M src/a.rs\0A  src/new.rs\0?? notes/x.py\0 D src/gone.rs\0R  src/b.rs\0src/old.rs\0D  src/c.rs\0MM with space.go\0";
        assert_eq!(parse_porcelain(out), vec!["src/a.rs", "src/new.rs", "notes/x.py", "src/b.rs", "with space.go"]);
        assert!(parse_porcelain("").is_empty());
    }

    #[test]
    fn plan_dedupes_identical_commands() {
        let dir = std::env::temp_dir().join(format!("codeos-plan-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("shop")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "").unwrap();
        for f in ["src/a.rs", "shop/a.go", "shop/b_test.go", "util.py", "test_util.py", "README.md"] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        let files: Vec<PathBuf> = ["src/a.rs", "src/a.rs", "shop/a.go", "shop/b_test.go", "util.py", "test_util.py", "README.md"].iter().map(|f| dir.join(f)).collect();
        let runs = plan(&files);
        let commands: Vec<&str> = runs.iter().map(|r| r.command.as_str()).collect();
        assert_eq!(commands[..2], ["cargo test 'a::'", "go test ./shop -v"]);
        assert!(commands[2].ends_with(" -m pytest -q 'test_util.py'"), "{}", commands[2]);
        assert_eq!(runs[1].files, ["shop/a.go", "shop/b_test.go"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    const ROBOT_OUT: &str = "==============================================================================\nLogin                                                                         \n==============================================================================\nAdds                                                                  | PASS |\n------------------------------------------------------------------------------\nWrong Sum                                                             | FAIL |\nsum is off: 2 != 3\n------------------------------------------------------------------------------\nLater                                                                 | SKIP |\nnot ready\n------------------------------------------------------------------------------\nLogin                                                                 | FAIL |\n3 tests, 1 passed, 1 failed, 1 skipped\n==============================================================================\nOutput:  /tmp/codeos-robot/output.xml\n";

    #[test]
    fn robot_results_failures_and_summary() {
        let r = test_results(Language::Robot, ROBOT_OUT);
        let got: Vec<(&str, &str)> = r.iter().map(|t| (t.name.as_str(), t.status)).collect();
        assert_eq!(got, [("Adds", "passed"), ("Wrong Sum", "failed"), ("Later", "skipped")]);
        assert_eq!(skipped_count(ROBOT_OUT, &r), 1);
        let f = failures(Language::Robot, ROBOT_OUT, Path::new("/p"));
        assert_eq!(f, [Failure { place: "Wrong Sum".into(), message: vec!["sum is off: 2 != 3".into()] }]);
        assert_eq!(summary(ROBOT_OUT).as_deref(), Some("3 tests, 1 passed, 1 failed, 1 skipped"));
        assert!(nothing_ran(Language::Robot, "[ ERROR ] Suite 'Login' contains no tests matching name 'Nope'.\n", Some(252)));
        assert!(!nothing_ran(Language::Robot, ROBOT_OUT, Some(1)));

        // The test's name becomes its place in the file.
        let dir = std::env::temp_dir().join(format!("codeos-robot-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("tests")).unwrap();
        std::fs::write(dir.join("tests/login.robot"), "*** Test Cases ***\nAdds\n    Log    1\n\nWrong Sum\n    Log    2\n").unwrap();
        let mut o = run_command(Language::Robot, &dir, format!("printf '%s' {}", testrun::quote(ROBOT_OUT)), "x".into(), Duration::from_secs(10));
        locate_robot(&mut o, &dir, &["tests/login.robot".into()]);
        assert_eq!(o.failures[0].place, "tests/login.robot:5");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn karate_failures_point_at_the_feature_line() {
        let out = "scenarios:  2 | passed:  1 | failed:  1 | time: 0.0436\nKarate version: 1.5.1\n======================================================\nelapsed:   1.27 | threads:    2 | thread time: 0.05 \nfeatures:     2 | skipped:    0 | efficiency: 0.02\nscenarios:    3 | passed:     2 | failed: 1\n======================================================\n>>> failed features:\nmatch failed: EQUALS\n  $ | not equal | match failed for name: 'n' (MAP:MAP)\n  {\"n\":1}\n  {\"n\":2}\n\nclasspath:demo/math.feature:9\n<<<\n[ERROR] Tests run: 1, Failures: 1\n";
        let dir = std::env::temp_dir().join(format!("codeos-karate-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src/test/java/demo")).unwrap();
        std::fs::write(dir.join("src/test/java/demo/math.feature"), "Feature: m\n").unwrap();
        let f = failures(Language::Gherkin, out, &dir);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].place, "src/test/java/demo/math.feature:9");
        assert_eq!(f[0].message[0], "match failed: EQUALS");
        assert_eq!(f[0].message.len(), 4);
        assert_eq!(summary(out).as_deref(), Some("scenarios: 3 | passed: 2 | failed: 1"));
        assert!(nothing_ran(Language::Gherkin, "scenarios:    0 | passed:     0 | failed: 0\n", Some(0)));
        assert!(!nothing_ran(Language::Gherkin, out, Some(1)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn robot_and_karate_commands_and_plans() {
        let dir = std::env::temp_dir().join(format!("codeos-suites-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src/test/java/demo")).unwrap();
        std::fs::create_dir_all(dir.join("robot")).unwrap();
        std::fs::write(dir.join("pom.xml"), "<project/>").unwrap();
        std::fs::write(dir.join("src/test/java/demo/Helper.java"), "class Helper {}").unwrap();
        std::fs::write(dir.join("src/test/java/demo/OneTest.java"), "import com.intuit.karate.junit5.Karate;\nclass OneTest { @Karate.Test Karate t() { return Karate.run(\"a\"); } }").unwrap();
        std::fs::write(dir.join("src/test/java/demo/AllTest.java"), "import com.intuit.karate.Runner;\nclass AllTest { void t() { Runner.path(\"classpath:demo\").parallel(4); } }").unwrap();
        let feature = "Feature: f\n  Background:\n    * def a = 1\n  Scenario: one\n    * match a == 1\n";
        std::fs::write(dir.join("src/test/java/demo/a.feature"), feature).unwrap();
        std::fs::write(dir.join("src/test/java/demo/b.feature"), feature).unwrap();
        let suite = "*** Test Cases ***\nIt Works\n    Log    1\n";
        std::fs::write(dir.join("robot/a.robot"), suite).unwrap();
        std::fs::write(dir.join("robot/keys.resource"), "*** Keywords ***\nK\n    Log    1\n").unwrap();

        // The runner that runs in parallel is the one to use.
        assert_eq!(testrun::karate_runner(&dir).as_deref(), Some("AllTest"));
        let rel = Path::new("src/test/java/demo/a.feature");
        let (here, label) = testrun::command(Language::Gherkin, &dir, rel, feature, 4, Scope::Here).unwrap();
        assert_eq!(here, "mvn -q test -Dtest=AllTest -Dsurefire.failIfNoSpecifiedTests=false -Dkarate.options='src/test/java/demo/a.feature:4'");
        assert_eq!(label, "one");
        assert!(testrun::command(Language::Gherkin, &dir, rel, feature, 2, Scope::Here).is_err(), "the Background is no scenario");
        let (r, label) = testrun::command(Language::Robot, &dir, Path::new("robot/a.robot"), suite, 2, Scope::Here).unwrap();
        assert!(r.ends_with(" -m robot --consolecolors off --console verbose --outputdir \"${TMPDIR:-/tmp}/codeos-robot\" --test 'It Works' 'robot/a.robot'"), "{r}");
        assert_eq!(label, "It Works");
        assert!(testrun::command(Language::Robot, &dir, Path::new("robot/keys.resource"), "*** Keywords ***\nK\n", 0, Scope::File).is_err());

        let files: Vec<PathBuf> = ["src/test/java/demo/a.feature", "src/test/java/demo/b.feature", "robot/a.robot", "robot/keys.resource"].iter().map(|f| dir.join(f)).collect();
        let runs = plan(&files);
        let commands: Vec<&str> = runs.iter().map(|r| r.command.as_str()).collect();
        assert_eq!(commands.len(), 2, "{commands:?}");
        assert!(commands[0].ends_with("'src/test/java/demo/a.feature src/test/java/demo/b.feature'"), "{}", commands[0]);
        assert!(commands[1].ends_with(" 'robot/a.robot'"), "{}", commands[1]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn changed_summary_counts_runs() {
        let o = |passed| Outcome { label: "l".into(), command: "c".into(), passed, note: None, no_tests: false, code: Some(0), seconds: 1.0, summary: None, failures: vec![], tail: vec![], tests: vec![], skipped: 0 };
        let files = vec!["a.rs".to_string(), "b.rs".to_string()];
        assert_eq!(changed_summary(&[], &[]), "No changed files with tests");
        assert_eq!(changed_summary(&[o(true), o(true)], &files), "PASSED 2 runs in 2.0 s  (a.rs, b.rs)");
        assert_eq!(changed_summary(&[o(true), o(false), o(true)], &files), "FAILED 1 of 3 runs in 3.0 s  (a.rs, b.rs)");
    }
}
