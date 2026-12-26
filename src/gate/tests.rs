use super::*;
use compare::{Runs, Side};
use std::process::Command;

struct Repo(trees::Temp);

impl Repo {
    fn new(files: &[(&str, &str)]) -> Repo {
        let r = Repo(trees::Temp::new().unwrap());
        r.git(&["init", "-q", "-b", "main"]);
        r.commit("start", files);
        r
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git").arg("-C").arg(self.0.path()).args(["-c", "user.name=t", "-c", "user.email=t@example.com"]).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn commit(&self, message: &str, files: &[(&str, &str)]) {
        for (path, text) in files {
            let p = self.0.path().join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
    }

    fn gate(&self) -> Report {
        run(&Options::new(self.0.path().to_path_buf())).unwrap()
    }
}

fn has_pytest() -> bool {
    Command::new("python3").args(["-c", "import pytest"]).output().is_ok_and(|o| o.status.success())
}

#[test]
fn a_comment_merges_and_a_dependency_stops() {
    let r = Repo::new(&[("a.go", "package a\n\nfunc F() int { return 1 }\n"), ("go.mod", "module a\n")]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("say what F is", &[("a.go", "package a\n\n// F is one.\nfunc F() int { return 1 }\n"), ("README.md", "a\n")]);
    let g = r.gate();
    assert!(g.merge(), "{:?}", g.reasons);
    assert_eq!(g.request, "say what F is");
    assert_eq!(g.files, [("README.md".to_string(), "docs"), ("a.go".to_string(), "same code")]);
    r.commit("newer", &[("go.mod", "module a\n\ngo 1.22\n")]);
    let g = r.gate();
    assert_eq!(g.reasons[0].kind, "not-code");
    assert!(headline(&g).starts_with("STOPPED: go.mod"));
}

#[test]
fn nothing_is_merged_without_being_asked_and_then_exactly_what_was_run() {
    let r = Repo::new(&[("README.md", "a\n")]);
    let start = r.git(&["rev-parse", "main"]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("b", &[("b.md", "b\n")]);
    assert_eq!(headline(&r.gate()), "WOULD MERGE");
    assert_eq!(r.git(&["rev-parse", "main"]), start);
    // main went on: the two are merged, and that tree is what counts.
    r.git(&["checkout", "-q", "main"]);
    r.commit("c", &[("c.md", "c\n")]);
    let mut o = Options::new(r.0.path().to_path_buf());
    o.head = "work".into();
    o.merge = true;
    let g = run(&o).unwrap();
    assert!(headline(&g).starts_with("MERGED as "));
    assert_eq!(r.git(&["ls-tree", "--name-only", "main"]), "README.md\nb.md\nc.md");
    // main is checked out here, so the files came too.
    assert!(r.0.path().join("b.md").is_file());
    // A conflict stops.
    r.git(&["checkout", "-q", "-b", "other", &start]);
    r.commit("d", &[("c.md", "other\n")]);
    assert_eq!(r.gate().reasons[0].kind, "conflict");
}

#[test]
fn python_names_the_function_and_the_input_that_changed() {
    if !has_pytest() {
        return;
    }
    let shop = "def discount(price, vip=False):\n    if vip:\n        return price * 80 // 100\n    return price\n";
    let test = "from shop import discount\n\ndef test_discount():\n    assert discount(100) == 100\n    assert discount(50) == 50\n    assert discount(200, vip=True) == 160\n    assert discount(10, vip=True) == 8\n";
    let r = Repo::new(&[("shop.py", shop), ("tests/test_shop.py", test)]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("Tidy discount", &[("shop.py", "def discount(price, vip=False):\n    percent = 80 if vip else 100\n    return price * percent // 100\n")]);
    let g = r.gate();
    assert!(g.merge(), "{}", text(&g));
    assert!(g.evidence.real == 4 && g.evidence.generated > 4, "{:?}", g.evidence);
    // The tests still pass: only the generated input shows it.
    r.commit("Tidy discount more", &[("shop.py", "def discount(price, vip=False):\n    percent = 80 if vip else 100\n    if price < 0:\n        return 0\n    return price * percent // 100\n"), ("tests/test_shop.py", &format!("{test}    discount(-1) == 0\n"))]);
    let g = r.gate();
    assert_eq!((g.reasons[0].function.as_str(), g.reasons[0].old.as_str(), g.reasons[0].new.as_str()), ("shop.py::discount", "returns -1", "returns 0"), "{}", text(&g));
    assert_eq!(g.reasons[0].input, "price=-1");
}

#[test]
fn a_changed_function_no_test_reaches_stops() {
    if !has_pytest() {
        return;
    }
    let r = Repo::new(&[("a.py", "def f(x):\n    return x\n\ndef g(x):\n    return x + 1\n"), ("test_a.py", "import a\n\ndef test_f():\n    assert a.f(1) == 1\n")]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("g", &[("a.py", "def f(x):\n    return x\n\ndef g(x):\n    return 1 + x\n")]);
    let g = r.gate();
    assert_eq!(g.reasons[0].text, "a.py::g changed and no input ran in both versions");
}

#[test]
fn an_input_the_old_version_answers_differently_each_time_is_left_out() {
    let side = |answer: &str| {
        let mut s = Side { ended: true, ..Side::default() };
        s.add(&json!({ "test": "t", "outcome": "passed" }));
        s.add(&json!({ "fn": "a.py::now", "k": "1", "in": "", "v": answer, "out": answer, "src": "real", "t": "t" }));
        s
    };
    let (reasons, e) = compare::judge(&[], &Runs { old: side("1"), again: side("2"), new: side("3"), more: Vec::new() });
    assert!(reasons.is_empty(), "{reasons:?}");
    assert_eq!(e.unsteady, 1);
    let (reasons, _) = compare::judge(&[], &Runs { old: side("1"), again: side("1"), new: side("3"), more: Vec::new() });
    assert_eq!(reasons[0].text, "now() 1, now 3");
}

/// One run of one version: what `f(1)` answered and whether test `t` passed.
fn ran(answers: &[&str], passed: bool) -> Side {
    let mut s = Side { ended: true, ..Side::default() };
    s.add(&json!({ "test": "ok", "outcome": "passed" }));
    s.add(&json!({ "test": "t", "outcome": if passed { "passed" } else { "failed" } }));
    for a in answers {
        s.add(&json!({ "fn": "a.py::f", "k": "1", "in": "x=1", "v": a, "out": a, "src": "real", "t": "t" }));
    }
    s
}

#[test]
fn a_difference_is_dropped_only_when_the_old_version_differs_from_itself() {
    let judged = |more: Vec<(usize, Side, Side)>| {
        let (reasons, e) = compare::judge(&[], &Runs { old: ran(&["1"], true), again: ran(&["1"], true), new: ran(&["2"], true), more });
        (reasons.iter().map(|r| r.kind).collect::<Vec<_>>(), e.unsteady, e.real)
    };
    assert_eq!(judged(vec![]), (vec!["answer"], 0, 0));
    // It came back.
    assert_eq!(judged(vec![(1, ran(&["1"], true), ran(&["2"], true))]).0, ["answer"]);
    // A clock: every run has another answer. Neither a difference nor evidence.
    assert_eq!(judged(vec![(1, ran(&["3"], true), ran(&["4"], true)), (1, ran(&["5"], true), ran(&["6"], true))]), (vec![], 1, 0));
    // The test alone gives another answer than all of them together: that is no noise.
    assert_eq!(judged(vec![(1, ran(&["3"], true), ran(&["2"], true))]).0, ["answer"]);
    // Only the new version is unsteady: the change may have made it so.
    assert_eq!(judged(vec![(1, ran(&["1"], true), ran(&["2"], true)), (1, ran(&["1"], true), ran(&["1"], true))]).0, ["unsteady"]);
    // Not seen again, by the old version not even in the second run.
    let once = Runs { old: ran(&["1"], true), again: ran(&[], true), new: ran(&["2"], true), more: vec![(0, ran(&[], true), ran(&[], true))] };
    assert_eq!(compare::judge(&[], &once).0[0].kind, "unsteady");
    // Seen twice and then no more, because the test ran alone: it stands.
    assert_eq!(judged(vec![(1, ran(&[], true), ran(&[], true))]).0, ["answer"]);
}

#[test]
fn a_test_that_fails_now_and_then_only_with_the_change_stops() {
    let judged = |new: bool, more: Vec<(usize, Side, Side)>| {
        let (reasons, _) = compare::judge(&[], &Runs { old: ran(&[], true), again: ran(&[], true), new: ran(&[], new), more });
        reasons.iter().map(|r| r.kind).collect::<Vec<_>>()
    };
    let pair = |old, new| (1, ran(&[], old), ran(&[], new));
    assert_eq!(judged(false, vec![pair(true, false)]), ["test"]);
    assert_eq!(judged(false, vec![pair(true, true)]), ["unsteady"]);
    assert_eq!(judged(true, vec![pair(true, false), pair(true, true)]), ["unsteady"]);
    assert_eq!(judged(false, vec![pair(true, true), pair(false, true)]), Vec::<&str>::new());
}

#[test]
fn a_function_that_differs_from_itself_still_stops_on_a_difference_seen_once() {
    let side = |one: &str, two: &str| {
        let mut s = ran(&[one], true);
        s.add(&json!({ "fn": "a.py::f", "k": "2", "in": "x=2", "v": two, "out": two, "src": "real", "t": "t" }));
        s
    };
    let judged = |more| compare::judge(&[], &Runs { old: side("1", "a"), again: side("1", "b"), new: side("2", "c"), more }).0;
    assert_eq!(judged(Vec::new())[0].kind, "unsteady");
    assert_eq!(judged(vec![(0, side("1", "d"), side("2", "e"))])[0].kind, "answer");
}

#[test]
fn all_the_answers_to_one_input_are_compared() {
    let judge = |old: &[&str], again: &[&str], new: &[&str]| compare::judge(&[], &Runs { old: ran(old, true), again: ran(again, true), new: ran(new, true), more: Vec::new() });
    // In another order, as goroutines finish.
    let (reasons, e) = judge(&["1", "2"], &["2", "1"], &["2", "1"]);
    assert_eq!((reasons.len(), e.real, e.unsteady), (0, 1, 0));
    let (reasons, _) = judge(&["1", "2"], &["1", "2"], &["1", "3"]);
    assert_eq!((reasons[0].old.as_str(), reasons[0].new.as_str()), ("2", "3"));
}

#[test]
fn settling_runs_the_tests_that_showed_a_difference_until_it_is_clear() {
    let start = || Runs { old: ran(&["1"], true), again: ran(&["1"], true), new: ran(&["2"], true), more: Vec::new() };
    let mut asked = Vec::new();
    start().settle(3, |tests| {
        asked.push(tests.to_vec());
        Ok((false, vec![(ran(&["1"], true), ran(&["2"], true))]))
    });
    assert_eq!(asked, [["t"]]);
    let mut same = Runs { new: ran(&["1"], true), ..start() };
    same.settle(3, |_| panic!("nothing differs"));
}

#[test]
fn python_sees_the_same_time_ids_and_folders_in_both_versions() {
    if !has_pytest() {
        return;
    }
    let code = "import os, random, tempfile, time, uuid\nfrom datetime import datetime\n\ndef mark(n):\n    return n, time.time(), datetime.now(), uuid.uuid4().hex, tempfile.mkdtemp(), os.getcwd(), random.random(), os.stat(__file__).st_mtime\n";
    let test = "import pytest, time\nfrom stamp import mark\n\n@pytest.mark.parametrize('n', range(4))\ndef test_mark(n):\n    a = mark(n)[1]\n    time.sleep(0.01)\n    assert mark(-n - 1)[1] - a >= 0.01\n";
    let r = Repo::new(&[("stamp.py", code), ("test_stamp.py", test)]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("Tidy", &[("stamp.py", &code.replace("    return n, ", "    first = n\n    return first, "))]);
    let g = r.gate();
    assert!(g.merge(), "{}", text(&g));
    assert_eq!((g.evidence.unsteady, g.evidence.real), (0, 8), "{}", text(&g));
    // One more random number: the answers are the same, what the next call draws is not.
    r.commit("Draw", &[("stamp.py", &code.replace("    return n, ", "    n = n\n    t = tempfile.gettempdir()\n    return n, ").replace("random.random(), os.stat", "(random.random(), random.random())[0], os.stat"))]);
    let g = r.gate();
    assert_eq!((g.reasons[0].kind, g.reasons.iter().filter(|r| r.kind == "answer").count()), ("answer", 1), "{}", text(&g));
}

#[test]
fn a_line_that_only_moved_is_no_difference() {
    if !has_pytest() {
        return;
    }
    let code = "import traceback\n\ndef trace(n):\n    try:\n        return 1 // n\n    except ZeroDivisionError:\n        return traceback.format_exc()\n\ndef f(n):\n    return n\n";
    let test = "from t import trace, f\n\ndef test_t():\n    for n in range(4):\n        trace(n), f(n)\n";
    let r = Repo::new(&[("t.py", code), ("test_t.py", test)]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("Tidy", &[("t.py", &code.replace("import traceback\n", "import traceback\n# This module\n# traces.\n").replace("    return n\n", "    m = n\n    return m\n"))]);
    let g = r.gate();
    assert!(g.merge(), "{}", text(&g));
}

#[test]
fn a_python_test_the_change_makes_unsteady_stops() {
    if !has_pytest() {
        return;
    }
    // Which of the two is first depends on the process id: no seed holds that.
    let code = "import os\n\ndef pick(n):\n    return n\n";
    let test = "from pick import pick\n\ndef test_pick():\n    for n in range(5):\n        pick(n)\n";
    let r = Repo::new(&[("pick.py", code), ("test_pick.py", test)]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("Tidy", &[("pick.py", "import os\n\ndef pick(n):\n    return n if n != 3 else os.getpid()\n")]);
    let g = r.gate();
    assert!(!g.merge() && g.reasons.iter().any(|r| r.kind == "unsteady" || r.kind == "answer"), "{}", text(&g));
}
