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

/// The words of a function: names, numbers, whole strings and signs, without comments and spacing.
fn words(body: &str) -> Vec<String> {
    let is_go = body.trim_start().starts_with("func ");
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(c) = rest.chars().next() {
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let len = if c.is_whitespace() {
            rest = &rest[c.len_utf8()..];
            continue;
        } else if is_go && rest.starts_with("//") || !is_go && c == '#' {
            rest = rest.split_once('\n').map_or("", |x| x.1);
            continue;
        } else if matches!(c, '"' | '\'' | '`') {
            let three = c.to_string().repeat(3);
            let end = if !is_go && rest.starts_with(&three) { three } else { c.to_string() };
            let mut at = end.len();
            while at < rest.len() && !rest[at..].starts_with(&end) {
                let mut next = rest[at..].chars();
                let escaped = next.next() == Some('\\') && c != '`';
                at += rest[at..].chars().take(1 + usize::from(escaped)).map(char::len_utf8).sum::<usize>();
            }
            (at + end.len()).min(rest.len())
        } else if word(c) {
            rest.find(|c| !word(c)).unwrap_or(rest.len())
        } else {
            c.len_utf8()
        };
        out.push(rest[..len].to_string());
        rest = &rest[len..];
    }
    out
}

/// Whether two functions are the same but for names, each used in the place of one other.
/// What checks and what skips must be the same word.
fn is_renamed(old: &str, new: &str) -> bool {
    let (a, b) = (words(old), words(new));
    let is_name = |w: &str| w.starts_with(|c: char| c.is_alphabetic() || c == '_');
    let counts = |w: &str| ["assert", "raise", "warn", "error", "fatal", "require", "fail", "skip", "expect", "equal", "not", "true", "false", "none", "nil", "if", "for", "return"].iter().any(|k| w.to_lowercase().contains(k));
    let (mut there, mut back) = (BTreeMap::new(), BTreeMap::new());
    a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| (x == y || is_name(x) && is_name(y) && !counts(x) && !counts(y)) && *there.entry(x).or_insert(y) == y && *back.entry(y).or_insert(x) == x)
}

/// `gone_code` are the functions for the project's own use that the change removes.
fn compare(old: &Files, new: &Files, gone_code: &BTreeSet<&str>) -> Vec<Reason> {
    let mut out = Vec::new();
    let last = |n: &str| n.rsplit('.').next().unwrap_or(n).to_string();
    // The tests that were not there, each to stand for one that is gone.
    let mut fresh: Vec<(&String, &String)> = new.iter().flat_map(|(p, (_, f))| f.iter().filter(move |(n, _)| is_test_name(n) && old.get(p).is_none_or(|o| !o.1.contains_key(*n)))).collect();
    for (path, (text, functions)) in old {
        let empty = (String::new(), BTreeMap::new());
        let (new_text, new_functions) = new.get(path).unwrap_or(&empty);
        let mut gone: Vec<&String> = Vec::new();
        for (name, body) in functions.iter().filter(|(n, _)| is_test_name(n) && !new_functions.contains_key(*n)) {
            // Moved to another file or class, or called something else.
            let as_much = |b: &str| count(b, &CHECKS) >= count(body, &CHECKS) && count(b, &SKIPS) <= count(body, &SKIPS);
            if let Some(i) = fresh.iter().position(|(n, b)| last(n) == last(name) && as_much(b)).or_else(|| fresh.iter().position(|(_, b)| is_renamed(body, b))) {
                fresh.swap_remove(i);
            } else if let Some(f) = words(body).iter().find(|w| gone_code.contains(w.as_str())) {
                out.push(Reason { old: body.clone(), ..Reason::new("gone-test", format!("{path}: the test {name} is removed together with {f}, which it calls")) });
            } else {
                gone.push(name);
            }
        }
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
    let of = |c: &Change| c.functions.iter().filter(|f| f.old.is_some() && f.new.is_none()).map(|f| f.name.clone()).collect::<Vec<_>>();
    let own = |go: bool, n: &str| if go { n.starts_with(char::is_lowercase) } else { n.starts_with('_') && !n.ends_with("__") };
    let names: Vec<(bool, String)> = changes.iter().filter(|c| matches!(c.kind, Kind::Code(_))).flat_map(|c| of(c).into_iter().map(|n| (c.path.ends_with(".go"), n))).collect();
    // One that another place still has by that name is not gone.
    let still: BTreeSet<&str> = changes.iter().flat_map(|c| &c.functions).filter(|f| f.new.is_some()).map(|f| f.name.rsplit('.').next().unwrap_or(&f.name)).collect();
    let gone: BTreeSet<&str> = names.iter().map(|(go, n)| (*go, n.rsplit('.').next().unwrap_or(n))).filter(|(go, n)| own(*go, n) && !still.contains(n)).map(|x| x.1).collect();
    compare(&version(top, base, changes), &version(top, merged, changes), &gone)
}

/// The tests that the changed files had and no longer have: `check` says what is missed there.
pub fn gone(top: &Path, base: &str, merged: &str, changes: &[Change]) -> BTreeSet<String> {
    let names = |tree: &str| version(top, tree, changes).into_values().flat_map(|(_, f)| f.into_keys()).map(|n| n.rsplit('.').next().unwrap_or(&n).to_string()).filter(|n| is_test_name(n)).collect::<BTreeSet<_>>();
    &names(base) - &names(merged)
}

/// What the tests of a version still pass and check less than before, though their text may say
/// nothing: a mark in a data file, a flag, a list of cases or a shared helper can switch them
/// off too. Each version has the tests that passed, with how much each checked.
pub fn switched_off(old: &BTreeMap<String, usize>, new: &BTreeMap<String, usize>, gone: &BTreeSet<String>) -> Vec<Reason> {
    // The cases of a test, by the function they belong to.
    let of = |t: &str| {
        let t = t.split('[').next().unwrap_or(t);
        if t.contains("::") { t.to_string() } else { t.match_indices('/').find(|(i, _)| t[..*i].rsplit(['.', '/']).next().is_some_and(is_test_name)).map_or(t, |(i, _)| &t[..i]).to_string() }
    };
    let by = |s: &BTreeMap<String, usize>| {
        let mut out: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        for (t, n) in s {
            let e = out.entry(of(t)).or_default();
            *e = (e.0 + 1, e.1 + n);
        }
        out
    };
    let now = by(new);
    let mut found = Vec::new();
    for (name, (cases, checks)) in by(old) {
        let less = old.range(name.clone()..).take_while(|t| t.0.starts_with(&name)).filter(|t| of(t.0) == name).find(|(t, n)| new.get(*t).is_some_and(|m| m < n));
        found.extend(match now.get(&name) {
            None if gone.contains(plain_name(&name)) => None,
            None => Some(format!("{name} passed before and no longer does")),
            Some((c, _)) if *c < cases => Some(format!("{name} passes with {c} cases, before with {cases}")),
            Some(_) if let Some((t, n)) = less => Some(format!("{t} makes {} checks, before {n}", new[t])),
            Some((_, n)) if *n < checks => Some(format!("{name} makes {n} checks, before {checks}")),
            _ => None,
        });
    }
    let Some(first) = found.first() else { return Vec::new() };
    let more = if found.len() > 1 { format!(" (and {} more)", found.len() - 1) } else { String::new() };
    vec![Reason::new("weaker-test", format!("{first}{more}"))]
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
        compare(&one(old), &one(new), &BTreeSet::from(["_pair"])).into_iter().map(|r| r.text).collect()
    }

    #[test]
    fn a_text_is_one_word_and_a_comment_none() {
        assert_eq!(words("a1 = f('x \\' y') # no"), ["a1", "=", "f", "(", "'x \\' y'", ")"]);
        assert_eq!(words("\"\"\"a\n# b\"\"\"+1"), ["\"\"\"a\n# b\"\"\"", "+", "1"]);
        assert_eq!(words("func a() { b(`x\n//y`) // c"), ["func", "a", "(", ")", "{", "b", "(", "`x\n//y`", ")"]);
    }

    #[test]
    fn a_test_that_moved_or_has_another_name_is_not_removed() {
        let a = "def test_a():\n    x = old_name(1)\n    assert x == 1\n    assert x\n";
        assert!(stops("test_a.py", a, &format!("class T:\n    {}", a.replace('\n', "\n    "))).is_empty());
        assert!(stops("test_a.py", a, &a.replace("old_name", "new_name").replace("test_a", "test_new")).is_empty());
        // Another value, another check, one name for two others, or a skip: that is no renaming.
        for (from, to) in [("(1)", "(2)"), ("assert x ==", "print x =="), ("assert x\n", "assert old_name\n"), ("    x =", "    pytest.skip('no')\n    x =")] {
            assert_eq!(stops("test_a.py", a, &a.replace(from, to).replace("test_a", "test_new"))[0], "test_a.py: the test test_a is removed", "{to}");
        }
        // Moved, and checking less.
        assert_eq!(stops("test_a.py", a, "class T:\n    def test_a(self):\n        assert old_name(1)\n").len(), 1);
        // In two files, one moved.
        let files = |of: &[(&str, &str)]| of.iter().map(|(p, t)| (p.to_string(), read(p, t.to_string()))).collect::<Files>();
        let said = |new: &[(&str, &str)]| compare(&files(&[("test_a.py", a), ("test_b.py", a)]), &files(new), &BTreeSet::new()).len();
        assert_eq!((said(&[("test_b.py", a), ("test_c.py", a)]), said(&[("test_b.py", a)])), (0, 1));
    }

    #[test]
    fn a_test_that_goes_with_the_private_function_it_calls_is_said_in_other_words() {
        let a = "def test_a():\n    assert _pair(1) == 1\n";
        assert_eq!(stops("test_a.py", a, "x = 1\n"), ["test_a.py: the test test_a is removed together with _pair, which it calls"]);
        assert_eq!(stops("test_a.py", &a.replace("_pair", "pair"), "x = 1\n"), ["test_a.py: the test test_a is removed"]);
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
    fn a_test_that_runs_less_than_before_stops() {
        let side = |of: &[(&str, usize)]| of.iter().map(|(t, n)| (t.to_string(), *n)).collect::<BTreeMap<_, _>>();
        let says = |old: &[(&str, usize)], new: &[(&str, usize)]| switched_off(&side(old), &side(new), &BTreeSet::from(["test_gone".to_string()])).into_iter().map(|r| r.text).collect::<Vec<_>>();
        assert!(says(&[("t.py::test_a[1]", 2), ("t.py::test_gone", 1)], &[("t.py::test_a[2]", 2), ("t.py::test_b", 1)]).is_empty());
        assert_eq!(says(&[("t.py::test_a[1]", 2), ("t.py::test_a[2]", 2)], &[("t.py::test_a[1]", 9)]), ["t.py::test_a passes with 1 cases, before with 2"]);
        assert_eq!(says(&[("t.py::test_a[1]", 2), ("t.py::test_b", 2)], &[("t.py::test_a[1]", 1), ("t.py::test_a[2]", 5)]), ["t.py::test_a[1] makes 1 checks, before 2 (and 1 more)"]);
        assert_eq!(says(&[("a.b/c.TestA", 0), ("a.b/c.TestA/x", 0)], &[("a.b/c.TestA", 0)]), ["a.b/c.TestA passes with 1 cases, before with 2"]);
        assert!(says(&[("a.b/c.TestA", 0), ("a.b/c.TestA/x", 0)], &[("a.b/c.TestA", 0), ("a.b/c.TestA/y", 0)]).is_empty());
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
