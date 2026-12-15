//! `codeos edit structural` and the MCP tool `structural_edit`, end to end on temp files: the
//! built binary reads a file, edits it and saves it (specs/headless-structural-edits.md).
//! The edits use the syntax tree, so no language server is needed.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// A fresh folder for one test.
fn dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("structural-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::canonicalize(&dir).unwrap()
}

/// Runs `codeos edit structural <args>` in `dir`: the exit code, stdout and stderr.
fn structural(dir: &PathBuf, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_codeos")).current_dir(dir).args(["edit", "structural"]).args(args).output().unwrap();
    (out.status.code().unwrap(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// Writes `before` to `file`, runs the action at `at` ("line:col"), and checks the file holds
/// `after` and the output names the lines changed.
fn edits(dir: &PathBuf, file: &str, before: &str, action: &str, at: &str, after: &str) {
    std::fs::write(dir.join(file), before).unwrap();
    let (code, out, err) = structural(dir, &[action, &format!("{file}:{at}")]);
    assert_eq!(code, 0, "{file} {action} {at}: {err}");
    assert_eq!(std::fs::read_to_string(dir.join(file)).unwrap(), after, "{file} {action} {at}\n{out}");
    assert!(out.starts_with(&format!("{file}:")), "{out}");
    assert!(out.contains("cursor "), "{out}");
}

// spec: headless-structural-edits.AC-001
#[test]
fn every_action_edits_a_rust_file() {
    let d = dir("rust");
    let f = "a.rs";
    let one = "fn main() {\n    total(width, height);\n    other();\n}\n";
    let split = "fn main() {\n    total(\n        width,\n        height,\n    );\n    other();\n}\n";
    edits(&d, f, one, "split-args", "2:12", split);
    edits(&d, f, split, "join-args", "3:10", one);
    edits(&d, f, one, "arg-right", "2:12", "fn main() {\n    total(height, width);\n    other();\n}\n");
    edits(&d, f, one, "arg-left", "2:19", "fn main() {\n    total(height, width);\n    other();\n}\n");
    edits(&d, f, one, "statement-down", "2:5", "fn main() {\n    other();\n    total(width, height);\n}\n");
    edits(&d, f, one, "statement-up", "3:5", "fn main() {\n    other();\n    total(width, height);\n}\n");
    let wrapped = "fn main() {\n    if ready {\n        a();\n        b();\n    }\n}\n";
    edits(&d, f, wrapped, "remove-surrounding", "3:9", "fn main() {\n    a();\n    b();\n}\n");
}

// spec: headless-structural-edits.AC-001
#[test]
fn every_action_edits_a_go_file() {
    let d = dir("go");
    let f = "a.go";
    let one = "package m\n\nfunc f() {\n\tg(1, 2)\n\th()\n}\n";
    let split = "package m\n\nfunc f() {\n\tg(\n\t\t1,\n\t\t2,\n\t)\n\th()\n}\n";
    edits(&d, f, one, "split-args", "4:4", split);
    edits(&d, f, split, "join-args", "5:3", one);
    edits(&d, f, one, "arg-right", "4:4", "package m\n\nfunc f() {\n\tg(2, 1)\n\th()\n}\n");
    edits(&d, f, one, "arg-left", "4:7", "package m\n\nfunc f() {\n\tg(2, 1)\n\th()\n}\n");
    edits(&d, f, one, "statement-down", "4:2", "package m\n\nfunc f() {\n\th()\n\tg(1, 2)\n}\n");
    edits(&d, f, one, "statement-up", "5:2", "package m\n\nfunc f() {\n\th()\n\tg(1, 2)\n}\n");
    let wrapped = "package m\n\nfunc f() {\n\tfor i := range v {\n\t\tuse(i)\n\t}\n}\n";
    edits(&d, f, wrapped, "remove-surrounding", "5:4", "package m\n\nfunc f() {\n\tuse(i)\n}\n");
}

// spec: headless-structural-edits.AC-001
#[test]
fn every_action_edits_a_java_file() {
    let d = dir("java");
    let f = "A.java";
    let one = "class A {\n    void f() {\n        g(1, 2);\n        h();\n    }\n}\n";
    let split = "class A {\n    void f() {\n        g(\n            1,\n            2\n        );\n        h();\n    }\n}\n";
    edits(&d, f, one, "split-args", "3:11", split);
    edits(&d, f, split, "join-args", "4:13", one);
    edits(&d, f, one, "arg-right", "3:11", "class A {\n    void f() {\n        g(2, 1);\n        h();\n    }\n}\n");
    edits(&d, f, one, "arg-left", "3:14", "class A {\n    void f() {\n        g(2, 1);\n        h();\n    }\n}\n");
    edits(&d, f, one, "statement-down", "3:9", "class A {\n    void f() {\n        h();\n        g(1, 2);\n    }\n}\n");
    edits(&d, f, one, "statement-up", "4:9", "class A {\n    void f() {\n        h();\n        g(1, 2);\n    }\n}\n");
    let wrapped = "class A {\n    void f() {\n        if (ready) {\n            g();\n        }\n    }\n}\n";
    edits(&d, f, wrapped, "remove-surrounding", "4:14", "class A {\n    void f() {\n        g();\n    }\n}\n");
}

// spec: headless-structural-edits.AC-001
#[test]
fn json_names_the_lines_and_the_cursor() {
    let d = dir("json");
    std::fs::write(d.join("a.rs"), "fn main() {\n    total(width, height);\n}\n").unwrap();
    let (code, out, _) = structural(&d, &["split-args", "a.rs:2:12", "--json"]);
    assert_eq!(code, 0);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!((v["ok"].clone(), v["action"].as_str(), v["path"].as_str()), (true.into(), Some("split-args"), Some("a.rs")));
    assert_eq!((v["first"].as_u64(), v["last"].as_u64()), (Some(2), Some(5)));
    assert_eq!((v["cursor"]["line"].as_u64(), v["cursor"]["column"].as_u64()), (Some(3), Some(10)));
    assert_eq!(v["lines"][1], "        width,");
}

// spec: headless-structural-edits.AC-002
#[test]
fn surround_wraps_lines_and_remove_surrounding_gives_them_back() {
    let d = dir("surround");
    let rust = "fn f() {\n    a();\n    b();\n}\n";
    std::fs::write(d.join("a.rs"), rust).unwrap();
    let (code, out, err) = structural(&d, &["surround", "a.rs:2:5", "--with", "if", "--to-line", "3"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(std::fs::read_to_string(d.join("a.rs")).unwrap(), "fn f() {\n    if condition {\n        a();\n        b();\n    }\n}\n");
    assert!(out.starts_with("a.rs:2-5  Surround With if\n"), "{out}");
    // The cursor is on the first placeholder, `condition`.
    assert!(out.ends_with("cursor 2:8\n"), "{out}");
    let (code, _, err) = structural(&d, &["remove-surrounding", "a.rs:4:9"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(std::fs::read_to_string(d.join("a.rs")).unwrap(), rust);

    // One line, a template with a longer name, and Go and Java.
    let go = "package m\n\nfunc f() {\n\tuse(v)\n}\n";
    std::fs::write(d.join("a.go"), go).unwrap();
    let (code, _, err) = structural(&d, &["surround", "a.go:4:2", "--with", "for range"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(std::fs::read_to_string(d.join("a.go")).unwrap(), "package m\n\nfunc f() {\n\tfor _, item := range items {\n\t\tuse(v)\n\t}\n}\n");
    let java = "class A {\n    void f() {\n        g();\n    }\n}\n";
    std::fs::write(d.join("A.java"), java).unwrap();
    let (code, _, err) = structural(&d, &["surround", "A.java:3:9", "--with", "try"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        std::fs::read_to_string(d.join("A.java")).unwrap(),
        "class A {\n    void f() {\n        try {\n            g();\n        } catch (Exception e) {\n            \n        }\n    }\n}\n"
    );
    // A block, and the same lines back with remove-surrounding.
    std::fs::write(d.join("a.rs"), rust).unwrap();
    let (code, _, err) = structural(&d, &["surround", "a.rs:2:5", "--with", "block"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(std::fs::read_to_string(d.join("a.rs")).unwrap(), "fn f() {\n    {\n        a();\n    }\n    b();\n}\n");
}

// spec: headless-structural-edits.AC-003
#[test]
fn list_names_the_actions_that_apply() {
    let d = dir("list");
    std::fs::write(d.join("a.rs"), "fn main() {\n    total(width, height);\n    other();\n}\n").unwrap();
    let (code, out, _) = structural(&d, &["list", "a.rs:2:12"]);
    assert_eq!(code, 0);
    let names: Vec<&str> = out.lines().map(|l| l.split_whitespace().next().unwrap()).collect();
    assert_eq!(names, ["split-args", "arg-right", "statement-down", "surround"], "{out}");
    assert!(out.contains("Put Arguments on Separate Lines") && out.contains("if, if let, for, while, loop, block"), "{out}");
    let (_, out, _) = structural(&d, &["list", "a.rs:2:12", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["actions"][0], serde_json::json!({ "name": "split-args", "title": "Put Arguments on Separate Lines" }));
}

// spec: headless-structural-edits.AC-004
#[test]
fn an_action_that_does_not_apply_fails_and_changes_nothing() {
    let d = dir("errors");
    let split = "fn main() {\n    total(\n        width,\n        height,\n    );\n}\n";
    std::fs::write(d.join("a.rs"), split).unwrap();
    let fails = |args: &[&str], why: &str| {
        let (code, out, err) = structural(&d, args);
        assert_eq!(code, 1, "{args:?}: {out}{err}");
        assert!(err.starts_with("codeos edit structural: ") && err.contains(why), "{args:?}: {err}");
    };
    fails(&["split-args", "a.rs:3:10"], "The arguments are on separate lines already");
    fails(&["statement-up", "a.rs:2:5"], "No statement on that side to swap with");
    fails(&["remove-surrounding", "a.rs:3:10"], "Nothing to remove around the cursor");
    fails(&["surround", "a.rs:2:5"], "surround needs --with: if, if let, for, while, loop, block");
    fails(&["surround", "a.rs:2:5", "--with", "foreach"], "unknown template \"foreach\"");
    fails(&["surround", "a.rs:2:5", "--with", "if", "--to-line", "1"], "--to-line 1");
    fails(&["jump", "a.rs:2:5"], "unknown action \"jump\"");
    fails(&["split-args", "a.rs:99:1"], "line 99 is outside the file");
    fails(&["split-args", "a.rs"], "is not <file>:<line>:<column>");
    // A command line with no position is a usage error: exit 2.
    let (code, _, err) = structural(&d, &["split-args"]);
    assert_eq!(code, 2);
    assert!(err.contains("give an action and <file>:<line>:<column>"), "{err}");
    fails(&["split-args", "missing.rs:1:1"], "missing.rs");
    // A language with no structural edits, and a file that is not source.
    std::fs::write(d.join("a.py"), "f(1, 2)\n").unwrap();
    fails(&["split-args", "a.py:1:3"], "No structural edits for this language");
    std::fs::write(d.join("notes.txt"), "f(1, 2)\n").unwrap();
    fails(&["split-args", "notes.txt:1:3"], "No structural edits for this language");
    // The failures wrote nothing.
    assert_eq!(std::fs::read_to_string(d.join("a.rs")).unwrap(), split);
    assert_eq!(std::fs::read_to_string(d.join("a.py")).unwrap(), "f(1, 2)\n");
    // With --json the error is in the output.
    let (code, out, _) = structural(&d, &["split-args", "a.rs:3:10", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!((code, v["ok"].clone()), (1, false.into()));
}

/// A `codeos mcp` process: one JSON-RPC line in, one line out.
struct Mcp {
    child: std::process::Child,
    lines: std::io::Lines<std::io::BufReader<std::process::ChildStdout>>,
    next: u64,
}

impl Mcp {
    fn start(dir: &PathBuf) -> Mcp {
        let mut child = Command::new(env!("CARGO_BIN_EXE_codeos")).current_dir(dir).arg("mcp").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let lines = std::io::BufRead::lines(std::io::BufReader::new(child.stdout.take().unwrap()));
        Mcp { child, lines, next: 1 }
    }

    fn ask(&mut self, method: &str, params: serde_json::Value) -> serde_json::Value {
        let msg = serde_json::json!({ "jsonrpc": "2.0", "id": self.next, "method": method, "params": params });
        self.next += 1;
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        serde_json::from_str(&self.lines.next().unwrap().unwrap()).unwrap()
    }

    fn call(&mut self, args: serde_json::Value) -> (bool, String) {
        let reply = self.ask("tools/call", serde_json::json!({ "name": "structural_edit", "arguments": args }));
        (reply["result"]["isError"] == true, reply["result"]["content"][0]["text"].as_str().unwrap().to_string())
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

// spec: headless-structural-edits.AC-006
#[test]
fn the_mcp_server_lists_structural_edit() {
    let d = dir("mcp-list");
    let mut mcp = Mcp::start(&d);
    let reply = mcp.ask("tools/list", serde_json::json!({}));
    let tool = reply["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == "structural_edit").expect("structural_edit is a tool");
    let required: Vec<&str> = tool["inputSchema"]["required"].as_array().unwrap().iter().map(|r| r.as_str().unwrap()).collect();
    assert_eq!(required, ["file", "line", "column", "action"]);
    for property in ["with", "end_line"] {
        assert!(tool["inputSchema"]["properties"].get(property).is_some(), "{property}");
    }
}

// spec: headless-structural-edits.AC-007
#[test]
fn the_mcp_tool_edits_the_file_and_a_failure_is_a_tool_error() {
    let d = dir("mcp-call");
    let one = "fn main() {\n    total(width, height);\n}\n";
    std::fs::write(d.join("a.rs"), one).unwrap();
    let mut mcp = Mcp::start(&d);
    let (error, text) = mcp.call(serde_json::json!({ "file": "a.rs", "line": 2, "column": 12, "action": "split-args" }));
    assert!(!error, "{text}");
    assert!(text.starts_with("a.rs:2-5  Put Arguments on Separate Lines\n"), "{text}");
    assert_eq!(std::fs::read_to_string(d.join("a.rs")).unwrap(), "fn main() {\n    total(\n        width,\n        height,\n    );\n}\n");
    let (error, _) = mcp.call(serde_json::json!({ "file": "a.rs", "line": 3, "column": 10, "action": "join-args" }));
    assert!(!error);
    assert_eq!(std::fs::read_to_string(d.join("a.rs")).unwrap(), one);
    // Surround and list through the tool.
    let (error, text) = mcp.call(serde_json::json!({ "file": "a.rs", "line": 2, "column": 5, "action": "surround", "with": "while" }));
    assert!(!error, "{text}");
    assert_eq!(std::fs::read_to_string(d.join("a.rs")).unwrap(), "fn main() {\n    while condition {\n        total(width, height);\n    }\n}\n");
    let (error, text) = mcp.call(serde_json::json!({ "file": "a.rs", "line": 3, "column": 10, "action": "list" }));
    assert!(!error && text.contains("remove-surrounding"), "{text}");
    // Not applicable, and a missing argument: errors, file unchanged.
    let before = std::fs::read_to_string(d.join("a.rs")).unwrap();
    let (error, text) = mcp.call(serde_json::json!({ "file": "a.rs", "line": 3, "column": 10, "action": "join-args" }));
    assert!(error && text.contains("No list of arguments"), "{text}");
    let (error, text) = mcp.call(serde_json::json!({ "file": "a.rs", "line": 3, "column": 10 }));
    assert!(error && text.contains("action is required"), "{text}");
    assert_eq!(std::fs::read_to_string(d.join("a.rs")).unwrap(), before);
}

// spec: headless-structural-edits.AC-008
#[test]
fn the_docs_list_it() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for file in ["docs/agents.md", "docs/tutorial/11-ai-agent-cli-and-mcp.md", "README.md", "skills/codeos-code-intel/SKILL.md"] {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        assert!(text.contains("edit structural"), "{file} names edit structural");
        assert!(text.contains("structural_edit"), "{file} names structural_edit");
    }
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    assert!(main.contains("codeos edit structural"), "codeos --help names it");
}
