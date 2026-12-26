//! Tests are what the gate leans on, so a change may add to them but not take away: a removed
//! or skipped test and a test that checks less stop the merge, whatever else is the same.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::Reason;
use super::classify::{self, Change, Kind};
use super::trees::git;

/// Words that keep a test from running or from counting.
const SKIPS: [&str; 14] = ["skip(", "skipif(", "skipIf(", "skipUnless(", "SkipTest", "importorskip(", "xfail", "flaky", "collect_ignore", "deselect", ".Skip(", ".Skipf(", ".SkipNow(", "+build"];
const CHECKS: [&str; 10] = ["assert", "raises(", "warns(", ".Error(", ".Errorf(", ".Fatal(", ".Fatalf(", "require.", ".Fail(", ".FailNow("];

fn is_test_name(name: &str) -> bool {
    let last = name.rsplit('.').next().unwrap_or(name);
    ["test", "Test", "Fuzz", "Example"].iter().any(|p| last.starts_with(p))
}

/// The lines that are not comments.
fn code_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter(|l| {
        let l = l.trim_start();
        !l.starts_with('#') && (!l.starts_with("//") || l.starts_with("//go:build"))
    })
}

fn count(text: &str, words: &[&str]) -> usize {
    code_lines(text).filter(|l| words.iter().any(|w| l.contains(w))).count()
}

/// What one version of the test files has: each function with its text, per file.
type Files = BTreeMap<String, (String, BTreeMap<String, String>)>;

fn read(path: &str, text: String) -> (String, BTreeMap<String, String>) {
    let lines: Vec<&str> = text.lines().collect();
    let functions = classify::function_lines(path, &text)
        .into_iter()
        .map(|(name, (from, to))| (name, lines[from.saturating_sub(1).min(lines.len())..to.min(lines.len())].join("\n")))
        .collect();
    (text, functions)
}

fn compare(old: &Files, new: &Files) -> Vec<Reason> {
    let mut out = Vec::new();
    let now: BTreeSet<&str> = new.values().flat_map(|(_, f)| f.keys()).map(|n| n.rsplit('.').next().unwrap_or(n)).collect();
    for (path, (text, functions)) in old {
        let empty = (String::new(), BTreeMap::new());
        let (new_text, new_functions) = new.get(path).unwrap_or(&empty);
        let gone: Vec<&String> = functions.keys().filter(|n| is_test_name(n) && !new_functions.contains_key(*n) && !now.contains(n.rsplit('.').next().unwrap_or(n))).collect();
        if let Some(first) = gone.first() {
            let more = if gone.len() > 1 { format!(" (and {} more)", gone.len() - 1) } else { String::new() };
            out.push(Reason::new("weaker-test", format!("{path}: the test {first}{more} is removed")));
        }
        if count(new_text, &SKIPS) > count(text, &SKIPS) || (!text.contains("//go:build") && new_text.contains("//go:build")) {
            out.push(Reason::new("weaker-test", format!("{path}: tests are skipped or allowed to fail that were not before")));
        }
        for (name, body) in functions {
            if new_functions.get(name).is_some_and(|b| count(b, &CHECKS) < count(body, &CHECKS)) {
                out.push(Reason::new("weaker-test", format!("{path}: {name} checks less than before")));
            }
        }
    }
    out
}

fn version(top: &Path, tree: &str, changes: &[Change]) -> Files {
    changes
        .iter()
        .filter(|c| c.kind == Kind::Tests && (c.path.ends_with(".py") || c.path.ends_with(".go")))
        .filter_map(|c| Some((c.path.clone(), read(&c.path, git(top, &["show", &format!("{tree}:{}", c.path)]).ok()?))))
        .collect()
}

/// What the changed tests no longer check.
pub fn check(top: &Path, base: &str, merged: &str, changes: &[Change]) -> Vec<Reason> {
    compare(&version(top, base, changes), &version(top, merged, changes))
}

/// The tests a change adds or edits that fail, given all that fail in both versions: they were
/// written for this change, so it does not do what they say.
pub fn still_failing<'a>(top: &Path, base: &str, merged: &str, changes: &[Change], failing: &'a [String]) -> Vec<&'a String> {
    if failing.is_empty() {
        return Vec::new();
    }
    let (old, new) = (version(top, base, changes), version(top, merged, changes));
    let edited: BTreeSet<&str> = new.iter().flat_map(|(p, (_, f))| f.iter().filter(|(n, b)| is_test_name(n) && old.get(p).and_then(|o| o.1.get(*n)) != Some(b)).map(|(n, _)| n.rsplit('.').next().unwrap_or(n))).collect();
    failing.iter().filter(|t| edited.contains(plain_name(t))).collect()
}

/// `test_a` of `tests/test_a.py::A::test_a[1.5-x]`, `TestA` of `example.com/a/v2.TestA/part`.
fn plain_name(test: &str) -> &str {
    let t = test.split('[').next().unwrap_or(test);
    match t.rsplit_once("::") {
        Some((_, name)) => name,
        None => t.split('/').find_map(|p| p.rsplit_once('.').map(|x| x.1).filter(|n| is_test_name(n))).unwrap_or(t),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stops(path: &str, old: &str, new: &str) -> Vec<String> {
        let one = |t: &str| if t.is_empty() { Files::new() } else { Files::from([(path.to_string(), read(path, t.to_string()))]) };
        compare(&one(old), &one(new)).into_iter().map(|r| r.text).collect()
    }

    #[test]
    fn a_test_may_be_added_but_not_removed_or_skipped() {
        let a = "def test_a():\n    assert f(1) == 1\n";
        assert!(stops("test_a.py", a, &format!("{a}\n\ndef test_b():\n    assert f(2) == 2\n")).is_empty());
        assert_eq!(stops("test_a.py", a, "x = 1\n"), ["test_a.py: the test test_a is removed"]);
        assert_eq!(stops("test_a.py", a, ""), ["test_a.py: the test test_a is removed"]);
        assert_eq!(stops("test_a.py", a, &format!("@pytest.mark.skip(\"slow\")\n{a}")).len(), 1);
        assert!(stops("test_a.py", a, &format!("# never skip(this)\n{a}")).is_empty());
        let g = "package a\n\nfunc TestA(t *testing.T) {\n\tif F() != 1 {\n\t\tt.Fatal(1)\n\t}\n}\n";
        assert_eq!(stops("a_test.go", g, &g.replace("\tif F", "\tt.Skip(\"flaky\")\n\tif F")).len(), 1);
        assert_eq!(stops("a_test.go", g, &format!("//go:build slow\n\n{g}")).len(), 1);
    }

    #[test]
    fn a_test_run_is_matched_to_its_function() {
        assert_eq!(plain_name("tests/test_a.py::A::test_a[1.5-x::y]"), "test_a");
        assert_eq!(plain_name("example.com/a/v2.TestA/part.b"), "TestA");
    }

    #[test]
    fn a_test_that_checks_less_stops_and_one_that_checks_other_values_does_not() {
        let a = "def test_a():\n    assert f(1) == 1\n    assert f(2) == 2\n";
        assert_eq!(stops("test_a.py", a, "def test_a():\n    assert f(1) == 1\n"), ["test_a.py: test_a checks less than before"]);
        assert!(stops("test_a.py", a, &a.replace("f(2) == 2", "f(3) == 3")).is_empty());
    }
}
