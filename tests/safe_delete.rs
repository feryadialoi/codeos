//! `codeos edit safe-delete` against real language servers (specs/safe-delete.md). Each test
//! needs its server (rust-analyzer, gopls); where it is not installed the test says so and
//! passes, since the answer is the server's.

use std::path::{Path, PathBuf};
use std::process::Command;

static SERVER: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Run {
    code: i32,
    out: String,
}

/// A temporary Cargo crate whose src/lib.rs is `lib`; removed on drop.
struct Fixture(PathBuf);

impl Fixture {
    fn rust(name: &str, lib: &str) -> Fixture {
        let dir = std::env::temp_dir().join(format!("codeos-safedel-{name}-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
        std::fs::write(dir.join("src/lib.rs"), lib).unwrap();
        Fixture(dir)
    }

    fn go(name: &str, source: &str) -> Fixture {
        let dir = std::env::temp_dir().join(format!("codeos-safedel-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("go.mod"), "module example.com/fixture\n\ngo 1.21\n").unwrap();
        std::fs::write(dir.join("main.go"), source).unwrap();
        Fixture(dir)
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.0.join(file)).unwrap()
    }

    /// `codeos edit safe-delete <file> <symbol> ...`; None when the server is not installed.
    fn safe_delete(&self, file: &str, symbol: &str, extra: &[&str]) -> Option<Run> {
        // One language server at a time: a cold rust-analyzer per test, all at once, runs past its timeout.
        let _one = SERVER.lock().unwrap_or_else(|e| e.into_inner());
        let out = Command::new(env!("CARGO_BIN_EXE_codeos"))
            .args(["edit", "safe-delete", file, symbol, "--no-daemon"])
            .args(extra)
            .current_dir(&self.0)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.contains("is not installed") {
            eprintln!("skipped: {stderr}");
            return None;
        }
        Some(Run { code: out.status.code().unwrap_or(-1), out: format!("{}{stderr}", String::from_utf8_lossy(&out.stdout)) })
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

const RUST: &str = "\
/// Never called.
#[inline]
pub fn unused() -> u32 {
    1
}

pub fn countdown(n: u32) -> u32 {
    if n == 0 { 0 } else { countdown(n - 1) }
}

pub fn helper() -> u32 {
    2
}

pub fn caller() -> u32 {
    helper()
}

pub trait Shape {
    fn area(&self) -> u32;
}

pub struct Square;

impl Shape for Square {
    fn area(&self) -> u32 {
        1
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn it_works() {
        assert_eq!(1, 1);
    }
}
";

#[test]
fn an_unused_rust_function_is_deleted_with_its_doc_comment() {
    // spec: safe-delete.AC-001
    let f = Fixture::rust("unused", RUST);
    let Some(r) = f.safe_delete("src/lib.rs", "unused", &[]) else { return };
    assert_eq!(r.code, 0, "{}", r.out);
    let text = f.read("src/lib.rs");
    assert!(!text.contains("unused") && !text.contains("Never called") && !text.contains("#[inline]"), "{text}");
    assert!(text.starts_with("pub fn countdown"), "{text}");
    assert!(r.out.contains("- /// Never called.") && r.out.contains("- pub fn unused() -> u32 {"), "{}", r.out);
}

#[test]
fn a_rust_function_that_only_calls_itself_is_deleted() {
    // spec: safe-delete.AC-002
    let f = Fixture::rust("recursive", RUST);
    let Some(r) = f.safe_delete("src/lib.rs", "countdown", &[]) else { return };
    assert_eq!(r.code, 0, "{}", r.out);
    assert!(!f.read("src/lib.rs").contains("countdown"));
}

#[test]
fn an_unused_go_function_is_deleted_with_its_doc_comment() {
    // spec: safe-delete.AC-003
    let f = Fixture::go("go-unused", "package main\n\n// Spare is never called.\nfunc Spare() int {\n\treturn 1\n}\n\nfunc main() {}\n");
    let Some(r) = f.safe_delete("main.go", "Spare", &[]) else { return };
    assert_eq!(r.code, 0, "{}", r.out);
    assert_eq!(f.read("main.go"), "package main\n\nfunc main() {}\n");
}

#[test]
fn a_used_rust_function_is_refused_and_its_use_listed() {
    // spec: safe-delete.AC-005
    let f = Fixture::rust("used", RUST);
    let Some(r) = f.safe_delete("src/lib.rs", "helper", &[]) else { return };
    assert_eq!(r.code, 1, "{}", r.out);
    assert_eq!(f.read("src/lib.rs"), RUST);
    assert!(r.out.contains("src/lib.rs:16:5  helper()"), "{}", r.out);
    assert!(!r.out.contains("src/lib.rs:11"), "the declaration is not a use: {}", r.out);
}

#[test]
fn a_used_go_function_is_refused_and_its_use_listed() {
    // spec: safe-delete.AC-006
    let source = "package main\n\nfunc helper() int {\n\treturn 2\n}\n\nfunc main() {\n\t_ = helper()\n}\n";
    let f = Fixture::go("go-used", source);
    let Some(r) = f.safe_delete("main.go", "helper", &[]) else { return };
    assert_eq!(r.code, 1, "{}", r.out);
    assert_eq!(f.read("main.go"), source);
    assert!(r.out.contains("main.go:8:6  _ = helper()"), "{}", r.out);
}

#[test]
fn force_deletes_a_used_function_and_lists_what_breaks() {
    // spec: safe-delete.AC-007
    let f = Fixture::rust("force", RUST);
    let Some(r) = f.safe_delete("src/lib.rs", "helper", &["--force"]) else { return };
    assert_eq!(r.code, 0, "{}", r.out);
    assert!(!f.read("src/lib.rs").contains("pub fn helper"));
    assert!(r.out.contains("now break") && r.out.contains("src/lib.rs:16:5  helper()"), "{}", r.out);
}

#[test]
fn a_trait_with_an_implementation_is_refused_and_the_impl_listed() {
    // spec: safe-delete.AC-008
    let f = Fixture::rust("trait", RUST);
    let Some(r) = f.safe_delete("src/lib.rs", "Shape", &[]) else { return };
    assert_eq!(r.code, 1, "{}", r.out);
    assert_eq!(f.read("src/lib.rs"), RUST);
    assert!(r.out.contains("impl Shape for Square {"), "{}", r.out);
}

#[test]
fn a_rust_test_function_is_deleted_with_its_attribute() {
    // spec: safe-delete.AC-009
    let f = Fixture::rust("testfn", RUST);
    let Some(r) = f.safe_delete("src/lib.rs", "tests::it_works", &[]) else { return };
    assert_eq!(r.code, 0, "{}", r.out);
    let text = f.read("src/lib.rs");
    assert!(!text.contains("it_works") && !text.contains("#[test]"), "{text}");
    assert!(text.ends_with("mod tests {\n}\n"), "{text}");
}

#[test]
fn the_docs_the_skill_and_the_readme_name_the_command_and_the_tool() {
    // spec: safe-delete.AC-010
    let read = |f: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(f)).unwrap();
    for f in ["docs/agents.md", "docs/tutorial/11-ai-agent-cli-and-mcp.md", "skills/codeos-code-intel/SKILL.md"] {
        let text = read(f);
        assert!(text.contains("safe-delete"), "{f} does not list safe-delete");
        assert!(text.contains("`safe_delete`"), "{f} does not list the safe_delete tool");
    }
    assert!(read("README.md").contains("safe-delete"), "README.md does not list safe-delete");
}
