//! A change to tests alone cannot change an answer of the program, but a test that fails or
//! that fails now and then costs everybody who comes after. So the changed tests are run three
//! times in the new version, with a real clock and real random numbers, and must pass each time.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::classify::{Change, Kind};
use super::compare::{Side, UNFINISHED};
use super::{Options, Reason, golang, python, trees};
use crate::syntax::Language;

/// What to run: test files and folders of tests, from the project's folder.
#[derive(Debug, Default, PartialEq)]
struct Targets {
    python: BTreeSet<String>,
    go: BTreeSet<String>,
}

fn is_go_test(path: &str) -> bool {
    path.ends_with("_test.go")
}

fn is_python_test(path: &str) -> bool {
    path.ends_with(".py") && !path.ends_with("conftest.py") && crate::testcli::is_test_file(Language::Python, path)
}

/// The nearest folder at or above a file that has tests, in the languages it has them in.
fn folder(tree: &Path, path: &str, out: &mut Targets) {
    let mut dir = Path::new(path).parent();
    while let Some(d) = dir {
        let below: Vec<String> = ignore::WalkBuilder::new(tree.join(d)).standard_filters(false).build().flatten().filter(|e| e.path().is_file()).filter_map(|e| Some(e.path().strip_prefix(tree).ok()?.display().to_string())).collect();
        let (go, py) = (below.iter().any(|f| is_go_test(f)), below.iter().any(|f| is_python_test(f)));
        // What Python tests share says nothing to a Go test, and the other way around.
        let (go, py) = (go && !path.ends_with(".py"), py && !path.ends_with(".go"));
        if go {
            out.go.extend(below.into_iter().filter(|f| is_go_test(f)));
        }
        if py {
            out.python.insert(if d.as_os_str().is_empty() { ".".into() } else { d.display().to_string() });
        }
        if go || py {
            return;
        }
        dir = d.parent();
    }
}

fn targets(tree: &Path, paths: &[&str]) -> Targets {
    let mut out = Targets::default();
    let is_there = |p: &str| tree.join(p).is_file();
    for p in paths.iter().filter(|p| is_there(p)) {
        if is_go_test(p) {
            out.go.insert(p.to_string());
        } else if is_python_test(p) {
            out.python.insert(p.to_string());
        }
    }
    let found = out != Targets::default();
    for p in paths.iter().filter(|p| !is_there(p) || !is_go_test(p) && !is_python_test(p)) {
        // What tests are made of matters to all its neighbors, a data file to the test that
        // came with it.
        if !found || p.ends_with(".py") && is_there(p) {
            folder(tree, p, &mut out);
        }
    }
    // A folder has its files in it.
    let folders: Vec<String> = out.python.iter().filter(|p| !p.ends_with(".py")).cloned().collect();
    out.python.retain(|p| !folders.iter().any(|f| f != p && (f == "." || p.starts_with(&format!("{f}/")))));
    out
}

/// What stops a change to tests alone, and how many tests passed.
pub fn check(o: &Options, top: &Path, merged: &str, changes: &[Change]) -> Result<(Vec<Reason>, usize), String> {
    let paths: Vec<&str> = changes.iter().filter(|c| c.kind == Kind::Tests).map(|c| c.path.as_str()).collect();
    if paths.is_empty() {
        return Ok((Vec::new(), 0));
    }
    let dir = trees::Temp::new()?;
    let tree = dir.path().join("new").join("project");
    trees::write(top, merged, &tree)?;
    trees::same_age(&tree);
    let t = targets(&tree, &paths);
    if t == Targets::default() {
        return Ok((vec![Reason::new("tests-alone", format!("{} changed and there is no Go or Python test to run it with", paths[0]))], 0));
    }
    let mut reasons = Vec::new();
    let mut passed = 0;
    let mut judged = |name: &str, runs: Result<(Vec<Side>, Vec<Reason>), String>| match runs {
        Ok((runs, lacks)) => {
            passed += runs.iter().map(Side::passed_calls).min().unwrap_or(0);
            let found = judge(&runs);
            if !found.is_empty() {
                reasons.extend(found);
                reasons.extend(lacks);
            }
        }
        Err(e) => reasons.push(Reason::new("not-run", format!("{name} could not be run: {e}"))),
    };
    if !t.python.is_empty() {
        trees::built(top, &tree);
        let tests: Vec<String> = t.python.into_iter().collect();
        judged("Python", python::alone(o, top, dir.path(), &tree, &tests));
    }
    if !t.go.is_empty() {
        let files: Vec<Change> = t.go.iter().map(|p| Change { path: p.clone(), kind: Kind::Tests, ..Change::default() }).collect();
        judged("Go", golang::alone(o, dir.path(), &tree, &files.iter().collect::<Vec<_>>()).map(|r| (r, Vec::new())));
    }
    Ok((reasons, passed))
}

/// Whether the tests check as much as before when both versions run, each with its own test
/// files. New files of tests take nothing away and are not a reason to look.
pub fn less(o: &Options, top: &Path, base: &str, merged: &str, changes: &[Change]) -> Result<Vec<Reason>, String> {
    let had = |p: &str| trees::git(top, &["cat-file", "-e", &format!("{base}:{p}")]).is_ok();
    let paths: Vec<&str> = changes.iter().filter(|c| c.kind == Kind::Tests).map(|c| c.path.as_str()).collect();
    if paths.iter().all(|p| (is_go_test(p) || is_python_test(p)) && !had(p)) {
        return Ok(Vec::new());
    }
    let dir = trees::Temp::new()?;
    let (old, new) = (dir.path().join("old").join("project"), dir.path().join("new").join("project"));
    trees::write(top, base, &old)?;
    trees::write(top, merged, &new)?;
    let before = targets(&old, &paths);
    let mut after = targets(&new, &paths);
    let there = |of: &BTreeSet<String>| of.iter().filter(|p| new.join(p).exists()).cloned().collect::<Vec<_>>();
    after.python.extend(there(&before.python));
    after.go.extend(there(&before.go));
    let gone = super::weaker::gone(top, base, merged, changes);
    let mut out = Vec::new();
    let mut judged = |name: &str, runs: Result<[Side; 2], String>| match runs {
        Ok(runs) => {
            let left = runs.iter().find(|r| !r.ended || r.unfinished(&r.collected).next().is_some());
            // Without a test that passed before, nothing can be less.
            if let Some(r) = left.filter(|_| !runs[0].checks.is_empty()) {
                out.push(Reason::new("not-run", format!("whether the changed tests check less than before is not known: they {UNFINISHED}: {}", r.tail.trim())));
            } else {
                out.extend(super::weaker::switched_off(&runs[0].checks, &runs[1].checks, &gone));
            }
        }
        Err(e) => out.push(Reason::new("not-run", format!("{name} could not be run: {e}"))),
    };
    if !before.python.is_empty() {
        trees::built(top, &old);
        trees::built(top, &new);
        let [a, b] = [&before, &after].map(|t| t.python.iter().cloned().collect::<Vec<_>>());
        judged("Python", python::counted(o, top, dir.path(), [(&old, &a), (&new, &b)]));
    }
    if !before.go.is_empty() {
        let [a, b] = [&before, &after].map(|t| t.go.iter().map(|p| Change { path: p.clone(), kind: Kind::Tests, ..Change::default() }).collect::<Vec<_>>());
        judged("Go", golang::counted(o, dir.path(), [(&old, &a.iter().collect::<Vec<_>>()), (&new, &b.iter().collect::<Vec<_>>())]));
    }
    Ok(out)
}

/// Runs of the same tests: each must end, and pass each time.
fn judge(runs: &[Side]) -> Vec<Reason> {
    let stop = |text: String| Reason::new("tests-alone", text);
    let names: BTreeSet<&String> = runs.iter().flat_map(|r| r.tests.iter().filter(|t| !t.1.0).map(|t| t.0)).collect();
    let mut out = Vec::new();
    for name in names {
        let failed: Vec<&str> = runs.iter().filter_map(|r| r.tests.get(name)).filter(|t| !t.0).map(|t| t.1.as_str()).collect();
        let why = failed.iter().find(|w| !w.is_empty()).map(|w| format!(": {}", w.lines().next().unwrap_or(w))).unwrap_or_default();
        out.push(stop(if failed.len() == runs.len() { format!("the changed tests do not pass: {name} fails{why}") } else { format!("the changed tests are flaky: {name} fails in {} of {} runs{why}", failed.len(), runs.len()) }));
    }
    if let Some(r) = runs.iter().find(|r| !r.ended || r.unfinished(&r.collected).next().is_some()) {
        let left = r.unfinished(&r.collected).count();
        let tail = r.tail.trim();
        out.push(stop(if left > 0 { format!("{left} of {} changed tests {UNFINISHED} (--timeout gives them more): {}", r.collected.len(), r.unfinished(&r.collected).next().map_or(tail, |t| t.as_str())) } else { format!("the changed tests {UNFINISHED}: {tail}") }));
    } else if let Some(r) = runs.iter().find(|r| r.passed_calls() == 0)
        && out.is_empty()
    {
        out.push(stop(format!("none of the changed tests ran: {}", r.tail.trim())));
    }
    out
}

/// Copies of a tree for runs at the same time: what tests write would meet.
pub fn three(tree: &Path) -> Result<[PathBuf; 3], String> {
    Ok([tree.to_path_buf(), python::twin(tree, "ne2")?, python::twin(tree, "ne3")?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_changed_test_file_has_run() {
        let t = trees::Temp::new().unwrap();
        for f in ["tests/test_a.py", "tests/conftest.py", "tests/data/a.json", "tests/sub/test_b.py", "x/a_test.go", "x/testdata/in.txt", "helpers/util.py"] {
            let p = t.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "").unwrap();
        }
        let of = |paths: &[&str]| {
            let t = targets(t.path(), paths);
            (t.python.into_iter().collect::<Vec<_>>().join(" "), t.go.into_iter().collect::<Vec<_>>().join(" "))
        };
        let is = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(of(&["tests/test_a.py", "tests/data/a.json"]), is("tests/test_a.py", ""));
        assert_eq!(of(&["tests/data/a.json"]), is("tests", ""));
        assert_eq!(of(&["tests/sub/test_b.py", "tests/conftest.py"]), is("tests", ""));
        assert_eq!(of(&["x/testdata/in.txt"]), is("", "x/a_test.go"));
        assert_eq!(of(&["x/testdata/gone.txt"]), is("", "x/a_test.go"));
    }

    #[test]
    fn a_changed_test_must_pass_every_time() {
        let run = |passed: &[bool], ended: bool| Side { tests: passed.iter().enumerate().map(|(i, p)| (format!("t{i}"), (*p, String::new()))).collect(), passes: passed.iter().filter(|p| **p).count(), ended, ..Side::default() };
        let said = |runs: &[Side]| judge(runs).into_iter().map(|r| r.text).collect::<Vec<_>>();
        assert!(said(&[run(&[true], true), run(&[true], true), run(&[true], true)]).is_empty());
        assert_eq!(said(&[run(&[true], true), run(&[false], true), run(&[true], true)]), ["the changed tests are flaky: t0 fails in 1 of 3 runs"]);
        assert_eq!(said(&[run(&[false], true), run(&[false], true)]), ["the changed tests do not pass: t0 fails"]);
        assert_eq!(said(&[run(&[true], true), run(&[true], false)]), ["the changed tests did not finish: "]);
        assert_eq!(said(&[run(&[], true)]), ["none of the changed tests ran: "]);
    }
}
