//! `codeos imports` against real language servers (specs/organize-imports.md). Each test needs
//! its server (gopls, typescript-language-server, rust-analyzer); where it is not installed the
//! test says so and passes, since the answer is the server's.

use std::path::{Path, PathBuf};
use std::process::Command;

struct Run {
    out: String,
    ok: bool,
}

/// A fresh temporary folder for one test.
fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("codeos-imports-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(dir: &Path, file: &str, text: &str) {
    let path = dir.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Runs `codeos imports <files> --no-daemon` in `dir`; None when the server is not installed.
fn imports(dir: &Path, files: &[&str]) -> Option<Run> {
    let out = Command::new(env!("CARGO_BIN_EXE_codeos")).arg("imports").args(files).arg("--no-daemon").current_dir(dir).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    if stderr.contains("is not installed") {
        eprintln!("skipped: {stderr}");
        return None;
    }
    let text = format!("{}{stderr}", String::from_utf8_lossy(&out.stdout));
    Some(Run { out: text, ok: out.status.success() })
}

const GO_MOD: &str = "module example.com/tidy\n\ngo 1.21\n";
const GO_UNUSED: &str = "package main\n\nimport (\n\t\"os\"\n\t\"fmt\"\n)\n\nfunc main() {\n\tfmt.Println(\"hi\")\n}\n";

#[test]
fn go_unused_import_is_removed_and_the_file_saved() {
    // spec: organize-imports.AC-001
    let dir = temp("go");
    write(&dir, "go.mod", GO_MOD);
    write(&dir, "main.go", GO_UNUSED);
    let Some(run) = imports(&dir, &["main.go"]) else { return };
    assert!(run.ok, "{}", run.out);
    assert!(run.out.contains("main.go: organized, 1 line removed"), "{}", run.out);
    assert!(run.out.contains("\"os\""), "{}", run.out);
    let text = std::fs::read_to_string(dir.join("main.go")).unwrap();
    assert!(!text.contains("\"os\""), "{text}");
    assert!(text.contains("\"fmt\""), "{text}");

    // spec: organize-imports.AC-002
    let before = std::fs::metadata(dir.join("main.go")).unwrap().modified().unwrap();
    let again = imports(&dir, &["main.go"]).unwrap();
    assert!(again.ok, "{}", again.out);
    assert!(again.out.contains("main.go: already organized"), "{}", again.out);
    assert_eq!(std::fs::read_to_string(dir.join("main.go")).unwrap(), text);
    assert_eq!(std::fs::metadata(dir.join("main.go")).unwrap().modified().unwrap(), before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn go_json_lists_the_lines() {
    let dir = temp("gojson");
    write(&dir, "go.mod", GO_MOD);
    write(&dir, "main.go", GO_UNUSED);
    let out = Command::new(env!("CARGO_BIN_EXE_codeos")).args(["imports", "main.go", "--json", "--no-daemon"]).current_dir(&dir).output().unwrap();
    if String::from_utf8_lossy(&out.stderr).contains("is not installed") {
        return;
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["files"][0]["status"], "organized", "{v}");
    assert_eq!(v["files"][0]["removed"][0]["text"], "\t\"os\"", "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_file_without_the_action_is_reported_beside_the_organized_one() {
    // spec: organize-imports.AC-003
    let dir = temp("mixed");
    write(&dir, "go/go.mod", GO_MOD);
    write(&dir, "go/main.go", GO_UNUSED);
    write(&dir, "notes/readme.txt", "not code\n");
    let Some(run) = imports(&dir, &["go/main.go", "notes/readme.txt"]) else { return };
    assert!(run.ok, "one file was organized, so the command succeeds: {}", run.out);
    assert!(run.out.contains("go/main.go: organized"), "{}", run.out);
    assert!(run.out.contains("notes/readme.txt:"), "{}", run.out);
    assert!(!std::fs::read_to_string(dir.join("go/main.go")).unwrap().contains("\"os\""));

    // Every file failing is a failed command.
    let all = imports(&dir, &["notes/readme.txt"]).unwrap();
    assert!(!all.ok, "{}", all.out);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn typescript_unused_import_is_removed() {
    // spec: organize-imports.AC-006
    let dir = temp("ts");
    write(&dir, "package.json", "{ \"name\": \"t\", \"version\": \"1.0.0\" }\n");
    write(&dir, "tsconfig.json", "{ \"compilerOptions\": { \"target\": \"es2020\", \"module\": \"commonjs\", \"strict\": true } }\n");
    write(&dir, "util.ts", "export const one = 1;\nexport const two = 2;\n");
    write(&dir, "main.ts", "import { two, one } from \"./util\";\n\nconsole.log(one);\n");
    let Some(run) = imports(&dir, &["main.ts"]) else { return };
    assert!(run.ok, "{}", run.out);
    let text = std::fs::read_to_string(dir.join("main.ts")).unwrap();
    assert!(!text.contains("two"), "{text}\n{}", run.out);
    assert!(text.contains("one"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rust_is_reported_for_what_rust_analyzer_does() {
    // spec: organize-imports.AC-007
    let dir = temp("rust");
    write(&dir, "Cargo.toml", "[package]\nname = \"tidy\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
    let source = "use std::fmt;\nuse std::collections::HashMap;\n\npub fn one() -> u32 {\n    1\n}\n";
    write(&dir, "src/lib.rs", source);
    let Some(run) = imports(&dir, &["src/lib.rs"]) else { return };
    // rust-analyzer lists no source.organizeImports kind: the file is named, not rewritten.
    assert!(run.out.contains("src/lib.rs: rust-analyzer does not organize imports") || run.out.contains("src/lib.rs: organized") || run.out.contains("src/lib.rs: already organized"), "{}", run.out);
    let text = std::fs::read_to_string(dir.join("src/lib.rs")).unwrap();
    assert!(text.contains("pub fn one() -> u32"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_docs_list_the_command_and_the_tool() {
    // spec: organize-imports.AC-008
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let read = |file: &str| std::fs::read_to_string(root.join(file)).unwrap();
    for file in ["docs/agents.md", "docs/tutorial/11-ai-agent-cli-and-mcp.md", "README.md", "skills/codeos-code-intel/SKILL.md"] {
        assert!(read(file).contains("codeos imports"), "{file} does not name codeos imports");
    }
    for file in ["docs/agents.md", "docs/tutorial/11-ai-agent-cli-and-mcp.md"] {
        assert!(read(file).contains("organize_imports"), "{file} does not name organize_imports");
    }
}
