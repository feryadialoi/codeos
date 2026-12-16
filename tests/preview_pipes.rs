//! `codeos preview` reads a pipe, and draws a diagram from a file not named .md.

use std::io::Write;
use std::process::{Command, Stdio};

fn preview(args: &[&str], stdin: &str) -> (i32, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_codeos"))
        .arg("preview")
        .args(args)
        .arg("--plain")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned())
}

const DIAGRAM: &str = "flowchart LR\n  A --> B\n";

fn boxes(out: &str) -> bool {
    out.contains("│ A ├") && out.contains("▶│ B │")
}

#[test]
fn a_diagram_on_stdin_is_drawn() {
    // spec: preview-pipes.AC-001
    let (code, out) = preview(&[], DIAGRAM);
    assert_eq!(code, 0, "{out}");
    assert!(boxes(&out), "{out}");
    let (code, out) = preview(&["-"], DIAGRAM);
    assert_eq!(code, 0, "{out}");
    assert!(boxes(&out), "{out}");
}

#[test]
fn a_file_not_named_md_that_starts_with_a_diagram_is_drawn() {
    // spec: preview-pipes.AC-002
    let file = std::env::temp_dir().join(format!("codeos-preview-pipe-{}", std::process::id()));
    std::fs::write(&file, DIAGRAM).unwrap();
    let (code, out) = preview(&[file.to_str().unwrap()], "");
    std::fs::remove_file(&file).ok();
    assert_eq!(code, 0, "{out}");
    assert!(boxes(&out), "{out}");
}

#[test]
fn markdown_on_stdin_stays_markdown() {
    // spec: preview-pipes.AC-003
    let (code, out) = preview(&[], "# Title\n\nSome text.\n");
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Title") && out.contains("Some text.") && !out.contains("diagram"), "{out}");
}
