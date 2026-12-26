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
    let (reasons, e) = compare::judge(&[], &Runs { old: side("1"), again: side("2"), new: side("3") });
    assert!(reasons.is_empty(), "{reasons:?}");
    assert_eq!(e.unsteady, 1);
    let (reasons, _) = compare::judge(&[], &Runs { old: side("1"), again: side("1"), new: side("3") });
    assert_eq!(reasons[0].text, "now() 1, now 3");
}
