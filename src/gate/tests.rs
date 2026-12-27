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
    let (reasons, e) = compare::judge(&[], &Runs { old: side("1"), again: side("2"), new: side("3"), ..Runs::default() });
    assert!(reasons.is_empty(), "{reasons:?}");
    assert_eq!(e.unsteady, 1);
    let (reasons, _) = compare::judge(&[], &Runs { old: side("1"), again: side("1"), new: side("3"), ..Runs::default() });
    assert_eq!(reasons[0].text, "now() 1, now 3");
}

#[test]
fn a_function_no_test_calls_is_called_with_what_its_hints_and_the_tests_offer() {
    if !has_pytest() {
        return;
    }
    let code = "class Cart:\n    def __init__(self, items):\n        self.items = items\n\n    def add(self, item):\n        self.items.append(item)\n\n    def label(self, prefix: str = \"n\"):\n        return prefix + str(len(self.items))\n\ndef pad(text: str, width: int):\n    return text + \" \" * width\n\ndef guess(thing, other):\n    return thing\n";
    let r = Repo::new(&[("shop.py", code), ("test_shop.py", "import shop\n\ndef test_add():\n    for n in range(4):\n        shop.Cart([1] * n).add(n)\n")]);
    r.git(&["checkout", "-q", "-b", "work"]);
    let same = code.replace("prefix + str(len(self.items))", "f\"{prefix}{len(self.items)}\"").replace("text + \" \" * width", "\"\".join([text, \" \" * width])");
    r.commit("Tidy", &[("shop.py", &same)]);
    let g = r.gate();
    assert!(g.merge() && g.evidence.functions >= 2, "{}", text(&g));
    r.commit("Pad less", &[("shop.py", &same.replace("\" \" * width", "\" \" * min(width, 50)"))]);
    let g = r.gate();
    assert_eq!(g.reasons[0].function, "shop.py::pad", "{}", text(&g));
    r.commit("Other", &[("shop.py", &same.replace("    return thing\n", "    return other\n"))]);
    let g = r.gate();
    assert_eq!(g.reasons[0].text, "shop.py::guess changed and no input ran in both versions (the gate has no value for its parameter thing)");
}

#[test]
fn a_call_the_gate_had_to_stop_is_no_evidence() {
    if !has_pytest() {
        return;
    }
    let code = "def save(name: str, text: str):\n    with open(name + '.txt', 'w') as f:\n        f.write(text)\n    return len(text)\n";
    let r = Repo::new(&[("disk.py", code), ("test_disk.py", "import disk\n\ndef test_it():\n    assert disk.save\n")]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("Tidy", &[("disk.py", &code.replace("'w'", "\"w\"").replace("    return len(text)", "    n = len(text)\n    return n"))]);
    let g = r.gate();
    assert!(g.reasons.iter().any(|r| r.kind == "not-compared"), "{}", text(&g));
}

#[test]
fn tests_that_did_not_finish_stop_and_a_difference_before_that_is_shown() {
    if !has_pytest() {
        return;
    }
    let slow = "import time, a\n\ndef test_first():\n    assert a.f(1) and a.f(2) and a.f(3)\n\ndef test_slow():\n    time.sleep(60)\n";
    let r = Repo::new(&[("a.py", "def f(x):\n    return x + 1\n"), ("test_a.py", slow)]);
    r.git(&["checkout", "-q", "-b", "work"]);
    let gate = |r: &Repo| {
        let mut o = Options::new(r.0.path().to_path_buf());
        o.timeout = Duration::from_secs(8);
        run(&o).unwrap()
    };
    r.commit("f", &[("a.py", "def f(x):\n    return 1 + x\n")]);
    let g = gate(&r);
    assert_eq!(g.reasons[0].text, "1 of 2 tests of the old version did not finish in time (--timeout gives them more): test_a.py::test_slow", "{}", text(&g));
    r.commit("f", &[("a.py", "def f(x):\n    return x + 2\n")]);
    assert_eq!(gate(&r).reasons[0].function, "a.py::f");
}

#[test]
fn only_the_tests_that_enter_what_changed_are_recorded_and_all_are_run() {
    if !has_pytest() {
        return;
    }
    let code = "import functools\n\ndef f(x):\n    return x + 1\n\ndef g(x):\n    return x\n";
    let tests = |n: usize, body: &str| (0..n).map(|i| format!("def test_{i}():\n    {body}\n\n")).collect::<String>();
    let r = Repo::new(&[("utils.py", code), ("test_g.py", &format!("from utils import g\n\n{}", tests(5, "g(1)"))), ("test_z.py", "import utils, functools\n\ndef test_z():\n    assert [functools.partial(utils.__dict__['f'], n)() for n in range(4)]\n")]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("f", &[("utils.py", &code.replace("x + 1", "1 + x"))]);
    let g = r.gate();
    assert!(g.merge() && g.evidence.tests == 6 && g.evidence.real == 4, "{}", text(&g));
}

#[test]
fn a_package_that_is_not_there_is_named_with_the_command() {
    if !has_pytest() {
        return;
    }
    let r = Repo::new(&[("a.py", "def f(x):\n    return x + 1\n"), ("test_a.py", "import no_such_thing_here, a\n\ndef test_f():\n    a.f(1)\n")]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("f", &[("a.py", "def f(x):\n    return 1 + x\n")]);
    let g = r.gate();
    let said = g.reasons.iter().find(|r| r.kind == "missing").unwrap_or_else(|| panic!("{}", text(&g)));
    assert!(said.text.starts_with("no_such_thing_here is not installed (needed by test_a.py): ") && said.text.ends_with(" -m pip install no_such_thing_here"), "{}", said.text);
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
        let (reasons, e) = compare::judge(&[], &Runs { old: ran(&["1"], true), again: ran(&["1"], true), new: ran(&["2"], true), more, ..Runs::default() });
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
    let once = Runs { old: ran(&["1"], true), again: ran(&[], true), new: ran(&["2"], true), more: vec![(0, ran(&[], true), ran(&[], true))], ..Runs::default() };
    assert_eq!(compare::judge(&[], &once).0[0].kind, "unsteady");
    // Seen twice and then no more, because the test ran alone: it stands.
    assert_eq!(judged(vec![(1, ran(&[], true), ran(&[], true))]).0, ["answer"]);
}

#[test]
fn a_test_that_fails_now_and_then_only_with_the_change_stops() {
    let judged = |new: bool, more: Vec<(usize, Side, Side)>| {
        let (reasons, _) = compare::judge(&[], &Runs { old: ran(&[], true), again: ran(&[], true), new: ran(&[], new), more, ..Runs::default() });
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
    let judged = |more| compare::judge(&[], &Runs { old: side("1", "a"), again: side("1", "b"), new: side("2", "c"), more, ..Runs::default() }).0;
    assert_eq!(judged(Vec::new())[0].kind, "unsteady");
    assert_eq!(judged(vec![(0, side("1", "d"), side("2", "e"))])[0].kind, "answer");
}

#[test]
fn all_the_answers_to_one_input_are_compared() {
    let judge = |old: &[&str], again: &[&str], new: &[&str]| compare::judge(&[], &Runs { old: ran(old, true), again: ran(again, true), new: ran(new, true), ..Runs::default() });
    // In another order, as goroutines finish.
    let (reasons, e) = judge(&["1", "2"], &["2", "1"], &["2", "1"]);
    assert_eq!((reasons.len(), e.real, e.unsteady), (0, 1, 0));
    let (reasons, _) = judge(&["1", "2"], &["1", "2"], &["1", "3"]);
    assert_eq!((reasons[0].old.as_str(), reasons[0].new.as_str()), ("2", "3"));
}

#[test]
fn settling_runs_the_tests_that_showed_a_difference_until_it_is_clear() {
    let start = || Runs { old: ran(&["1"], true), again: ran(&["1"], true), new: ran(&["2"], true), ..Runs::default() };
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

#[test]
fn a_change_to_tests_alone_merges_when_they_pass_every_time() {
    if !has_pytest() {
        return;
    }
    let r = Repo::new(&[("a.py", "def f(x):\n    return x + 1\n"), ("tests/test_a.py", "from a import f\n\ndef test_f():\n    assert f(1) == 2\n")]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("more", &[("tests/test_b.py", "import a\n\ndef test_two():\n    assert a.f(2) == 3\n")]);
    let g = r.gate();
    assert!(g.merge() && text(&g).contains("Only tests changed: 1 passed in each of 3 runs."), "{}", text(&g));
    r.commit("wrong", &[("tests/test_b.py", "import a\n\ndef test_two():\n    assert a.f(2) == 3\n\ndef test_three():\n    assert a.f(3) == 5\n")]);
    let g = r.gate();
    assert_eq!(g.reasons[0].text, "the changed tests do not pass: tests/test_b.py::test_three fails: assert 4 == 5", "{}", text(&g));
    // A shared fixture is tried on the tests of its folder.
    r.commit("fixture", &[("tests/test_b.py", "import a\n\ndef test_two():\n    assert a.f(2) == 3\n"), ("tests/conftest.py", "import a\na.f = None\n")]);
    assert!(r.gate().reasons[0].text.contains("tests/test_a.py::test_f fails"));
}

#[test]
fn a_go_test_alone_is_run() {
    if crate::lsp::which("go").is_none() {
        return;
    }
    let test = |want: u8| format!("package a\n\nimport \"testing\"\n\nfunc TestF(t *testing.T) {{\n\tif F() != {want} {{\n\t\tt.Fatal(\"wrong\")\n\t}}\n}}\n");
    let r = Repo::new(&[("go.mod", "module a\n\ngo 1.18\n"), ("p/a.go", "package a\n\nfunc F() int { return 1 }\n")]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("test", &[("p/a_test.go", &test(1))]);
    let g = r.gate();
    assert!(g.merge() && g.evidence.tests == 1, "{}", text(&g));
    // A project from before modules.
    let bare = Repo::new(&[("a.go", "package a\n\nfunc F() int { return 1 }\n")]);
    bare.git(&["checkout", "-q", "-b", "work"]);
    bare.commit("test", &[("a_test.go", &test(1))]);
    let g = bare.gate();
    assert!(g.merge() && g.evidence.tests == 1, "{}", text(&g));
    r.commit("test", &[("p/a_test.go", &test(2))]);
    assert!(r.gate().reasons[0].text.starts_with("the changed tests do not pass: a/p.TestF fails"));
}

#[test]
fn an_import_is_no_new_name_and_a_new_test_that_fails_stops() {
    if !has_pytest() {
        return;
    }
    let test = "from shop import double\n\ndef test_double():\n    assert [double(n) for n in (1, 2, 3, 4)] == [2, 4, 6, 8]\n";
    let r = Repo::new(&[("shop.py", "def double(n):\n    return n * 2\n"), ("tests/test_shop.py", test)]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("Say why", &[("shop.py", "from typing import TYPE_CHECKING, Optional\n\n\ndef double(n):\n    both: int = n + n\n    return both\n")]);
    let g = r.gate();
    assert!(g.merge(), "{}", text(&g));
    // The same answers, but whoever checks types against it sees the hints.
    r.commit("Add type hints", &[("shop.py", "from typing import Optional\n\n\ndef double(n: int) -> Optional[int]:\n    return n + n\n")]);
    let g = r.gate();
    assert_eq!(g.reasons.iter().map(|r| (r.kind, r.text.as_str())).collect::<Vec<_>>(), [("hint", "shop.py: the type hints of double are different, which the users' type checkers see")], "{}", text(&g));
    r.commit("Double text", &[("tests/test_shop.py", &format!("{test}\n\ndef test_none():\n    assert double(None) == 0\n"))]);
    let g = r.gate();
    assert!(g.reasons.iter().any(|r| r.text.contains("test_none is part of the change and fails")), "{}", text(&g));
}

#[test]
fn a_table_in_a_class_in_a_class_is_compared() {
    if !has_pytest() {
        return;
    }
    let words = (0..300).map(|i| format!("            'w{i}': {i},\n")).collect::<String>();
    let sql = format!("class Dialect:\n    class Tokenizer:\n        WORDS = {{\n{words}        }}\n\n    def find(self, w):\n        return self.Tokenizer.WORDS.get(w)\n");
    let test = "from sql import Dialect\n\ndef test_find():\n    assert [Dialect().find(w) for w in ('w1', 'w2', 'x', 'y')] == [1, 2, None, None]\n";
    let r = Repo::new(&[("sql.py", &sql), ("tests/test_sql.py", test)]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("Add a word", &[("sql.py", &sql.replace("'w299': 299,", "'w299': 299,\n            'z': 1,"))]);
    let g = r.gate();
    assert!(g.reasons.iter().any(|r| r.kind == "definition" && r.function == "sql.py::Dialect.Tokenizer.WORDS"), "{}", text(&g));
}

#[test]
fn a_new_test_that_does_not_load_with_the_old_version_takes_nothing_along() {
    if !has_pytest() {
        return;
    }
    let test = "from shop import double\n\ndef test_double():\n    assert [double(n) for n in (1, 2, 3, 4)] == [2, 4, 6, 8]\n";
    let new_test = "from shop import double, triple\n\ndef test_double():\n    assert [double(n) for n in (1, 2, 3, 4)] == [2, 4, 6, 8]\n\ndef test_triple():\n    assert triple(2) == 6\n";
    let r = Repo::new(&[("shop.py", "def double(n):\n    return n * 2\n"), ("tests/test_shop.py", test)]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("Add triple", &[("shop.py", "def double(n):\n    return n + n\n\ndef triple(n):\n    return n * 3\n"), ("tests/test_shop.py", new_test)]);
    let g = r.gate();
    assert_eq!(g.evidence.real, 4, "{}", text(&g));
    assert!(!g.merge() && request::can_ask(&g.reasons), "{}", text(&g));
    assert!(g.reasons.iter().any(|r| r.text.starts_with("tests/test_shop.py loads only with the change (1 of its tests are new)")), "{}", text(&g));
    // What the old tests show is seen all the same.
    r.commit("Double less", &[("shop.py", "def double(n):\n    return n + n if n < 4 else 8.0\n\ndef triple(n):\n    return n * 3\n")]);
    assert_eq!(r.gate().reasons[0].function, "shop.py::double");
}

#[test]
fn a_program_that_recurses_until_it_is_stopped_or_shows_its_environment_is_compared() {
    if !has_pytest() {
        return;
    }
    let code = "import os\n\ndef deep(n):\n    return deep(n + 1)\n\ndef f(n, env):\n    try:\n        deep(n)\n    except RecursionError:\n        return n, len(env)\n";
    let test = "import os, a\n\ndef test_f():\n    assert [a.f(n, os.environ)[0] for n in range(4)] == [0, 1, 2, 3]\n";
    let r = Repo::new(&[("a.py", code), ("test_a.py", test)]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("Tidy", &[("a.py", &code.replace("        return n, len(env)", "        size = len(env)\n        return n, size"))]);
    let g = r.gate();
    assert!(g.merge(), "{}", text(&g));
    assert!(g.evidence.real >= 4, "{}", text(&g));
}

#[test]
fn a_go_test_that_ends_the_process_takes_no_other_along() {
    if crate::lsp::which("go").is_none() {
        return;
    }
    let code = |body: &str| format!("package a\n\nfunc F(n int) int {{\n{body}\n}}\n");
    let test = "package a\n\nimport (\n\t\"os\"\n\t\"testing\"\n)\n\nfunc TestEnds(t *testing.T) {\n\tvar m map[int]int\n\tm[1] = 1\n}\n\nfunc TestF(t *testing.T) {\n\tfor n := range 5 {\n\t\tif F(n) != 2*n {\n\t\t\tt.Fatal(n)\n\t\t}\n\t}\n}\n\n// The program's own source is another in each version.\nfunc TestSource(t *testing.T) {\n\tb, _ := os.ReadFile(\"a.go\")\n\tif F(len(b)) == 0 {\n\t\tt.Fatal()\n\t}\n}\n";
    let r = Repo::new(&[("go.mod", "module a\n\ngo 1.22\n"), ("a.go", &code("\treturn n * 2")), ("a_test.go", test)]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("Tidy", &[("a.go", &code("\tm := n\n\treturn n + m"))]);
    let g = r.gate();
    assert!(g.merge() && g.evidence.real == 6 && g.evidence.tests == 2, "{}", text(&g));
    // A new test that ends the old version alone.
    r.commit("Below zero", &[("a.go", &code("\tif n == 0 {\n\t\treturn 0\n\t}\n\treturn n + n")), ("b_test.go", "package a\n\nimport \"testing\"\n\nfunc TestB(t *testing.T) { F(1) }\n")]);
    r.git(&["branch", "-f", "main", "HEAD~1"]);
    let g = r.gate();
    assert!(g.merge(), "{}", text(&g));
    r.commit("No panic", &[("a.go", &code("\tif n < 0 {\n\t\treturn 0\n\t}\n\treturn n + n"))]);
    r.git(&["branch", "-f", "main", "HEAD"]);
    r.commit("Panic less", &[("a.go", &code("\tif n < 0 {\n\t\tpanic(n)\n\t}\n\treturn n + n"))]);
    r.git(&["branch", "-f", "main", "HEAD"]);
    r.commit("No panic", &[("a.go", &code("\tif n < 0 {\n\t\treturn 0\n\t}\n\treturn n + n")), ("b_test.go", "package a\n\nimport \"testing\"\n\nfunc TestB(t *testing.T) { F(-1) }\n")]);
    let g = r.gate();
    let kinds: Vec<_> = g.reasons.iter().map(|r| (r.kind, r.function.as_str())).collect();
    // Go says nothing about the lines that ran in a process that ends early.
    assert_eq!(kinds, [("answer", "a.go::F"), ("test", "test a.TestB"), ("not-run-line", "")], "{}", text(&g));
}

#[test]
fn a_public_go_name_that_goes_or_comes_is_said() {
    if crate::lsp::which("go").is_none() {
        return;
    }
    let test = "package a\n\nimport \"testing\"\n\nfunc TestF(t *testing.T) {\n\tfor n := range 5 {\n\t\tF(n)\n\t}\n}\n";
    let r = Repo::new(&[("go.mod", "module a\n\ngo 1.22\n"), ("a.go", "package a\n\nfunc G(n int) int { return n }\n\nfunc F(n int) int { return G(n) }\n"), ("a_test.go", test)]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("Tidy", &[("a.go", "package a\n\nconst Limit = 1\n\nfunc g(n int) int { return n }\n\nfunc F(n int) int { return g(n) }\n")]);
    let g = r.gate();
    let said: Vec<_> = g.reasons.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(said, ["G was a public function, now removed", "a.go: Limit is new"], "{}", text(&g));
}

#[test]
fn a_part_of_a_changed_line_that_no_test_runs_stops() {
    if !has_pytest() {
        return;
    }
    let test = "from a import f\n\ndef test_f():\n    assert [f(n) for n in (1, 2, 3, 4)] == [1, 2, 3, 4]\n";
    let r = Repo::new(&[("a.py", "def f(n: 'int'):\n    return n\n"), ("test_a.py", test)]);
    r.git(&["checkout", "-q", "-b", "work"]);
    let of = |body: &str| {
        r.commit("f", &[("a.py", &format!("def f(n: 'int'):\n    {body}\n"))]);
        let mut o = Options::new(r.0.path().to_path_buf());
        o.generate = 0;
        run(&o).unwrap().reasons.into_iter().map(|r| r.text).collect::<Vec<_>>()
    };
    for body in ["return 0 if n == 99 else n", "return n == 99 and 7 or n", "return (lambda: n, lambda: 0)[n == 99]()", "return sum([0 for _ in range(n) if n == 99], n)", "if n == 99: return 0\n    return n"] {
        assert_eq!(of(body), ["a.py:2 changed and no test runs all of it"], "{body}");
    }
    assert!(of("return n if n else 0 * n").len() == 1);
    assert!(of("return +n if n > 2 else n").is_empty());
}

#[test]
fn a_test_switched_off_by_data_or_by_a_flag_stops() {
    if !has_pytest() {
        return;
    }
    let helper = "import json, pathlib\n\nCASES = json.loads((pathlib.Path(__file__).parent / 'data/cases.json').read_text())\n\ndef same(a, b, execute=True):\n    if execute:\n        assert a == b\n";
    let test = |flag: &str| format!("import pytest\nfrom helper import CASES, same\n\n@pytest.mark.parametrize('case', CASES)\ndef test_case(case):\n    if case.get('off'):\n        pytest.skip('off')\n    same(case['n'], case['n'])\n\ndef test_two():\n    same(1, 1{flag})\n    same(2, 2)\n    assert True\n");
    let r = Repo::new(&[("a.py", "def f(n):\n    return n\n"), ("tests/helper.py", helper), ("tests/test_a.py", &test("")), ("tests/data/cases.json", "[{\"n\": 1}, {\"n\": 2}]\n")]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("Other cases", &[("tests/data/cases.json", "[{\"n\": 1}, {\"n\": 3}, {\"n\": 4}]\n")]);
    let g = r.gate();
    assert!(g.merge(), "{}", text(&g));
    r.git(&["branch", "-f", "main", "HEAD"]);
    let said = |g: &Report| g.reasons.iter().map(|r| (r.kind, r.text.clone())).collect::<Vec<_>>();
    r.commit("Case 3", &[("tests/data/cases.json", "[{\"n\": 1}, {\"n\": 3, \"off\": true}, {\"n\": 4}]\n")]);
    assert_eq!(said(&r.gate()), [("weaker-test", "tests/test_a.py::test_case passes with 2 cases, before with 3".to_string())]);
    r.git(&["reset", "-q", "--hard", "main"]);
    r.commit("Quicker", &[("tests/test_a.py", &test(", execute=False"))]);
    assert_eq!(said(&r.gate()), [("weaker-test", "tests/test_a.py::test_two makes 2 checks, before 3".to_string())]);
}
