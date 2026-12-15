//! `codeos impl` against real language servers (specs/implementations.md). Each test needs its
//! server (rust-analyzer, gopls); where it is not installed the test says so and passes, since
//! the answer is the server's and there is nothing of ours to check without it.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Runs `codeos impl <target> --no-daemon` in `dir`; its output, or None when the server is
/// not installed.
fn implementations(dir: &Path, target: &str) -> Option<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_codeos")).args(["impl", target, "--no-daemon"]).current_dir(dir).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    if stderr.contains("is not installed") {
        eprintln!("skipped: {stderr}");
        return None;
    }
    assert!(out.status.success(), "codeos impl {target} failed: {stderr}");
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `file:line:column` of the first line of `file` (under the crate) starting with `prefix`,
/// at `word` in it.
fn at(file: &str, prefix: &str, word: &str) -> String {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(file)).unwrap();
    let (i, line) = text.lines().enumerate().find(|(_, l)| l.starts_with(prefix)).unwrap_or_else(|| panic!("{prefix} not in {file}"));
    format!("{file}:{}:{}", i + 1, line.find(word).unwrap() + 1)
}

#[test]
fn a_rust_trait_lists_the_types_that_implement_it() {
    // spec: implementations.AC-001
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let Some(out) = implementations(root, &at("src/pr.rs", "pub trait Source", "Source")) else { return };
    assert!(out.contains("impl Source for GitHub {"), "{out}");
    assert!(out.contains("impl Source for Fake {"), "{out}");
}

#[test]
fn a_rust_struct_lists_its_impl_blocks() {
    // spec: implementations.AC-002
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let Some(out) = implementations(root, &at("src/pr.rs", "pub struct GitHub", "GitHub")) else { return };
    assert!(out.contains("impl Source for GitHub {"), "{out}");
}

#[test]
fn a_go_interface_lists_the_structs_that_implement_it() {
    // spec: implementations.AC-003
    let dir: PathBuf = std::env::temp_dir().join(format!("codeos-impl-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("go.mod"), "module example.com/shapes\n\ngo 1.21\n").unwrap();
    std::fs::write(
        dir.join("shapes.go"),
        "package shapes\n\ntype Shape interface {\n\tArea() float64\n}\n\ntype Square struct{ side float64 }\n\nfunc (s Square) Area() float64 { return s.side * s.side }\n\ntype Circle struct{ r float64 }\n\nfunc (c Circle) Area() float64 { return 3 * c.r * c.r }\n\ntype Label struct{}\n",
    )
    .unwrap();
    let out = implementations(&dir, "shapes.go:3:6");
    std::fs::remove_dir_all(&dir).ok();
    let Some(out) = out else { return };
    assert!(out.contains("type Square struct"), "{out}");
    assert!(out.contains("type Circle struct"), "{out}");
    assert!(!out.contains("Label"), "{out}");
}

#[test]
fn the_docs_and_the_skill_list_the_command_and_the_tool() {
    // spec: implementations.R-004
    let read = |f: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(f)).unwrap();
    for f in ["docs/agents.md", "docs/tutorial/11-ai-agent-cli-and-mcp.md", "skills/codeos-code-intel/SKILL.md"] {
        let text = read(f);
        assert!(text.contains("codeos impl"), "{f} does not list codeos impl");
        assert!(text.contains("`implementations`"), "{f} does not list the implementations tool");
    }
    assert!(read("README.md").contains("`impl`"), "README.md does not list impl");
}
