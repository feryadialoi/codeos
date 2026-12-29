//! `codeos problems` against real language servers and the docs (specs/project-problems.md).
//! Each server test needs its server (rust-analyzer, gopls); where it is not installed the test
//! says so and passes, since the answer is the server's.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Runs `codeos problems <args> --no-daemon` in `dir`: (exit success, stdout, stderr); None
/// when the server is not installed.
fn problems(dir: &Path, args: &[&str]) -> Option<(bool, String, String)> {
    let out = Command::new(env!("CARGO_BIN_EXE_codeos")).arg("problems").args(args).arg("--no-daemon").current_dir(dir).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if stderr.contains("is not installed") || stdout.contains("is not installed") {
        eprintln!("skipped: {stderr}{stdout}");
        return None;
    }
    Some((out.status.success(), stdout, stderr))
}

fn fixture(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("codeos-problems-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    for (path, text) in files {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir.canonicalize().unwrap()
}

/// The lines of the answer without the drawings: the problems (`path:line:column`) and the
/// count line.
fn undrawn(out: &str) -> Vec<&str> {
    out.lines().filter(|l| l.starts_with("src/") || l.starts_with("main.go") || l.starts_with("util/") || l.contains(" in ")).collect()
}

/// A Rust crate whose `src/util.rs` nobody opens: a use of a moved value (only `cargo check`
/// finds it), then an unused variable.
fn rust_crate() -> PathBuf {
    fixture(
        "rs",
        &[
            ("Cargo.toml", "[package]\nname = \"probs\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
            ("src/lib.rs", "pub mod util;\n"),
            (
                "src/util.rs",
                "pub fn moved() -> usize {\n    let s = String::from(\"a\");\n    let t = s;\n    let n = s.len() + t.len();\n    let unused = 5;\n    n\n}\n",
            ),
        ],
    )
}

/// A Go module with an undefined name in `main.go` and, in the package `util`, a Printf call
/// with an argument of the wrong type (gopls's printf warning).
fn go_module(name: &str) -> PathBuf {
    fixture(
        name,
        &[
            ("go.mod", "module example.com/probs\n\ngo 1.21\n"),
            ("main.go", "package probs\n\nfunc Run() int {\n\treturn missing + 1\n}\n"),
            ("util/util.go", "package util\n\nimport \"fmt\"\n\nfunc Show() {\n\tfmt.Printf(\"%d\\n\", \"text\")\n}\n"),
        ],
    )
}

#[test]
fn a_rust_crate_lists_the_error_and_the_warning_of_a_file_nobody_opened() {
    // spec: project-problems.AC-001
    // spec: project-problems.AC-003
    let dir = rust_crate();
    let out = problems(&dir, &[]);
    std::fs::remove_dir_all(&dir).ok();
    let Some((ok, out, err)) = out else { return };
    assert!(ok, "{err}");
    let lines = undrawn(&out);
    assert_eq!(lines.len(), 3, "{out}");
    // The error is what cargo check finds (E0382, borrow of a moved value), the warning is on a later line.
    assert!(lines[0].starts_with("src/util.rs:4:") && lines[0].contains("error") && lines[0].contains("E0382"), "{out}");
    assert!(lines[1].starts_with("src/util.rs:5:") && lines[1].contains("warning") && lines[1].contains("unused"), "{out}");
    assert_eq!(lines[2], "1 error, 1 warning in 1 file");
}

#[test]
fn a_go_module_lists_both_problems_sorted_by_file() {
    // spec: project-problems.AC-002
    let dir = go_module("go-sorted");
    let out = problems(&dir, &[]);
    std::fs::remove_dir_all(&dir).ok();
    let Some((ok, out, err)) = out else { return };
    assert!(ok, "{err}");
    let lines = undrawn(&out);
    assert_eq!(lines.len(), 3, "{out}");
    assert!(lines[0].starts_with("main.go:4:") && lines[0].contains("error") && lines[0].contains("undefined: missing"), "{out}");
    assert!(lines[1].starts_with("util/util.go:6:") && lines[1].contains("warning") && lines[1].contains("printf"), "{out}");
    assert_eq!(lines[2], "1 error, 1 warning in 2 files");
}

#[test]
fn severity_lists_only_errors_or_only_warnings_and_refuses_other_values() {
    // spec: project-problems.AC-004
    let dir = go_module("go-severity");
    let errors = problems(&dir, &["--severity", "error"]);
    let warnings = problems(&dir, &["--severity", "warning"]);
    let info = problems(&dir, &["--severity", "info"]);
    // A json answer for a folder given by name, from another folder.
    let from_above = problems(dir.parent().unwrap(), &[dir.file_name().unwrap().to_str().unwrap(), "--json"]);
    std::fs::remove_dir_all(&dir).ok();
    let (Some(errors), Some(warnings), Some(info), Some(from_above)) = (errors, warnings, info, from_above) else { return };
    assert_eq!(errors.1, "main.go:4:9  error UndeclaredName  undefined: missing [compiler]\n  |\n4 |     return missing + 1\n  |            ^^^^^^^\n\n1 error, 0 warnings in 1 file\n", "{}", errors.2);
    assert!(warnings.1.starts_with("util/util.go:6:") && warnings.1.ends_with("0 errors, 1 warning in 1 file\n"), "{}", warnings.1);
    assert!(!info.0 && info.2.contains("--severity needs error or warning"), "{}", info.2);
    let json: serde_json::Value = serde_json::from_str(&from_above.1).unwrap();
    assert_eq!((json["errors"].clone(), json["warnings"].clone(), json["files"].clone(), json["total"].clone()), (1.into(), 1.into(), 2.into(), 2.into()));
    assert_eq!(json["problems"][1]["path"], "util/util.go");
}

#[test]
fn a_folder_with_nothing_to_check_says_so_and_fails() {
    // spec: project-problems.AC-007
    let dir = fixture("none", &[("notes.txt", "hello\n"), ("data/table.csv", "a,b\n")]);
    let out = problems(&dir, &[]);
    std::fs::remove_dir_all(&dir).ok();
    let (ok, stdout, stderr) = out.unwrap();
    assert!(!ok, "{stdout}");
    assert!(stderr.contains("no file with a language server"), "{stderr}");
}

#[test]
fn the_docs_and_the_skill_list_the_command_and_the_tool() {
    // spec: project-problems.AC-010
    let read = |f: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(f)).unwrap();
    for f in ["docs/agents.md", "docs/tutorial/11-ai-agent-cli-and-mcp.md", "skills/codeos-code-intel/SKILL.md"] {
        let text = read(f);
        assert!(text.contains("codeos problems"), "{f} does not list codeos problems");
        assert!(text.contains("`problems`"), "{f} does not list the problems tool");
    }
    assert!(read("README.md").contains("`problems`"), "README.md does not list problems");
}
