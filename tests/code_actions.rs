//! `codeos fix` against real language servers (specs/code-actions.md). Each test needs its
//! server (gopls, rust-analyzer); where it is not installed the test says so and passes, since
//! the actions are the server's and there is nothing of ours to check without it.

use std::path::{Path, PathBuf};
use std::process::Command;

struct Out {
    ok: bool,
    stdout: String,
    stderr: String,
}

/// Runs `codeos fix <args> --no-daemon` in `dir`; None when the server is not installed.
fn fix(dir: &Path, args: &[&str]) -> Option<Out> {
    let out = Command::new(env!("CARGO_BIN_EXE_codeos")).arg("fix").args(args).arg("--no-daemon").current_dir(dir).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    // With --json the error is on stdout.
    if stderr.contains("is not installed") || stdout.contains("is not installed") {
        eprintln!("skipped: {stderr}{stdout}");
        return None;
    }
    Some(Out { ok: out.status.success(), stdout, stderr })
}

/// A temporary folder that goes away with the test.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("codeos-fix-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.0.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.0.join(file)).unwrap()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// A Go module whose `Shout` uses `strings` without importing it (`strings` is on line 4, column 9).
fn go_module(name: &str) -> Dir {
    let dir = Dir::new(name);
    dir.write("go.mod", "module example.com/up\n\ngo 1.21\n");
    dir.write("up.go", "package up\n\nfunc Shout(s string) string {\n\treturn strings.ToUpper(s)\n}\n");
    dir
}

/// A Rust crate with `2 + 3 * 4` on line 2, columns 17 to 22.
fn rust_crate(name: &str) -> Dir {
    let dir = Dir::new(name);
    dir.write("Cargo.toml", "[package]\nname = \"ex\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
    dir.write("src/main.rs", "fn main() {\n    let n = 2 + 3 * 4;\n    println!(\"{n}\");\n}\n");
    dir
}

fn json(out: &Out) -> serde_json::Value {
    serde_json::from_str(&out.stdout).unwrap_or_else(|e| panic!("not JSON ({e}): {}\n{}", out.stdout, out.stderr))
}

/// Whether `program` can be run, to check a fixture still builds after a fix.
fn has(program: &str, arg: &str) -> bool {
    Command::new(program).arg(arg).output().is_ok_and(|o| o.status.success())
}

#[test]
fn a_go_file_missing_an_import_lists_the_quick_fix() {
    // spec: code-actions.AC-001
    let dir = go_module("list-go");
    let Some(out) = fix(&dir.0, &["up.go:4:9", "--json"]) else { return };
    assert!(out.ok, "{}", out.stderr);
    let v = json(&out);
    let actions = v["actions"].as_array().unwrap();
    let import = actions.iter().find(|a| a["kind"] == "quickfix" && a["title"].as_str().unwrap().contains("strings")).unwrap_or_else(|| panic!("{v}"));
    assert_eq!(import["number"], 1);
    assert_eq!(import["diagnostics"][0]["line"], 4);
    assert!(import["diagnostics"][0]["message"].as_str().unwrap().contains("strings"), "{v}");
    // The text listing says the same: numbered, with the diagnostic it fixes.
    let text = fix(&dir.0, &["up.go:4:9"]).unwrap();
    assert!(text.stdout.contains("quickfix") && text.stdout.contains("[fixes 4:9 undefined: strings]"), "{}", text.stdout);
}

#[test]
fn a_rust_range_lists_the_extract_refactors() {
    // spec: code-actions.AC-002
    let dir = rust_crate("list-rust");
    let Some(out) = fix(&dir.0, &["src/main.rs:2:17", "--end", "2:22", "--json"]) else { return };
    assert!(out.ok, "{}", out.stderr);
    let v = json(&out);
    let extract = v["actions"].as_array().unwrap().iter().find(|a| a["title"] == "Extract into variable").unwrap_or_else(|| panic!("{v}"));
    assert_eq!(extract["kind"], "refactor.extract");
    assert!(extract["number"].as_u64().unwrap() >= 1);
}

#[test]
fn applying_the_go_import_fix_by_number_saves_the_file() {
    // spec: code-actions.AC-003
    let dir = go_module("apply-go");
    let Some(listing) = fix(&dir.0, &["up.go:4:9", "--json"]) else { return };
    let v = json(&listing);
    let number = v["actions"].as_array().unwrap().iter().find(|a| a["title"].as_str().unwrap().contains("strings")).unwrap()["number"].to_string();
    let out = fix(&dir.0, &["up.go:4:9", "--apply", &number]).unwrap();
    assert!(out.ok, "{}", out.stderr);
    assert!(dir.read("up.go").contains("import \"strings\""), "{}", dir.read("up.go"));
    assert!(out.stdout.contains("up.go  lines 3-4 (+2 -0)") && out.stdout.contains("Diagnostics: none"), "{}", out.stdout);
    if has("go", "version") {
        let build = Command::new("go").args(["build", "./..."]).current_dir(&dir.0).output().unwrap();
        assert!(build.status.success(), "{}", String::from_utf8_lossy(&build.stderr));
    }
}

#[test]
fn applying_the_rust_extract_refactor_by_title_still_compiles() {
    // spec: code-actions.AC-004
    let dir = rust_crate("apply-rust");
    let Some(out) = fix(&dir.0, &["src/main.rs:2:17", "--end", "2:22", "--apply", "Extract into variable", "--json"]) else { return };
    assert!(out.ok, "{}\n{}", out.stdout, out.stderr);
    let v = json(&out);
    assert_eq!(v["files"][0]["path"], "src/main.rs", "{v}");
    assert_eq!(v["errors"], 0, "{v}");
    let text = dir.read("src/main.rs");
    // `3 * 4` moved into its own `let` and the old place uses it.
    assert_eq!(text.matches("3 * 4").count(), 1, "{text}");
    assert!(!text.contains("2 + 3 * 4") && text.lines().count() == 5, "{text}");
    if has("cargo", "--version") {
        let check = Command::new("cargo").args(["check", "--offline"]).current_dir(&dir.0).output().unwrap();
        assert!(check.status.success(), "{}", String::from_utf8_lossy(&check.stderr));
    }
}

#[test]
fn an_action_that_is_not_there_stops_and_writes_nothing() {
    // spec: code-actions.AC-005
    let dir = go_module("missing");
    let before = dir.read("up.go");
    let Some(by_number) = fix(&dir.0, &["up.go:4:9", "--apply", "99"]) else { return };
    assert!(!by_number.ok);
    assert!(by_number.stderr.contains("there is no action 99") && by_number.stderr.contains("Add import"), "{}", by_number.stderr);
    let by_title = fix(&dir.0, &["up.go:4:9", "--apply", "no such action"]).unwrap();
    assert!(!by_title.ok);
    assert!(by_title.stderr.contains("no action is titled \"no such action\""), "{}", by_title.stderr);
    assert_eq!(dir.read("up.go"), before);
}

#[test]
fn the_docs_list_the_command_and_the_tools() {
    // spec: code-actions.AC-008
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for file in ["docs/agents.md", "README.md", "docs/tutorial/11-ai-agent-cli-and-mcp.md", "skills/codeos-code-intel/SKILL.md"] {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        assert!(text.contains("codeos fix") || text.contains("code_actions"), "{file} does not name codeos fix or code_actions");
        assert!(text.contains("apply_code_action") || text.contains("--apply"), "{file} does not name apply_code_action or --apply");
    }
}
