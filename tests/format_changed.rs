//! `codeos format` (specs/format-changed.md). The whole-file tests use rustfmt. The
//! `--changed` tests that format need a language server that range formats, and neither gopls
//! nor rust-analyzer offers it (rust-analyzer only with a nightly rustfmt and a setting), so
//! they run against a small stand-in server written in Python that collapses runs of spaces
//! on the lines of the range and logs each request. The tests with the real gopls and
//! rust-analyzer check that `--changed` says they cannot format ranges and changes nothing;
//! each passes with a note where its tool is not installed.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A stand-in language server: full-text sync, `documentRangeFormattingProvider`, and a range
/// format that collapses runs of whitespace after a non-space character on each line of the
/// range. Each request is appended to the file named by STUB_LOG as `method first last`
/// (0-based first line, exclusive last line).
const STUB: &str = r#"
import sys, json, re, os
docs = {}
def read():
    n = None
    while True:
        h = sys.stdin.buffer.readline()
        if not h:
            return None
        if not h.strip():
            break
        if h.lower().startswith(b"content-length:"):
            n = int(h.split(b":")[1])
    return json.loads(sys.stdin.buffer.read(n))
def send(m):
    b = json.dumps(m).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(b) + b)
    sys.stdout.buffer.flush()
while True:
    m = read()
    if m is None:
        break
    method, id_, p = m.get("method"), m.get("id"), m.get("params", {})
    if method == "textDocument/didOpen":
        docs[p["textDocument"]["uri"]] = p["textDocument"]["text"]
    elif method == "textDocument/didChange":
        docs[p["textDocument"]["uri"]] = p["contentChanges"][-1]["text"]
    if id_ is None:
        if method == "exit":
            break
        continue
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": id_, "result": {"capabilities": {"textDocumentSync": 1, "documentRangeFormattingProvider": True}}})
    elif method == "textDocument/rangeFormatting":
        a, b = p["range"]["start"], p["range"]["end"]
        last = b["line"] if b["character"] == 0 else b["line"] + 1
        with open(os.environ["STUB_LOG"], "a") as f:
            f.write("%s %d %d\n" % (method, a["line"], last))
        lines = docs[p["textDocument"]["uri"]].splitlines(keepends=True)
        edits = []
        for i in range(a["line"], min(last, len(lines))):
            body = lines[i].rstrip("\r\n")
            new = re.sub(r"(?<=\S)[ \t]+", " ", body.rstrip())
            if new != body:
                edits.append({"range": {"start": {"line": i, "character": 0}, "end": {"line": i, "character": len(body)}}, "newText": new})
        send({"jsonrpc": "2.0", "id": id_, "result": edits})
    else:
        send({"jsonrpc": "2.0", "id": id_, "result": None})
"#;

/// A temporary git repository with its own empty codeos config.
struct Repo {
    dir: PathBuf,
    config: PathBuf,
    log: PathBuf,
}

impl Repo {
    fn new(name: &str) -> Repo {
        let dir = std::env::temp_dir().join(format!("codeos-format-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let config = dir.join(".config");
        std::fs::create_dir_all(config.join("codeos")).unwrap();
        let repo = Repo { log: dir.join(".stub.log"), dir, config };
        repo.git(&["init", "-q"]);
        repo.write(".gitignore", ".config/\n.stub.log\nstub.py\n");
        repo.write("Cargo.toml", "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
        repo
    }

    /// Makes `rust` served by the stand-in range formatting server.
    fn with_stub(self) -> Repo {
        self.write("stub.py", STUB);
        let stub = self.dir.join("stub.py");
        std::fs::write(self.config.join("codeos/config.toml"), format!("[lsp.rust]\ncommand = [\"python3\", \"{}\"]\n", stub.display())).unwrap();
        self
    }

    fn write(&self, file: &str, text: &str) {
        std::fs::write(self.dir.join(file), text).unwrap();
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.dir.join(file)).unwrap()
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&self.dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn commit(&self, message: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn format(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_codeos"))
            .arg("format")
            .args(args)
            .arg("--no-daemon")
            .current_dir(&self.dir)
            .env("XDG_CONFIG_HOME", &self.config)
            .env("STUB_LOG", &self.log)
            .output()
            .unwrap()
    }

    /// The stand-in server's requests so far: (first, last) 0-based lines.
    fn requests(&self) -> Vec<(usize, usize)> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(|l| {
                let f: Vec<&str> = l.split(' ').collect();
                assert_eq!(f[0], "textDocument/rangeFormatting");
                (f[1].parse().unwrap(), f[2].parse().unwrap())
            })
            .collect()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn have(tool: &str) -> bool {
    Command::new(tool).arg("--version").output().is_ok_and(|o| o.status.success())
}

fn python() -> bool {
    have("python3")
}

const BAD: &str = "pub fn   committed( ) -> u32 {  1  }\npub fn fine() -> u32 { 2 }\n";

#[test]
fn a_whole_file_is_formatted_and_its_changed_lines_named() {
    // spec: format-changed.AC-001
    if !have("rustfmt") {
        eprintln!("skipped: rustfmt is not installed");
        return;
    }
    let repo = Repo::new("whole");
    repo.write("src/lib.rs", "pub fn   add(a:u32,b:u32)->u32{a+b}\n");
    let out = repo.format(&["src/lib.rs"]);
    assert!(out.status.success(), "{}{}", stdout(&out), String::from_utf8_lossy(&out.stderr));
    assert_eq!(stdout(&out), "src/lib.rs  formatted lines 1-3\n");
    assert_eq!(repo.read("src/lib.rs"), "pub fn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n");
}

#[test]
fn a_formatted_file_is_left_byte_for_byte() {
    // spec: format-changed.AC-002
    if !have("rustfmt") {
        eprintln!("skipped: rustfmt is not installed");
        return;
    }
    let repo = Repo::new("already");
    let text = "pub fn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n";
    repo.write("src/lib.rs", text);
    let out = repo.format(&["src/lib.rs"]);
    assert!(out.status.success());
    assert_eq!(stdout(&out), "src/lib.rs  already formatted\n");
    assert_eq!(repo.read("src/lib.rs"), text);
}

#[test]
fn changed_formats_the_new_line_and_not_the_committed_one() {
    // spec: format-changed.AC-003
    if !python() {
        eprintln!("skipped: python3 is not installed");
        return;
    }
    let repo = Repo::new("one").with_stub();
    repo.write("src/lib.rs", BAD);
    repo.commit("a badly formatted line");
    repo.write("src/lib.rs", &format!("{BAD}pub fn   added( ) -> u32 {{  3  }}\n"));
    let out = repo.format(&["src/lib.rs", "--changed"]);
    assert!(out.status.success(), "{}{}", stdout(&out), String::from_utf8_lossy(&out.stderr));
    assert_eq!(stdout(&out), "src/lib.rs  formatted lines 3\n");
    assert_eq!(repo.read("src/lib.rs"), format!("{BAD}pub fn added( ) -> u32 {{ 3 }}\n"));
    assert_eq!(repo.requests(), vec![(2, 3)]);
}

#[test]
fn each_changed_range_is_asked_on_its_own_and_the_lines_between_stay() {
    // spec: format-changed.AC-004
    if !python() {
        eprintln!("skipped: python3 is not installed");
        return;
    }
    let repo = Repo::new("two").with_stub();
    let before = "fn  a() {  1  }\nfn  b() {  2  }\nfn  c() {  3  }\nfn  d() {  4  }\nfn  e() {  5  }\n";
    repo.write("src/lib.rs", before);
    repo.commit("five badly formatted lines");
    repo.write("src/lib.rs", &before.replace("1  }", "10  }").replace("5  }", "50  }"));
    let out = repo.format(&["src/lib.rs", "--changed"]);
    assert!(out.status.success(), "{}{}", stdout(&out), String::from_utf8_lossy(&out.stderr));
    assert_eq!(stdout(&out), "src/lib.rs  formatted lines 1, 5\n");
    assert_eq!(repo.read("src/lib.rs"), "fn a() { 10 }\nfn  b() {  2  }\nfn  c() {  3  }\nfn  d() {  4  }\nfn e() { 50 }\n");
    // One request per range, the last range first.
    assert_eq!(repo.requests(), vec![(4, 5), (0, 1)]);
}

#[test]
fn a_file_git_does_not_track_is_one_whole_range() {
    // spec: format-changed.AC-005
    if !python() {
        eprintln!("skipped: python3 is not installed");
        return;
    }
    let repo = Repo::new("untracked").with_stub();
    repo.write("src/lib.rs", "pub fn   a( ) {}\n");
    repo.commit("a file");
    repo.write("src/new.rs", "pub fn   x( ) {}\npub fn   y( ) {}\n");
    let out = repo.format(&["src/new.rs", "--changed"]);
    assert!(out.status.success(), "{}{}", stdout(&out), String::from_utf8_lossy(&out.stderr));
    assert_eq!(repo.read("src/new.rs"), "pub fn x( ) {}\npub fn y( ) {}\n");
    assert_eq!(repo.requests(), vec![(0, 2)]);
}

#[test]
fn base_adds_the_lines_committed_since_it() {
    // spec: format-changed.AC-006
    if !python() {
        eprintln!("skipped: python3 is not installed");
        return;
    }
    let repo = Repo::new("base").with_stub();
    repo.write("src/lib.rs", "pub fn fine() -> u32 { 2 }\n");
    let base = repo.commit("the base");
    repo.write("src/lib.rs", "pub fn fine() -> u32 { 2 }\npub fn   later( ) -> u32 {  4  }\n");
    repo.commit("a badly formatted line after the base");
    // Committed, so not changed against HEAD.
    let out = repo.format(&["src/lib.rs", "--changed"]);
    assert_eq!(stdout(&out), "src/lib.rs  no changed lines\n");
    assert_eq!(repo.read("src/lib.rs"), "pub fn fine() -> u32 { 2 }\npub fn   later( ) -> u32 {  4  }\n");
    let out = repo.format(&["src/lib.rs", "--changed", "--base", &base]);
    assert!(out.status.success(), "{}{}", stdout(&out), String::from_utf8_lossy(&out.stderr));
    assert_eq!(stdout(&out), "src/lib.rs  formatted lines 2\n");
    assert_eq!(repo.read("src/lib.rs"), "pub fn fine() -> u32 { 2 }\npub fn later( ) -> u32 { 4 }\n");
}

#[test]
fn a_file_with_no_change_sends_no_request() {
    // spec: format-changed.AC-007
    if !python() {
        eprintln!("skipped: python3 is not installed");
        return;
    }
    let repo = Repo::new("none").with_stub();
    repo.write("src/lib.rs", BAD);
    repo.commit("a badly formatted line");
    let out = repo.format(&["src/lib.rs", "--changed"]);
    assert!(out.status.success());
    assert_eq!(stdout(&out), "src/lib.rs  no changed lines\n");
    assert_eq!(repo.read("src/lib.rs"), BAD);
    assert!(repo.requests().is_empty());
}

#[test]
fn gopls_does_not_format_ranges_and_the_file_stays() {
    // spec: format-changed.AC-008
    let repo = Repo::new("go");
    repo.write("go.mod", "module example.com/fixture\n\ngo 1.21\n");
    let text = "package fixture\n\nfunc   Old( ) {}\n";
    repo.write("fixture.go", text);
    repo.commit("a Go file");
    let changed = format!("{text}\nfunc   New( ) {{}}\n");
    repo.write("fixture.go", &changed);
    let out = repo.format(&["fixture.go", "--changed"]);
    if stdout(&out).contains("is not installed") {
        eprintln!("skipped: {}", stdout(&out));
        return;
    }
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    assert!(stdout(&out).contains("does not format ranges"), "{}", stdout(&out));
    assert_eq!(repo.read("fixture.go"), changed);
}

#[test]
fn rust_analyzer_does_not_format_ranges_and_the_file_stays() {
    // spec: format-changed.AC-009
    let repo = Repo::new("ra");
    repo.write("src/lib.rs", BAD);
    repo.commit("a Rust file");
    let changed = format!("{BAD}pub fn   added( ) -> u32 {{  3  }}\n");
    repo.write("src/lib.rs", &changed);
    let out = repo.format(&["src/lib.rs", "--changed"]);
    if stdout(&out).contains("is not installed") {
        eprintln!("skipped: {}", stdout(&out));
        return;
    }
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    assert!(stdout(&out).contains("does not format ranges"), "{}", stdout(&out));
    assert_eq!(repo.read("src/lib.rs"), changed);
}

#[test]
fn json_lists_every_file_and_a_failure_exits_with_1() {
    // spec: format-changed.AC-010
    if !have("rustfmt") {
        eprintln!("skipped: rustfmt is not installed");
        return;
    }
    let repo = Repo::new("json");
    repo.write("src/lib.rs", "pub fn   add(a:u32,b:u32)->u32{a+b}\n");
    let out = repo.format(&["src/lib.rs", "src/missing.rs", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["ok"], false);
    assert_eq!(v["files"][0]["path"], "src/lib.rs");
    assert_eq!(v["files"][0]["status"], "formatted");
    assert_eq!(v["files"][0]["formatted"], serde_json::json!([[1, 3]]));
    assert_eq!(v["files"][1]["status"], "failed");
    assert!(v["files"][1]["error"].as_str().unwrap().contains("missing.rs"));
}

#[test]
fn the_docs_list_the_command_and_the_tool() {
    // spec: format-changed.AC-012
    let read = |f: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(f)).unwrap();
    for f in ["docs/agents.md", "docs/tutorial/11-ai-agent-cli-and-mcp.md", "README.md", "skills/codeos-code-intel/SKILL.md"] {
        let text = read(f);
        assert!(text.contains("codeos format"), "{f} does not list codeos format");
        assert!(text.contains("`format`"), "{f} does not list the format tool");
    }
}
