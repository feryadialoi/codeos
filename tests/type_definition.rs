//! `codeos typedef` against real language servers (specs/type-definition.md). Each test needs
//! its server (rust-analyzer, gopls); where it is not installed the test says so and passes,
//! since the answer is the server's and there is nothing of ours to check without it.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Runs `codeos typedef <target> --no-daemon` in `dir`; its output, or None when the server is
/// not installed.
fn type_definition(dir: &Path, target: &str) -> Option<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_codeos")).args(["typedef", target, "--no-daemon"]).current_dir(dir).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    if stderr.contains("is not installed") {
        eprintln!("skipped: {stderr}");
        return None;
    }
    assert!(out.status.success(), "codeos typedef {target} failed: {stderr}");
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("codeos-typedef-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_rust_variable_gives_the_struct_of_its_type() {
    // spec: type-definition.AC-001
    let dir = temp_dir("rust");
    std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"typedef_demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("src/main.rs"),
        "struct Foo {\n    n: u32,\n}\n\nimpl Foo {\n    fn new() -> Foo {\n        Foo { n: 1 }\n    }\n}\n\nfn main() {\n    let x = Foo::new();\n    println!(\"{}\", x.n);\n}\n",
    )
    .unwrap();
    let out = type_definition(&dir, "src/main.rs:12:9");
    std::fs::remove_dir_all(&dir).ok();
    let Some(out) = out else { return };
    assert!(out.contains("struct Foo"), "{out}");
}

#[test]
fn a_go_variable_gives_the_struct_of_its_type() {
    // spec: type-definition.AC-002
    let dir = temp_dir("go");
    std::fs::write(dir.join("go.mod"), "module example.com/shapes\n\ngo 1.21\n").unwrap();
    std::fs::write(
        dir.join("shapes.go"),
        "package shapes\n\ntype Square struct{ side float64 }\n\nfunc Make() float64 {\n\ts := Square{side: 2}\n\treturn s.side\n}\n",
    )
    .unwrap();
    let out = type_definition(&dir, "shapes.go:6:2");
    std::fs::remove_dir_all(&dir).ok();
    let Some(out) = out else { return };
    assert!(out.contains("type Square struct"), "{out}");
}

#[test]
fn the_docs_and_the_skill_list_the_command_and_the_tool() {
    // spec: type-definition.AC-004
    let read = |f: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(f)).unwrap();
    for f in ["docs/agents.md", "docs/tutorial/11-ai-agent-cli-and-mcp.md", "skills/codeos-code-intel/SKILL.md"] {
        let text = read(f);
        assert!(text.contains("codeos typedef"), "{f} does not list codeos typedef");
        assert!(text.contains("`type_definition`"), "{f} does not list the type_definition tool");
    }
    let readme = read("README.md");
    assert!(readme.contains("`typedef`"), "README.md does not list typedef");
}
