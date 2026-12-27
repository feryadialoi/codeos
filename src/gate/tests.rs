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

/// Runs the gate with tests as if a model had written them, and nothing sent.
fn with_tests(r: &Repo, tests: &[(&str, &str)]) -> Report {
    let mut o = Options::new(r.0.path().to_path_buf());
    let dir = trees::Temp::new().unwrap();
    let file = dir.path().join("answer.json");
    let tests: Vec<Value> = tests.iter().map(|(folder, code)| json!({ "folder": folder, "code": code })).collect();
    std::fs::write(&file, json!({ "tests": tests, "why": "" }).to_string()).unwrap();
    o.tests_answer = Some(file);
    run(&o).unwrap()
}

const LEVEL: &str = "def level(card, n):\n    if card == 'gold':\n        return n * 2\n    return n\n";

/// `level` with its first branch written in another way, which neither the project's test nor the gate's own calls take.
fn level(changed: &str) -> Repo {
    let r = Repo::new(&[("a.py", LEVEL), ("tests/test_a.py", "import a\n\ndef test_low():\n    assert [a.level('tin', n) for n in range(5)] == list(range(5))\n")]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("Tidy", &[("a.py", &LEVEL.replace("        return n * 2\n", changed))]);
    r
}

const HIGH: &str = "import a\n\ndef test_high():\n    for n in range(80, 100):\n        a.level('gold', n)\n";

#[test]
fn a_written_test_gives_the_missing_input_and_leaves_the_repository_alone() {
    if !has_pytest() {
        return;
    }
    let same = level("        twice = n + n\n        return twice\n");
    let g = same.gate();
    assert!(!g.merge() && g.reasons.iter().all(|r| r.gap.is_some()), "{}", text(&g));
    let g = with_tests(&same, &[("tests", HIGH)]);
    assert!(g.merge() && g.evidence.written > 0 && g.evidence.tests == 1, "{}", text(&g));
    assert!(text(&g).contains("more inputs from tests a model wrote"), "{}", text(&g));
    assert_eq!(same.git(&["status", "--porcelain", "--ignored"]), "");
    // The same test on a change that is wrong there: a difference like any other.
    let g = with_tests(&level("        twice = n + n if n < 95 else n\n        return twice\n"), &[("tests", HIGH)]);
    let seen = &g.reasons[0];
    assert!(!g.merge() && seen.kind == "answer" && seen.written, "{}", text(&g));
}

#[test]
fn a_written_test_that_fails_hangs_or_varies_adds_nothing() {
    if !has_pytest() {
        return;
    }
    let r = level("        twice = n + n\n        return twice\n");
    let flaky = "import a, os\n\ndef test_high():\n    for n in range(80, 100):\n        a.level('gold', n)\n    here = os.path.dirname(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))))\n    try:\n        os.mkdir(here + '/first')\n    except FileExistsError:\n        assert False\n";
    for bad in [&format!("{HIGH}    assert False\n"), "import a, nothing_like_it\n", "def broken(:\n", flaky, "import a\n\ndef test_low():\n    a.level('tin', 3)\n", "import a, os\nGATE_OUT = 1\n"] {
        let g = with_tests(&r, &[("tests", bad)]);
        assert!(g.reasons.iter().any(|r| r.kind == "not-run-line"), "{bad}\n{}", text(&g));
        assert!(g.written.is_some());
    }
    let mut o = Options::new(r.0.path().to_path_buf());
    let dir = trees::Temp::new().unwrap();
    let file = dir.path().join("answer.json");
    std::fs::write(&file, json!({ "tests": [{ "folder": "tests", "code": format!("import time\n{HIGH}\ndef test_hangs():\n    time.sleep(1e6)\n    while True:\n        pass\n") }] }).to_string()).unwrap();
    (o.tests_answer, o.timeout) = (Some(file), Duration::from_secs(8));
    let g = run(&o).unwrap();
    // The test before the one that hangs has ended, and counts.
    assert!(g.merge() && g.written.as_ref().unwrap().text.contains("1 passed"), "{}", text(&g));
    // A bad one takes nothing from a good one either.
    let g = with_tests(&r, &[("tests", &format!("{HIGH}\ndef test_bad():\n    assert a.level('gold', 95) == 1\n"))]);
    assert!(g.merge(), "{}", text(&g));
}

#[test]
fn few_inputs_or_one_answer_from_a_written_test_are_not_enough() {
    if !has_pytest() {
        return;
    }
    let r = Repo::new(&[("a.py", "def f(x):\n    return x\n\ndef g(x):\n    return bool(x.name) or True\n"), ("test_a.py", "import a\n\ndef test_f():\n    assert a.f(1) == 1\n")]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("g", &[("a.py", "def f(x):\n    return x\n\ndef g(x):\n    return True or bool(x.name)\n")]);
    let same_answer = "import a, types\n\ndef test_g():\n    for i in range(20):\n        a.g(types.SimpleNamespace(name='n' * i))\n";
    let g = with_tests(&r, &[(".", same_answer)]);
    assert!(g.reasons.iter().any(|r| r.kind == "not-compared" || r.kind == "answer"), "{}", text(&g));
}

#[test]
fn a_written_test_reaches_go_code_and_what_does_not_compile_adds_nothing() {
    if Command::new("go").arg("version").output().is_err() {
        return;
    }
    let code = "package a\n\nfunc level(n int) string {\n\tif n > 90 {\n\t\treturn \"high\"\n\t}\n\treturn \"low\"\n}\n\nfunc One(n int) string { return level(n) }\n";
    let r = Repo::new(&[("go.mod", "module example.com/a\n\ngo 1.21\n"), ("a.go", code), ("a_test.go", "package a\n\nimport \"testing\"\n\nfunc TestLow(t *testing.T) {\n\tfor n := 0; n < 5; n++ {\n\t\tif One(n) != \"low\" {\n\t\t\tt.Fatal(n)\n\t\t}\n\t}\n}\n")]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("Tidy", &[("a.go", &code.replace("\t\treturn \"high\"\n", "\t\ts := \"high\"\n\t\treturn s\n"))]);
    assert!(r.gate().reasons.iter().any(|r| r.kind == "not-run-line"));
    let high = "package a_test\n\nimport (\n\t\"testing\"\n\n\t\"example.com/a\"\n)\n\nfunc TestHigh(t *testing.T) {\n\tfor n := 80; n < 100; n++ {\n\t\ta.One(n)\n\t}\n}\n";
    let g = with_tests(&r, &[(".", high)]);
    assert!(g.merge() && g.evidence.written > 0, "{}", text(&g));
    let g = with_tests(&r, &[(".", &format!("{high}\nfunc TestNone(t *testing.T) {{\n\ta.Two(1)\n}}\n"))]);
    assert!(g.merge(), "what compiles still counts: {}", text(&g));
    let g = with_tests(&r, &[(".", &high.replace("a.One(n)", "a.One(n)\n\t\tt.Fail()"))]);
    assert!(!g.merge() && g.reasons.iter().all(|r| r.gap.is_some()), "{}", text(&g));
    r.commit("Wrong", &[("a.go", &code.replace("\"high\"", "\"High\""))]);
    let g = with_tests(&r, &[(".", high)]);
    assert!(!g.merge() && g.reasons.iter().any(|r| r.kind == "answer" && r.written), "{}", text(&g));
}

#[test]
fn a_test_for_a_new_function_counts_only_where_the_request_is_compared() {
    if !has_pytest() {
        return;
    }
    let r = Repo::new(&[("a.py", "def f(x):\n    return x\n"), ("test_a.py", "import a\n\ndef test_f():\n    assert a.f(1) == 1\n")]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("Add g", &[("a.py", "def f(x):\n    return x\n\ndef g(x):\n    y = x + 1\n    return y\n")]);
    assert!(r.gate().reasons.iter().any(|r| r.kind == "not-run-line"));
    let g = with_tests(&r, &[(".", "import a\n\ndef test_g():\n    a.g(1)\n\ndef test_f():\n    a.f(2)\n")]);
    // It still stops: there is no old answer.
    assert_eq!(g.reasons.iter().map(|r| r.kind).collect::<Vec<_>>(), ["new"], "{}", text(&g));
}

#[test]
fn the_question_for_tests_is_written_and_not_sent() {
    if !has_pytest() {
        return;
    }
    let r = level("        twice = n + n\n        return twice\n");
    let dir = trees::Temp::new().unwrap();
    let file = dir.path().join("q.json");
    let mut o = Options::new(r.0.path().to_path_buf());
    o.tests_question = Some(file.clone());
    let g = run(&o).unwrap();
    assert!(!g.merge() && g.written.unwrap().text.contains("was not sent"));
    let q: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let asked = q["messages"][0]["content"].as_str().unwrap();
    assert!(asked.contains("- run a.py 3, 4 of the new version") && asked.contains("3|         twice = n + n") && asked.contains("def test_low"), "{asked}");
    // Another reason stops it anyway: no question.
    std::fs::remove_file(&file).unwrap();
    r.commit("Dependency", &[("requirements.txt", "x\n")]);
    assert!(run(&o).unwrap().written.is_none() && !file.exists());
}

/// A change that shows only for an empty `bytes`, which the project's tests do not have.
fn empty() -> Repo {
    let r = Repo::new(&[("a.py", "def none(x):\n    return x is None or x == ''\n"), ("tests/test_a.py", "import a\n\ndef test_none():\n    assert [a.none(x) for x in ['', None, 'a', 'b', 'c']] == [True, True, False, False, False]\n")]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("Tidy", &[("a.py", "def none(x):\n    return x is None or x in ('', b'')\n")]);
    r
}

#[test]
fn a_change_that_would_merge_is_attacked_first() {
    if !has_pytest() {
        return;
    }
    let r = empty();
    // Without the option nothing is asked, and nothing said of it.
    let g = r.gate();
    assert!(g.merge() && g.written.is_none(), "{}", text(&g));
    // A difference that the tests find stops it like any other.
    let g = with_tests(&r, &[("tests", "import a\n\ndef test_bytes():\n    a.none(b'')\n")]);
    assert_eq!(g.reasons.iter().map(|r| r.kind).collect::<Vec<_>>(), ["answer"], "{}", text(&g));
    assert!(g.reasons[0].written);
    // Tests that find none let it merge, and the report says how many inputs that were.
    let g = with_tests(&r, &[("tests", "import a\n\ndef test_more():\n    a.none('x')\n    a.none(7)\n")]);
    assert!(g.merge() && g.evidence.written >= 2, "{}", text(&g));
    assert!(text(&g).contains("reached 1 of 1 functions"), "{}", text(&g));
    // No test, one that fails, one that goes elsewhere, one with nothing new: no attack.
    for none in ["def test_x():\n    pass\n", "import a\n\ndef test_x():\n    a.none('x')\n    assert False\n", "import a\n\ndef test_x():\n    a.none('b')\n", "nonsense("] {
        let g = with_tests(&r, &[("tests", none)]);
        assert_eq!(g.reasons.iter().map(|r| r.kind).collect::<Vec<_>>(), ["not-attacked"], "{none}: {}", text(&g));
    }
    let g = with_tests(&r, &[]);
    assert_eq!(g.reasons[0].kind, "not-attacked", "{}", text(&g));
}

#[test]
fn every_changed_function_is_attacked_and_what_the_tests_check_is_looked_at_first() {
    if !has_pytest() {
        return;
    }
    let code = "def one(x):\n    return x == 1\n\ndef two(x=0):\n    return x == 2\n\ndef both(x):\n    return one(x) or two(x)\n";
    let test = "import a\n\ndef test_both():\n    assert [a.both(x) for x in (0, 1, 2, 3)] == [False, True, True, False]\n    assert not a.two()\n    assert True\n";
    let r = Repo::new(&[("a.py", code), ("tests/test_a.py", test)]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("Tidy", &[("a.py", &code.replace("x == 1", "1 == x").replace("x == 2", "2 == x"))]);
    // Without an input of its own that is new, one of the two is not looked at.
    for calls in ["a.one(7)", "a.one(7)\n    a.two()", "a.one(7)\n    a.two(3)"] {
        let g = with_tests(&r, &[("tests", &format!("import a\n\ndef test_x():\n    {calls}\n"))]);
        assert_eq!(g.reasons.iter().map(|r| r.kind).collect::<Vec<_>>(), ["not-attacked"], "{calls}: {}", text(&g));
        assert!(g.reasons[0].text.contains("difference in a.py::two:"), "{}", text(&g));
    }
    // Through a caller it counts, for each was recorded.
    let through = "import a\n\ndef test_x():\n    a.both(7)\n";
    let g = with_tests(&r, &[("tests", through)]);
    assert!(g.merge(), "{}", text(&g));
    // A test that checks less stops the change before a model is asked, whatever a written one checks.
    r.commit("Quicker", &[("tests/test_a.py", &test.replace("    assert True\n", "").replace("    assert not a.two()\n", "    a.two()\n"))]);
    let g = with_tests(&r, &[("tests", &format!("{through}    assert True\n    assert True\n"))]);
    assert!(g.reasons.iter().any(|r| r.kind == "weaker-test") && g.written.is_none(), "{}", text(&g));
}

#[test]
fn a_go_change_is_attacked_too() {
    if crate::lsp::which("go").is_none() {
        return;
    }
    let code = |some: &str, one: &str| format!("package a\n\nfunc Some(s string) bool {{\n\treturn {some}\n}}\n\nfunc One() int {{\n\treturn {one}\n}}\n");
    let test = "package a\n\nimport \"testing\"\n\nfunc TestAll(t *testing.T) {\n\tfor _, s := range []string{\"\", \"a\", \"b\", \"c\"} {\n\t\tSome(s)\n\t}\n\tOne()\n}\n";
    let of = |some: &str, one: &str| {
        let r = Repo::new(&[("go.mod", "module example.com/a\n\ngo 1.21\n"), ("a.go", &code("s != \"\"", "1 + 0")), ("a_test.go", test)]);
        r.git(&["checkout", "-q", "-b", "work"]);
        r.commit("Tidy", &[("a.go", &code(some, one))]);
        r
    };
    let calls = |call: &str| format!("package a\n\nimport \"testing\"\n\nfunc TestMore(t *testing.T) {{\n\t{call}\n}}\n");
    // A function without arguments has one input, which the project's test has too.
    let g = with_tests(&of("s != \"\"", "0 + 1"), &[(".", &calls("One()"))]);
    assert!(g.merge(), "{}", text(&g));
    let r = of("s != \"\" && s != \"gold\"", "1 + 0");
    let g = with_tests(&r, &[(".", &calls("Some(\"gold\")"))]);
    assert_eq!(g.reasons[0].kind, "answer", "{}", text(&g));
    let g = with_tests(&r, &[(".", &calls("One()"))]);
    assert_eq!(g.reasons.iter().map(|r| r.kind).collect::<Vec<_>>(), ["not-attacked"], "{}", text(&g));
}

#[test]
fn a_written_go_test_that_ends_the_process_takes_no_other_along() {
    if crate::lsp::which("go").is_none() {
        return;
    }
    let code = |body: &str| format!("package a\n\nfunc F(n int) int {{\n\treturn {body}\n}}\n");
    let test = "package a\n\nimport \"testing\"\n\nfunc TestF(t *testing.T) {\n\tfor n := 0; n < 5; n++ {\n\t\tF(n)\n\t}\n}\n";
    let r = Repo::new(&[("go.mod", "module a\n\ngo 1.22\n"), ("a.go", &code("n * 2")), ("a_test.go", test)]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("Tidy", &[("a.go", &code("n + n"))]);
    let ends = "package a\n\nimport \"testing\"\n\nfunc TestEnds(t *testing.T) {\n\tvar m map[int]int\n\tm[1] = 1\n}\n\nfunc TestMore(t *testing.T) {\n\tF(77)\n}\n";
    let g = with_tests(&r, &[(".", ends)]);
    assert!(g.merge() && g.evidence.tests == 1, "{}", text(&g));
    let g = with_tests(&r, &[(".", &ends.replace("\tF(77)\n", ""))]);
    assert_eq!(g.reasons.iter().map(|r| r.kind).collect::<Vec<_>>(), ["not-attacked"], "{}", text(&g));
}

#[test]
fn a_part_of_a_line_can_be_run_by_a_written_test() {
    if !has_pytest() {
        return;
    }
    // Only one input takes the second part, and the gate's own calls do not have it.
    let r = level("        return n + n if n != 4711 else n * 2\n");
    let g = with_tests(&r, &[("tests", HIGH)]);
    assert_eq!(g.reasons.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["a.py:3 changed and no test runs all of it"], "{}", text(&g));
    let g = with_tests(&r, &[("tests", &format!("{HIGH}    a.level('gold', 4711)\n"))]);
    assert!(g.merge(), "{}", text(&g));
}

#[test]
fn the_question_of_an_attack_names_the_changed_function() {
    if !has_pytest() {
        return;
    }
    let r = empty();
    let dir = trees::Temp::new().unwrap();
    let file = dir.path().join("q.json");
    let mut o = Options::new(r.0.path().to_path_buf());
    o.tests_question = Some(file.clone());
    assert_eq!(run(&o).unwrap().reasons[0].kind, "not-attacked");
    let q: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert!(q["messages"][0]["content"].as_str().unwrap().contains("<wanted>\n- find an input that a.py::none answers differently in the two versions\n</wanted>"));
    // Only a comment: nothing that runs changed, so there is nothing to attack.
    std::fs::remove_file(&file).unwrap();
    r.git(&["reset", "-q", "--hard", "main"]);
    r.commit("Comment", &[("a.py", "# Says whether it is none.\ndef none(x):\n    return x is None or x == ''\n")]);
    let g = run(&o).unwrap();
    assert!(g.merge() && g.written.is_none() && !file.exists(), "{}", text(&g));
}

#[test]
fn a_report_says_when_written_tests_could_have_helped() {
    if !has_pytest() {
        return;
    }
    let g = level("        twice = n + n\n        return twice\n").gate();
    assert!(!g.merge() && text(&g).contains("With --write-tests"), "{}", text(&g));
}

#[test]
fn one_input_is_enough_only_for_a_function_that_takes_none() {
    if !has_pytest() {
        return;
    }
    let of = |params: &str, calls: &str| {
        let code = |body: &str| format!("def f({params}):\n    return {body}\n");
        let r = Repo::new(&[("a.py", &code("1 + 2")), ("test_a.py", &format!("import a\n\ndef test_f():\n    {calls}\n"))]);
        r.git(&["checkout", "-q", "-b", "work"]);
        r.commit("f", &[("a.py", &code("2 + 1"))]);
        r.gate()
    };
    assert!(of("", "a.f()").merge());
    assert!(of("x", "a.f(object); a.f(int); a.f(str)").merge());
    let g = of("x", "a.f(object)");
    assert_eq!(g.reasons[0].text, "a.py::f changed and was compared on 1 input only", "{}", text(&g));
}

#[test]
fn a_program_that_keeps_its_environment_gets_the_same_input_in_both_versions() {
    if !has_pytest() {
        return;
    }
    let code = "import os\n\nclass Console:\n    def __init__(self):\n        self.environ = os.environ\n\n    def show(self, x):\n        return str(x)\n";
    let r = Repo::new(&[("a.py", code), ("test_a.py", "import a\n\ndef test_a():\n    assert [a.Console().show(x) for x in (1, 2, 3)] == ['1', '2', '3']\n")]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.commit("Tidy", &[("a.py", &code.replace("        return str(x)\n", "        text = str(x)\n        return text\n"))]);
    let g = r.gate();
    assert!(g.merge(), "{}", text(&g));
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
