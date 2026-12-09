//! Debug Adapter Protocol client: starts a debugger (lldb-dap, dlv, debugpy) and talks to
//! it with the same Content-Length framed JSON as language servers, over stdio or TCP.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;

use serde_json::{Value, json};

use crate::syntax::Language;

pub struct Adapter {
    pub name: &'static str,
    pub languages: &'static [Language],
    /// How to install it, shown when it is missing.
    pub install: &'static str,
}

pub const ADAPTERS: &[Adapter] = &[
    Adapter {
        name: "lldb-dap",
        languages: &[Language::Rust, Language::C, Language::Cpp, Language::Swift],
        install: "xcode-select --install (macOS) or install LLVM's lldb-dap",
    },
    Adapter { name: "dlv", languages: &[Language::Go], install: "go install github.com/go-delve/delve/cmd/dlv@latest" },
    Adapter { name: "debugpy", languages: &[Language::Python], install: "python3 -m pip install --user debugpy" },
    Adapter {
        name: "robotcode",
        languages: &[Language::Robot],
        install: "uv tool install --force 'robotcode[languageserver,debugger,runner]'",
    },
];

pub fn adapter_for(language: Language) -> Option<&'static Adapter> {
    ADAPTERS.iter().find(|a| a.languages.contains(&language))
}

/// The adapter's command line, if it is installed. `tcp` is true when it serves DAP on a
/// port it prints instead of on stdio.
pub fn command(adapter: &Adapter, root: &std::path::Path) -> Option<(Vec<String>, bool)> {
    match adapter.name {
        "lldb-dap" => {
            let path = crate::lsp::which("lldb-dap").or_else(|| {
                let out = Command::new("xcrun").args(["-f", "lldb-dap"]).output().ok()?;
                let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
                (out.status.success() && !p.is_empty()).then(|| PathBuf::from(p))
            })?;
            Some((vec![path.to_string_lossy().into()], false))
        }
        "dlv" => {
            let path = crate::lsp::which("dlv")?;
            Some((vec![path.to_string_lossy().into(), "dap".into(), "--listen=127.0.0.1:0".into()], true))
        }
        "debugpy" => {
            // The project's interpreter when it has debugpy, else the system python3.
            let env = crate::python::project_env(root);
            let has = |python: &std::path::Path| Command::new(python).args(["-c", "import debugpy"]).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
            let python = if env.python.is_file() && has(&env.python) {
                env.python.to_string_lossy().into_owned()
            } else if has(std::path::Path::new("python3")) {
                "python3".to_string()
            } else {
                return None;
            };
            Some((vec![python, "-m".into(), "debugpy.adapter".into()], false))
        }
        "robotcode" => {
            // RobotCode's debug launcher; installed without its debugger extra it has none.
            let path = crate::lsp::which("robotcode")?;
            let has = Command::new(&path).args(["debug-launch", "--help"]).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
            has.then(|| (vec![path.to_string_lossy().into_owned(), "debug-launch".into(), "--stdio".into()], false))
        }
        _ => None,
    }
}

/// How to install an adapter that `command` did not find: for debugpy, into the project's
/// own environment.
/// Why breakpoints cannot be placed in a Rust project whose Cargo.toml builds without debug
/// information (`debug = false`, `0` or `"none"` in [profile.dev], not turned back on in
/// [profile.test]): the debugger has no lines to stop at. None when debug info is built.
pub fn rust_debug_info_off(root: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(root.join("Cargo.toml")).ok()?;
    let doc: toml::Table = text.parse().ok()?;
    let debug = |profile: &str| doc.get("profile")?.get(profile)?.get("debug").cloned();
    let off = |v: &toml::Value| matches!(v, toml::Value::Boolean(false)) || v.as_integer() == Some(0) || v.as_str() == Some("none");
    let setting = debug("test").or_else(|| debug("dev"))?;
    off(&setting).then(|| {
        "Cargo.toml builds without debug info ([profile.dev] debug = false), so breakpoints cannot be placed: set debug = true, or \"line-tables-only\" to stop on lines".to_string()
    })
}

pub fn install_hint(adapter: &Adapter, root: &std::path::Path) -> String {
    if adapter.name == "debugpy" {
        crate::python::project_env(root).install_hint("debugpy")
    } else {
        adapter.install.to_string()
    }
}

/// What a session sends to the main loop.
pub enum Event {
    /// A line from the build or the program.
    Output(String),
    /// The build finished: the program to debug, or why it failed.
    Built(Result<PathBuf, String>),
    Message(Value),
    /// The adapter went away.
    Closed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Request {
    Initialize,
    Launch,
    SetBreakpoints,
    ConfigurationDone,
    StackTrace,
    Scopes,
    Variables,
    Other,
}

pub struct Client {
    child: Child,
    writer: Box<dyn Write + Send>,
    seq: i64,
    pub pending: HashMap<i64, Request>,
}

impl Client {
    /// Starts the adapter in `root`, the project of what it runs: dlv builds the program in its
    /// own folder, so started elsewhere (an agent's MCP server in another repo) the build fails.
    pub fn start(argv: &[String], tcp: bool, root: &std::path::Path, tx: Sender<Event>) -> Result<Client, String> {
        let mut child = Command::new(&argv[0])
            .args(&argv[1..])
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("{}: {e}", argv[0]))?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let (reader, writer): (Box<dyn BufRead + Send>, Box<dyn Write + Send>) = if tcp {
            // dlv prints "DAP server listening at: 127.0.0.1:PORT".
            let mut out = BufReader::new(stdout);
            let mut line = String::new();
            let addr = loop {
                line.clear();
                if out.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
                    return Err(format!("{} exited before listening", argv[0]));
                }
                if let Some(at) = line.find("listening at:") {
                    break line[at + "listening at:".len()..].trim().to_string();
                }
            };
            // The rest of its output is the program's.
            let out_tx = tx.clone();
            std::thread::spawn(move || {
                for line in out.lines().map_while(Result::ok) {
                    let _ = out_tx.send(Event::Output(line));
                }
            });
            let stream = TcpStream::connect(&addr).map_err(|e| format!("{addr}: {e}"))?;
            let w = stream.try_clone().map_err(|e| e.to_string())?;
            (Box::new(BufReader::new(stream)), Box::new(w))
        } else {
            let stdin = child.stdin.take().ok_or("no stdin")?;
            (Box::new(BufReader::new(stdout)), Box::new(stdin))
        };
        std::thread::spawn(move || {
            let mut reader = reader;
            while let Some(message) = crate::lsp::read_message(&mut reader) {
                if tx.send(Event::Message(message)).is_err() {
                    return;
                }
            }
            let _ = tx.send(Event::Closed);
        });
        Ok(Client { child, writer, seq: 0, pending: HashMap::new() })
    }

    /// Sends a request and returns its seq, for a caller that waits for the answer itself.
    pub fn send(&mut self, command: &str, arguments: Value) -> i64 {
        self.request(command, arguments, Request::Other);
        self.seq
    }

    pub fn request(&mut self, command: &str, arguments: Value, kind: Request) {
        self.seq += 1;
        self.pending.insert(self.seq, kind);
        let body = json!({ "seq": self.seq, "type": "request", "command": command, "arguments": arguments }).to_string();
        let _ = write!(self.writer, "Content-Length: {}\r\n\r\n{}", body.len(), body);
        let _ = self.writer.flush();
    }
}

impl Client {
    /// RobotCode holds the run after an event marked `synced` (robotStarted, robotEnded and
    /// the like) until the client sends `robot/sync`, or for 15 s: a Robot test with a few
    /// keywords then takes minutes. Sent at once for each such event.
    pub fn sync_if_asked(&mut self, m: &Value) {
        if m["type"] == "event" && m["body"]["synced"] == true {
            self.send("robot/sync", json!({}));
        }
    }

    /// Answers a request the adapter sent (runInTerminal and the like): not supported.
    pub fn refuse(&mut self, request: &Value) {
        self.seq += 1;
        let body = json!({
            "seq": self.seq, "type": "response", "request_seq": request["seq"],
            "command": request["command"], "success": false, "message": "not supported by CodeOS"
        })
        .to_string();
        let _ = write!(self.writer, "Content-Length: {}\r\n\r\n{}", body.len(), body);
        let _ = self.writer.flush();
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.request("disconnect", json!({ "terminateDebuggee": true }), Request::Other);
        std::thread::sleep(std::time::Duration::from_millis(100));
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The program cargo built, from its `--message-format=json` lines: a test binary when
/// `test` is set (the one for `test_target`, else the library's or binary's), else a binary.
pub fn cargo_executable(json_lines: &str, test: bool, test_target: Option<&str>) -> Option<PathBuf> {
    let mut found: Vec<(String, String, PathBuf)> = Vec::new();
    for line in json_lines.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v["reason"] != "compiler-artifact" || v["profile"]["test"].as_bool() != Some(test) {
            continue;
        }
        let Some(exe) = v["executable"].as_str() else { continue };
        let kind = v["target"]["kind"][0].as_str().unwrap_or("").to_string();
        let name = v["target"]["name"].as_str().unwrap_or("").to_string();
        found.push((kind, name, PathBuf::from(exe)));
    }
    if let Some(t) = test_target {
        return found.into_iter().find(|(k, n, _)| k == "test" && n == t).map(|f| f.2);
    }
    let rank = |k: &str| match k {
        "lib" => 0,
        "bin" => 1,
        _ => 2,
    };
    found.sort_by_key(|f| rank(&f.0));
    found.into_iter().next().map(|f| f.2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_debug_info_off_reads_the_dev_and_test_profiles() {
        let dir = std::env::temp_dir().join(format!("codeos-dbginfo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let with = |toml: &str| {
            std::fs::write(dir.join("Cargo.toml"), format!("[package]\nname = \"x\"\n{toml}")).unwrap();
            rust_debug_info_off(&dir).is_some()
        };
        assert!(!with(""), "the default builds debug info");
        assert!(with("[profile.dev]\ndebug = false\n"));
        assert!(with("[profile.dev]\ndebug = 0\n"));
        assert!(with("[profile.dev]\ndebug = \"none\"\n"));
        assert!(!with("[profile.dev]\ndebug = \"line-tables-only\"\n"));
        assert!(!with("[profile.dev]\ndebug = false\n[profile.test]\ndebug = true\n"), "tests turn it back on");
        assert!(!with("[profile.release]\ndebug = false\n"));
    }

    #[test]
    fn picks_the_cargo_executable() {
        let lines = [
            r#"{"reason":"compiler-artifact","target":{"kind":["lib"],"name":"dep"},"profile":{"test":false},"executable":null}"#,
            r#"{"reason":"compiler-artifact","target":{"kind":["bin"],"name":"app"},"profile":{"test":true},"executable":"/t/app-123"}"#,
            r#"{"reason":"compiler-artifact","target":{"kind":["test"],"name":"api"},"profile":{"test":true},"executable":"/t/api-9"}"#,
            r#"{"reason":"compiler-artifact","target":{"kind":["bin"],"name":"app"},"profile":{"test":false},"executable":"/t/app"}"#,
            r#"{"reason":"build-finished","success":true}"#,
        ]
        .join("\n");
        assert_eq!(cargo_executable(&lines, true, None), Some(PathBuf::from("/t/app-123")));
        assert_eq!(cargo_executable(&lines, true, Some("api")), Some(PathBuf::from("/t/api-9")));
        assert_eq!(cargo_executable(&lines, false, None), Some(PathBuf::from("/t/app")));
    }
}
