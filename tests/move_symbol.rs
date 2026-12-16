//! `codeos edit move-symbol` against real language servers (specs/move-symbol.md). Each test
//! builds a fixture project in a temporary folder, moves a symbol and compiles the result with
//! `go build` or `cargo check`. Where the server is not installed the test says so and passes,
//! since the references are the server's answer and there is nothing of ours to check without
//! it.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A fixture project: a temporary folder with the given files, removed when dropped.
struct Project(PathBuf);

impl Project {
    fn new(tag: &str, files: &[(&str, &str)]) -> Project {
        let dir = std::env::temp_dir().join(format!("codeos-move-{tag}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        for (name, text) in files {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        // Symlinks resolved, as the command does, so printed paths compare.
        Project(std::fs::canonicalize(&dir).unwrap())
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    /// Every file of the project as `name` and text, to compare before and after.
    fn snapshot(&self) -> Vec<(String, String)> {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else {
                    out.push(p);
                }
            }
        }
        let mut files = Vec::new();
        walk(&self.0, &mut files);
        files.sort();
        // The servers write Cargo.lock and target/ by themselves.
        files
            .iter()
            .map(|p| (p.strip_prefix(&self.0).unwrap().display().to_string(), p))
            .filter(|(name, _)| name != "Cargo.lock" && !name.starts_with("target/"))
            .map(|(name, p)| (name, std::fs::read_to_string(p).unwrap_or_default()))
            .collect()
    }

    /// Runs `codeos edit move-symbol <args>` here; the exit status, stdout and stderr, or
    /// None when the language server is not installed.
    fn move_symbol(&self, args: &[&str]) -> Option<(bool, String, String)> {
        let out = Command::new(env!("CARGO_BIN_EXE_codeos")).args(["edit", "move-symbol"]).args(args).arg("--no-daemon").current_dir(&self.0).output().unwrap();
        let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned());
        // With --json the error is on stdout.
        if stderr.contains("is not installed") || stdout.contains("is not installed") {
            eprintln!("skipped: {stderr}{stdout}");
            return None;
        }
        Some((out.status.success(), stdout, stderr))
    }

    /// Whether `program args` succeeds here; its output when not.
    fn builds(&self, program: &str, args: &[&str]) -> Result<(), String> {
        let out = Command::new(program).args(args).current_dir(&self.0).output().map_err(|e| format!("{program}: {e}"))?;
        if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout)) }
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

const GO_MOD: (&str, &str) = ("go.mod", "module example.com/shapes\n\ngo 1.21\n");
const GO_A: &str = "package shapes\n\n// Double doubles a number.\nfunc Double(n int) int {\n\treturn n * 2\n}\n\nfunc Keep() int { return Double(2) }\n";

#[test]
fn a_go_function_moves_to_a_new_file_with_its_comment() {
    // spec: move-symbol.AC-001
    let p = Project::new("go1", &[GO_MOD, ("a.go", GO_A)]);
    let Some((ok, out, err)) = p.move_symbol(&["a.go", "Double", "b.go"]) else { return };
    assert!(ok, "{out}{err}");
    assert_eq!(p.read("b.go"), "package shapes\n\n// Double doubles a number.\nfunc Double(n int) int {\n\treturn n * 2\n}\n");
    assert_eq!(p.read("a.go"), "package shapes\n\nfunc Keep() int { return Double(2) }\n");
    p.builds("go", &["build", "./..."]).unwrap();
    assert!(out.contains("moved function Double to b.go"), "{out}");
    assert!(out.contains("Diagnostics: none"), "{out}");
}

#[test]
fn a_dry_run_changes_nothing() {
    // spec: move-symbol.AC-002
    let go = Project::new("dry-go", &[GO_MOD, ("a.go", GO_A)]);
    let before = go.snapshot();
    let Some((ok, out, err)) = go.move_symbol(&["a.go", "Double", "b.go", "--dry-run"]) else { return };
    assert!(ok, "{out}{err}");
    assert!(out.contains("would move function Double to b.go"), "{out}");
    assert_eq!(go.snapshot(), before);
    assert!(!go.0.join("b.go").exists());

    let rs = rust_project("dry-rs", LIB_PRIVATE);
    let before = rs.snapshot();
    let Some((ok, out, err)) = rs.move_symbol(&["src/lib.rs", "helper", "src/util.rs", "--dry-run"]) else { return };
    assert!(ok, "{out}{err}");
    assert!(out.contains("would move function helper to src/util.rs"), "{out}");
    assert!(out.contains("would change src/lib.rs"), "{out}");
    assert_eq!(rs.snapshot(), before);
}

#[test]
fn a_go_function_takes_its_imports_along() {
    // spec: move-symbol.AC-003
    let a = "package shapes\n\nimport \"strings\"\n\nfunc Shout(s string) string { return strings.ToUpper(s) }\n\nfunc Keep() string { return Shout(\"a\") }\n";
    let p = Project::new("go-imports", &[GO_MOD, ("a.go", a), ("b.go", "package shapes\n")]);
    let Some((ok, out, err)) = p.move_symbol(&["a.go", "Shout", "b.go"]) else { return };
    assert!(ok, "{out}{err}");
    assert!(p.read("b.go").contains("import \"strings\""), "{}", p.read("b.go"));
    assert!(!p.read("a.go").contains("strings"), "{}", p.read("a.go"));
    p.builds("go", &["build", "./..."]).unwrap();
}

#[test]
fn what_cannot_be_fixed_is_listed() {
    // spec: move-symbol.AC-007
    let a = "package shapes\n\nfunc Broken() int { return Missing() }\n\nfunc Keep() int { return 1 }\n";
    let p = Project::new("go-unfixed", &[GO_MOD, ("a.go", a)]);
    let Some((ok, out, err)) = p.move_symbol(&["a.go", "Broken", "b.go", "--json"]) else { return };
    assert!(ok, "{out}{err}");
    let json: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    let unfixed = json["unfixed"].as_array().unwrap();
    assert!(unfixed.iter().any(|d| d["path"] == "b.go" && d["message"].as_str().unwrap().contains("Missing")), "{out}");
    let (_, text, _) = p.move_symbol(&["b.go", "Broken", "c.go"]).unwrap();
    assert!(text.contains("Not fixed: 1 errors"), "{text}");
    assert!(text.contains("c.go:3:"), "{text}");
}

#[test]
fn what_cannot_work_reliably_is_refused() {
    // spec: move-symbol.AC-008
    let go = Project::new("refuse-go", &[GO_MOD, ("a.go", GO_A), ("sub/keep.go", "package sub\n"), ("x.py", "def f():\n    pass\n")]);
    let before = go.snapshot();
    let Some((ok, _, err)) = go.move_symbol(&["a.go", "Double", "sub/b.go"]) else { return };
    assert!(!ok && err.contains("another Go package"), "{err}");
    let (ok, _, err) = go.move_symbol(&["a.go", "Double", "a.go"]).unwrap();
    assert!(!ok && err.contains("the file the symbol is in"), "{err}");
    let (ok, _, err) = go.move_symbol(&["x.py", "f", "y.py"]).unwrap();
    assert!(!ok && err.contains("works for Rust and Go"), "{err}");
    assert_eq!(go.snapshot(), before);

    let lib = "mod a;\n\nstruct Table;\n\nimpl Table {\n    fn row(&self) -> u32 {\n        1\n    }\n}\n";
    let rs = rust_project("refuse-rs", lib);
    let before = rs.snapshot();
    let Some((ok, _, err)) = rs.move_symbol(&["src/lib.rs", "Table::row", "src/a.rs"]) else { return };
    assert!(!ok && err.contains("inside impl Table"), "{err}");
    assert_eq!(rs.snapshot(), before);
}

// ---- Rust ------------------------------------------------------------------------------

const CARGO: &str = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const LIB_PRIVATE: &str = "mod a;\n\npub fn run() -> u32 {\n    helper(1) + a::two()\n}\n\n/// Adds one.\nfn helper(x: u32) -> u32 {\n    x + 1\n}\n";

fn rust_project(tag: &str, lib: &str) -> Project {
    Project::new(tag, &[("Cargo.toml", CARGO), ("src/lib.rs", lib), ("src/a.rs", "pub fn two() -> u32 {\n    2\n}\n")])
}

#[test]
fn a_rust_function_moves_to_a_new_module_and_its_callers_import_it() {
    // spec: move-symbol.AC-004
    // spec: move-symbol.AC-006
    let p = rust_project("rs-new", LIB_PRIVATE);
    let Some((ok, out, err)) = p.move_symbol(&["src/lib.rs", "helper", "src/util.rs"]) else { return };
    assert!(ok, "{out}{err}");
    let lib = p.read("src/lib.rs");
    assert!(lib.contains("mod util;"), "{lib}");
    assert!(!lib.contains("fn helper"), "{lib}");
    // The caller in the module the function left imports it.
    assert!(lib.contains("use ") && lib.contains("util::helper"), "{lib}");
    assert_eq!(p.read("src/util.rs"), "/// Adds one.\npub(crate) fn helper(x: u32) -> u32 {\n    x + 1\n}\n");
    p.builds("cargo", &["check", "--offline", "--quiet"]).unwrap();
    assert!(out.contains("Diagnostics: none"), "{out}");
}

#[test]
fn rust_paths_and_use_lines_follow_the_function_to_its_new_module() {
    // spec: move-symbol.AC-005
    let lib = "mod a;\nmod b;\nmod d;\nmod e;\n\npub fn run() -> u32 {\n    b::twice(1) + d::both() + e::via_path()\n}\n";
    let p = Project::new(
        "rs-paths",
        &[
            ("Cargo.toml", CARGO),
            ("src/lib.rs", lib),
            ("src/a.rs", "pub fn helper() -> u32 {\n    1\n}\n\npub fn other() -> u32 {\n    2\n}\n"),
            ("src/b.rs", "use crate::a::helper;\n\npub fn twice(x: u32) -> u32 {\n    helper() + x\n}\n"),
            ("src/d.rs", "use crate::a::{helper, other};\n\npub fn both() -> u32 {\n    helper() + other()\n}\n"),
            ("src/e.rs", "pub fn via_path() -> u32 {\n    crate::a::helper()\n}\n"),
        ],
    );
    let Some((ok, out, err)) = p.move_symbol(&["src/a.rs", "helper", "src/c.rs"]) else { return };
    assert!(ok, "{out}{err}");
    assert!(p.read("src/lib.rs").contains("mod c;"), "{}", p.read("src/lib.rs"));
    assert_eq!(p.read("src/b.rs"), "use crate::c::helper;\n\npub fn twice(x: u32) -> u32 {\n    helper() + x\n}\n");
    assert_eq!(p.read("src/d.rs"), "use crate::a::other;\nuse crate::c::helper;\n\npub fn both() -> u32 {\n    helper() + other()\n}\n");
    assert_eq!(p.read("src/e.rs"), "pub fn via_path() -> u32 {\n    crate::c::helper()\n}\n");
    assert_eq!(p.read("src/a.rs"), "pub fn other() -> u32 {\n    2\n}\n");
    p.builds("cargo", &["check", "--offline", "--quiet"]).unwrap();
}

#[test]
fn the_docs_the_tutorial_the_readme_and_the_skill_list_the_command_and_the_tool() {
    // spec: move-symbol.AC-010
    let read = |f: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(f)).unwrap();
    for f in ["docs/agents.md", "docs/tutorial/11-ai-agent-cli-and-mcp.md", "README.md", "skills/codeos-code-intel/SKILL.md"] {
        let text = read(f);
        assert!(text.contains("move-symbol"), "{f} does not list move-symbol");
        assert!(text.contains("move_symbol"), "{f} does not list move_symbol");
    }
}
