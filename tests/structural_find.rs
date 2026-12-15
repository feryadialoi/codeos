//! `codeos find` and `codeos syntax` end to end, on a temp folder (specs/structural-find.md).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn project() -> PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!("codeos-sfind-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&dir);
    for (name, text) in [
        (".gitignore", "skip/\n"),
        ("src/a.rs", "fn a() {\n    x.unwrap();\n    y.unwrap_or(1);\n}\n"),
        ("skip/b.rs", "fn b() {\n    z.unwrap();\n}\n"),
        ("c.go", "package c\n\nfunc c() error {\n\tif err != nil {\n\t\treturn err\n\t}\n\treturn nil\n}\n"),
        ("d.ts", "console.log(\"hi\", 1);\nconsole.error(\"e\");\n"),
    ] {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

fn codeos(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_codeos")).args(args).current_dir(dir).output().unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn a_match_prints_its_place_its_line_and_what_each_metavariable_matched() {
    // spec: structural-find.AC-006
    let dir = project();
    let o = codeos(&dir, &["find", "src", "$A.unwrap()"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let text = out(&o);
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("src/a.rs:2:5  x.unwrap();"));
    assert_eq!(lines.next(), Some("    $A = x"));
    assert!(lines.next().unwrap().starts_with("1 match in 1 of 1 Rust files"), "{text}");
    let none = codeos(&dir, &["find", "src", "$A.expect($B)"]);
    assert_eq!(none.status.code(), Some(1));
    assert!(out(&none).starts_with("no matches in 0 of 1 Rust files"), "{}", out(&none));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn json_has_the_place_the_captures_and_the_counts() {
    // spec: structural-find.AC-007
    let dir = project();
    let o = codeos(&dir, &["find", "src", "$A.unwrap()", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let m = &v["matches"][0];
    assert_eq!((m["path"].as_str(), m["line"].as_u64(), m["column"].as_u64()), (Some("src/a.rs"), Some(2), Some(5)));
    assert_eq!(m["captures"]["A"], "x");
    assert_eq!((v["matches_found"].as_u64(), v["files_searched"].as_u64()), (Some(1), Some(1)));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn folders_honor_gitignore_and_each_language_has_its_own_files() {
    // spec: structural-find.AC-008
    let dir = project();
    let rust = out(&codeos(&dir, &["find", ".", "$A.unwrap()", "--lang", "rust"]));
    assert!(rust.starts_with("src/a.rs:2:5"), "{rust}");
    assert!(!rust.contains("skip/"), "{rust}");
    assert!(rust.contains("1 match in 1 of 1 Rust files"), "{rust}");
    let ts = out(&codeos(&dir, &["find", ".", "console.log($$$ARGS)", "--lang", "ts"]));
    assert!(ts.starts_with("d.ts:1:1  console.log(\"hi\", 1);"), "{ts}");
    assert!(ts.contains("    $ARGS = \"hi\", 1"), "{ts}");
    let go = out(&codeos(&dir, &["find", ".", "if err != nil { return $ERR }", "--lang", "go"]));
    assert!(go.starts_with("c.go:4:2  if err != nil {"), "{go}");
    assert!(go.contains("    $ERR = err"), "{go}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn an_unclear_language_asks_for_lang_and_one_named_file_needs_none() {
    // spec: structural-find.AC-009
    let dir = project();
    let o = codeos(&dir, &["find", ".", "$A.unwrap()"]);
    assert_eq!(o.status.code(), Some(2));
    let e = err(&o);
    assert!(e.contains("--lang") && e.contains("Go") && e.contains("Rust") && e.contains("TypeScript"), "{e}");
    let one = codeos(&dir, &["find", "c.go", "if err != nil { return $ERR }"]);
    assert_eq!(one.status.code(), Some(0), "{}", err(&one));
    let alone = codeos(&dir, &["find", "src", "$A.unwrap()"]);
    assert_eq!(alone.status.code(), Some(0), "a folder with one language needs no --lang");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_query_needs_a_capture_and_a_pattern_that_does_not_parse_is_refused() {
    // spec: structural-find.AC-005
    // spec: structural-find.AC-010
    let dir = project();
    let q = codeos(&dir, &["find", "src", "(call_expression function: (field_expression field: (field_identifier) @m) (#eq? @m \"unwrap\"))"]);
    assert_eq!(q.status.code(), Some(0), "{}", err(&q));
    assert!(out(&q).starts_with("src/a.rs:2:7  x.unwrap();"), "{}", out(&q));
    let none = codeos(&dir, &["find", "src", "(call_expression)"]);
    assert_eq!(none.status.code(), Some(2));
    assert!(err(&none).contains("no @capture"), "{}", err(&none));
    for pattern in ["$X", "foo(", "a(); b();"] {
        let o = codeos(&dir, &["find", "src", pattern]);
        assert_eq!(o.status.code(), Some(2), "{pattern}");
        assert!(err(&o).contains("the pattern") || err(&o).contains("metavariable"), "{pattern}: {}", err(&o));
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn syntax_lists_the_nodes_around_a_position() {
    // spec: structural-find.AC-011
    let dir = project();
    let o = codeos(&dir, &["syntax", "src/a.rs:2:5"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let text = out(&o);
    let kinds: Vec<&str> = text.lines().map(|l| l.split_whitespace().next().unwrap()).collect();
    assert_eq!(kinds, ["identifier", "field_expression", "call_expression", "expression_statement", "block", "function_item", "source_file"], "{text}");
    assert!(text.lines().next().unwrap().ends_with("x"), "{text}");
    let j: serde_json::Value = serde_json::from_slice(&codeos(&dir, &["syntax", "src/a.rs:2:5", "--json"]).stdout).unwrap();
    assert_eq!(j[0]["kind"], "identifier");
    assert_eq!(j[4]["kind"], "block");
    assert_eq!((j[4]["line"].as_u64(), j[4]["end_line"].as_u64()), (Some(1), Some(4)));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn the_docs_name_the_commands_and_tools() {
    // spec: structural-find.AC-013
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for file in ["README.md", "docs/agents.md", "docs/tutorial/11-ai-agent-cli-and-mcp.md", "skills/codeos-code-intel/SKILL.md"] {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        assert!(text.contains("codeos find") && text.contains("codeos syntax"), "{file} does not name codeos find and codeos syntax");
    }
    let help = Command::new(env!("CARGO_BIN_EXE_codeos")).arg("--help").output().unwrap();
    let help = String::from_utf8_lossy(&help.stdout).into_owned();
    assert!(help.contains("codeos find") && help.contains("codeos syntax"), "{help}");
}
