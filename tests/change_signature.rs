//! `codeos edit add-param` and `remove-param` against real language servers
//! (specs/change-signature.md). Each test builds a small crate or Go module in a temp folder,
//! changes a signature and reads the files back; where the server (rust-analyzer, gopls) is not
//! installed the test says so and passes.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A project in a fresh temp folder: `files` are (path, text).
struct Project {
    dir: PathBuf,
}

impl Project {
    fn new(name: &str, files: &[(&str, &str)]) -> Project {
        let dir = std::env::temp_dir().join(format!("codeos-sig-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        for (path, text) in files {
            let full = dir.join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, text).unwrap();
        }
        Project { dir }
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.dir.join(path)).unwrap()
    }

    /// Runs `codeos edit <args> --no-daemon`: (stdout, stderr, success), or None when the
    /// language server is not installed.
    fn edit(&self, args: &[&str]) -> Option<(String, String, bool)> {
        let out = Command::new(env!("CARGO_BIN_EXE_codeos")).arg("edit").args(args).arg("--no-daemon").current_dir(&self.dir).output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        // With --json the error is on stdout.
        if stderr.contains("is not installed") || stdout.contains("is not installed") {
            eprintln!("skipped: {stderr}{stdout}");
            return None;
        }
        Some((stdout, stderr, out.status.success()))
    }

    /// Like `edit`, but the command must succeed and leave no errors.
    fn change(&self, args: &[&str]) -> Option<String> {
        let (out, err, ok) = self.edit(args)?;
        assert!(ok, "codeos edit {args:?} failed: {err}");
        assert!(out.contains("Diagnostics: none") || out.contains("Diagnostics: 0 errors"), "errors after the edit:\n{out}");
        Some(out)
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

const CARGO: &str = "[package]\nname = \"fx\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";

const LIB: &str = "#![allow(unused_variables)]\npub mod other;\n\npub struct Shape;\n\nimpl Shape {\n    pub fn area(&self, w: u32) -> u32 {\n        4\n    }\n}\n\npub fn total(a: u32, b: u32) -> u32 {\n    3\n}\n\npub fn run() -> u32 {\n    let s = Shape;\n    let n = s.area(2) + Shape::area(&s, 3);\n    println!(\"{}\", total(1, 2));\n    n\n}\n";

const OTHER: &str = "use crate::{total, Shape};\n\npub fn go() -> u32 {\n    let s = Shape;\n    s.area(7) + total(total(1, 2), 3)\n}\n";

fn rust(name: &str) -> Project {
    Project::new(name, &[("Cargo.toml", CARGO), ("src/lib.rs", LIB), ("src/other.rs", OTHER)])
}

const GO_SUM: &str = "package calc\n\nfunc Sum(a int, b int) int { return 1 }\n\ntype Counter struct{}\n\nfunc (c Counter) Add(n int) int { return n }\n";
const GO_USE: &str = "package calc\n\nfunc Use() int {\n\tc := Counter{}\n\treturn Sum(1, 2) + c.Add(1)\n}\n";
const GO_ALSO: &str = "package calc\n\nfunc Also() int {\n\treturn Sum(3, 4)\n}\n";

fn go(name: &str) -> Project {
    Project::new(name, &[("go.mod", "module example.com/calc\n\ngo 1.21\n"), ("sum.go", GO_SUM), ("use.go", GO_USE), ("also.go", GO_ALSO)])
}

#[test]
fn a_rust_parameter_is_added_to_the_method_and_every_call() {
    // spec: change-signature.AC-001
    let p = rust("rust-add");
    let Some(out) = p.change(&["add-param", "src/lib.rs", "Shape::area", "h: u32", "--at", "1", "--value", "5"]) else { return };
    assert!(p.read("src/lib.rs").contains("pub fn area(&self, w: u32, h: u32) -> u32"));
    assert!(p.read("src/lib.rs").contains("s.area(2, 5) + Shape::area(&s, 3, 5)"));
    assert!(p.read("src/other.rs").contains("s.area(7, 5)"));
    assert!(out.contains("src/lib.rs") && out.contains("src/other.rs"), "{out}");
}

#[test]
fn a_rust_parameter_is_removed_from_the_method_and_every_call() {
    // spec: change-signature.AC-004
    let p = rust("rust-remove");
    let Some(out) = p.change(&["remove-param", "src/lib.rs", "Shape::area", "w"]) else { return };
    assert!(p.read("src/lib.rs").contains("pub fn area(&self) -> u32"));
    assert!(p.read("src/lib.rs").contains("s.area() + Shape::area(&s)"));
    assert!(p.read("src/other.rs").contains("s.area() + total"));
    assert!(out.contains("src/other.rs"), "{out}");
}

#[test]
fn calls_inside_a_macro_and_nested_calls_follow() {
    // spec: change-signature.AC-009
    let p = rust("rust-macro");
    let Some(_) = p.change(&["add-param", "src/lib.rs", "total", "c: u32", "--at", "2", "--value", "9"]) else { return };
    assert!(p.read("src/lib.rs").contains("println!(\"{}\", total(1, 2, 9));"));
    assert!(p.read("src/other.rs").contains("total(total(1, 2, 9), 3, 9)"));
    let Some(_) = p.change(&["remove-param", "src/lib.rs", "total", "c"]) else { return };
    assert!(p.read("src/lib.rs").contains("println!(\"{}\", total(1, 2));"));
    assert!(p.read("src/other.rs").contains("total(total(1, 2), 3)"));
}

#[test]
fn json_lists_the_files_changed() {
    // spec: change-signature.AC-012
    let p = rust("rust-json");
    let Some((out, err, ok)) = p.edit(&["add-param", "src/lib.rs", "Shape::area", "h: u32", "--at", "1", "--value", "5", "--json"]) else { return };
    assert!(ok, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["errors"], 0, "{out}");
    let files: Vec<(String, u64)> = v["files"].as_array().unwrap().iter().map(|f| (f["path"].as_str().unwrap().to_string(), f["edits"].as_u64().unwrap())).collect();
    assert_eq!(files, [("src/lib.rs".to_string(), 3), ("src/other.rs".to_string(), 1)]);
}

#[test]
fn a_function_used_as_a_value_stops_the_edit_and_nothing_changes() {
    // spec: change-signature.AC-007
    let lib = LIB.replace("    n\n}", "    let _f = total;\n    n\n}");
    let p = Project::new("rust-value", &[("Cargo.toml", CARGO), ("src/lib.rs", &lib), ("src/other.rs", OTHER)]);
    let Some((_, err, ok)) = p.edit(&["add-param", "src/lib.rs", "total", "c: u32", "--at", "2", "--value", "9"]) else { return };
    assert!(!ok);
    let line = lib.lines().position(|l| l.contains("let _f = total;")).unwrap() + 1;
    assert!(err.contains(&format!("src/lib.rs:{line}:")) && err.contains("used as a value"), "{err}");
    assert_eq!(p.read("src/lib.rs"), lib);
    assert_eq!(p.read("src/other.rs"), OTHER);
}

#[test]
fn a_missing_parameter_or_a_far_index_changes_nothing() {
    // spec: change-signature.AC-008
    let p = rust("rust-bad");
    let Some((_, err, ok)) = p.edit(&["add-param", "src/lib.rs", "total", "c: u32", "--at", "5", "--value", "9"]) else { return };
    assert!(!ok && err.contains("past the end"), "{err}");
    let (_, err, ok) = p.edit(&["remove-param", "src/lib.rs", "total", "zzz"]).unwrap();
    assert!(!ok && err.contains("no parameter"), "{err}");
    assert_eq!(p.read("src/lib.rs"), LIB);
    assert_eq!(p.read("src/other.rs"), OTHER);
}

#[test]
fn a_go_parameter_is_added_to_a_function_called_in_two_files() {
    // spec: change-signature.AC-002
    let p = go("go-add");
    let Some(_) = p.change(&["add-param", "sum.go", "Sum", "c int", "--at", "0", "--value", "7"]) else { return };
    assert!(p.read("sum.go").contains("func Sum(c int, a int, b int) int"));
    assert!(p.read("use.go").contains("Sum(7, 1, 2)"));
    assert!(p.read("also.go").contains("Sum(7, 3, 4)"));
}

#[test]
fn a_go_parameter_is_removed_from_a_function_called_in_two_files() {
    // spec: change-signature.AC-005
    let p = go("go-remove");
    let Some(_) = p.change(&["remove-param", "sum.go", "Sum", "b"]) else { return };
    assert!(p.read("sum.go").contains("func Sum(a int) int"));
    assert!(p.read("use.go").contains("Sum(1) + c.Add(1)"));
    assert!(p.read("also.go").contains("Sum(3)"));
}

#[test]
fn a_go_method_and_its_call_get_the_new_parameter() {
    // spec: change-signature.AC-003
    let p = go("go-method");
    let Some(_) = p.change(&["add-param", "sum.go", "Counter.Add", "by int", "--at", "1", "--value", "2"]) else { return };
    assert!(p.read("sum.go").contains("func (c Counter) Add(n int, by int) int"));
    assert!(p.read("use.go").contains("c.Add(1, 2)"));
}

#[test]
fn the_docs_the_skill_and_the_readme_list_the_commands_and_the_tools() {
    // spec: change-signature.AC-014
    let read = |f: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(f)).unwrap();
    for f in ["docs/agents.md", "docs/tutorial/11-ai-agent-cli-and-mcp.md", "skills/codeos-code-intel/SKILL.md"] {
        let text = read(f);
        for word in ["add-param", "remove-param", "`add_param`", "`remove_param`"] {
            assert!(text.contains(word), "{f} does not list {word}");
        }
    }
    let readme = read("README.md");
    assert!(readme.contains("add-param") && readme.contains("remove-param"), "README.md does not list the commands");
    let mcp = read("src/mcp.rs");
    assert!(mcp.contains("add_param, remove_param"), "the MCP instructions do not list the tools");
}
