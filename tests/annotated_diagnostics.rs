//! `codeos diagnostics` draws errors on the code, against real language servers, and the docs
//! show it (specs/annotated-diagnostics.md). Where a server is not installed the test says so
//! and passes, since the answer is the server's.

use std::path::Path;
use std::process::Command;

/// Runs `codeos diagnostics <file>` on a project of `files`; None without the server.
fn diagnostics(name: &str, files: &[(&str, &str)], file: &str) -> Option<String> {
    let dir = std::env::temp_dir().join(format!("codeos-annotated-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    for (path, text) in files {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_codeos")).args(["diagnostics", file, "--no-daemon"]).current_dir(&dir).output().unwrap();
    std::fs::remove_dir_all(&dir).ok();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    if stderr.contains("is not installed") {
        eprintln!("skipped: {stderr}");
        return None;
    }
    assert!(out.status.success(), "{stderr}");
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[test]
fn a_go_error_is_drawn_with_the_rest_of_its_message() {
    // spec: annotated-diagnostics.AC-001
    let main = "package main\n\ntype Store interface{ Get(id string) error }\ntype mem struct{}\n\nfunc (m *mem) Get(id int) error { return nil }\n\nfunc main() {\n\tvar s Store = &mem{}\n\t_ = s\n}\n";
    let Some(out) = diagnostics("go", &[("go.mod", "module example.com/a\n\ngo 1.21\n"), ("main.go", main)], "main.go") else { return };
    assert!(out.starts_with("main.go:9:16  error "), "{out}");
    assert!(out.contains("9 |     var s Store = &mem{}\n  |                   ^^^^^^\n"), "{out}");
    assert!(out.contains("have Get(int) error\n") && out.contains("want Get(string) error\n"), "{out}");
}

#[test]
fn typescript_sends_its_related_places() {
    // `tsc --lsp` leaves them out unless the client says it supports them; the older
    // typescript-language-server sends no diagnostics this test could rely on.
    // spec: annotated-diagnostics.AC-014
    // spec: annotated-diagnostics.AC-002
    let tsc7 = Command::new("tsc").arg("--version").output().is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("Version 7"));
    if !tsc7 {
        eprintln!("skipped: tsc 7 is not installed");
        return;
    }
    let src = "interface User { name: string; age: number }\nconst u: User = { name: \"a\" };\nexport { u };\n";
    let Some(out) = diagnostics("ts", &[("tsconfig.json", "{\"compilerOptions\":{\"strict\":true}}"), ("a.ts", src)], "a.ts") else { return };
    assert!(out.contains("--- 'age' is declared here."), "{out}");
}

#[test]
fn a_rust_error_is_rustcs_drawing_and_its_places_are_not_listed_again() {
    // spec: annotated-diagnostics.AC-005
    // spec: annotated-diagnostics.AC-006
    let src = "pub fn keep(v: &mut Vec<String>, app: &String) {\n    let first = &v[0];\n    v.push(app.clone());\n    println!(\"{first}\");\n}\n";
    let toml = "[package]\nname = \"drawn\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    let Some(out) = diagnostics("rs", &[("Cargo.toml", toml), ("src/lib.rs", src)], "src/lib.rs") else { return };
    assert_eq!(out.lines().filter(|l| l.starts_with("src/lib.rs:")).count(), 1, "{out}");
    assert!(out.contains("- immutable borrow occurs here") && out.contains("^ mutable borrow occurs here") && out.contains("- immutable borrow later used here"), "{out}");
}

#[test]
fn the_docs_and_the_skill_show_the_drawing() {
    // spec: annotated-diagnostics.AC-015
    let read = |f: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(f)).unwrap();
    for f in ["docs/agents.md", "docs/tutorial/11-ai-agent-cli-and-mcp.md", "skills/codeos-code-intel/SKILL.md"] {
        assert!(read(f).contains("---   ^^^ expected"), "{f} does not show the drawing");
    }
    assert!(read("README.md").contains("drawn on the code"));
}
