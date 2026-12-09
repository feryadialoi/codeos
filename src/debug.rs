//! The debugger: F5 debugs the test the cursor is in, or the program; breakpoints sit in
//! the gutter; a Debug panel shows where it stopped, the call stack, variables and output.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};

use serde_json::{Value, json};

use crate::app::App;
use crate::dap::{self, Adapter, Client, Event, Request};
use crate::syntax::Language;
use crate::testrun;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum State {
    Building,
    Starting,
    Running,
    Stopped { thread: i64, reason: String },
    Ended(String),
}

pub struct Frame {
    pub id: i64,
    pub name: String,
    pub path: Option<PathBuf>,
    /// 0-based.
    pub line: usize,
}

pub struct Debug {
    /// What is being debugged.
    pub label: String,
    pub state: State,
    pub frames: Vec<Frame>,
    pub frame: usize,
    /// Name, value and type of the selected frame's locals.
    pub variables: Vec<(String, String, String)>,
    pub output: Vec<String>,
    /// How far the call stack and variables are scrolled down, and the output up from its end.
    pub scroll: [usize; 3],
    adapter: &'static Adapter,
    launch: Value,
    /// The project of what is debugged: where the adapter starts.
    root: std::path::PathBuf,
    client: Option<Client>,
    tx: Sender<Event>,
    rx: Receiver<Event>,
}

/// How to debug: an optional cargo build that finds the program, and the launch request.
pub(crate) struct Plan {
    pub(crate) label: String,
    /// The build command, whether it builds tests, and the tests/ target.
    pub(crate) build: Option<(String, bool, Option<String>)>,
    pub(crate) launch: Value,
}

pub(crate) fn plan(language: Language, root: &Path, path: &Path, text: &str, line: usize) -> Result<Plan, String> {
    let lines: Vec<&str> = text.lines().collect();
    let rel = path.strip_prefix(root).unwrap_or(path);
    let cwd = root.to_string_lossy().to_string();
    match language {
        Language::Rust => {
            let target = rel.strip_prefix("tests").ok().map(|t| t.with_extension("").to_string_lossy().to_string());
            match testrun::rust_test(&lines, line) {
                Some(name) => {
                    let flag = target.as_ref().map(|t| format!(" --test {t}")).unwrap_or_default();
                    Ok(Plan {
                        label: format!("test {name}"),
                        build: Some((format!("cargo test --no-run --message-format=json{flag}"), true, target)),
                        // By name, like the test runner: a test's path has its module
                        // (tests::adds), so --exact with the bare name would match nothing.
                        launch: json!({ "args": [name, "--nocapture", "--test-threads=1"], "cwd": cwd }),
                    })
                }
                None => Ok(Plan {
                    label: "program".into(),
                    build: Some(("cargo build --message-format=json".into(), false, None)),
                    launch: json!({ "args": [], "cwd": cwd }),
                }),
            }
        }
        Language::Go => {
            let dir = path.parent().unwrap_or(root).to_string_lossy().to_string();
            Ok(match testrun::go_test(&lines, line) {
                Some(name) => Plan {
                    label: format!("test {name}"),
                    build: None,
                    launch: json!({ "mode": "test", "program": dir, "args": ["-test.run", format!("^{name}$")], "cwd": cwd }),
                },
                None => Plan { label: "program".into(), build: None, launch: json!({ "mode": "debug", "program": dir, "cwd": cwd }) },
            })
        }
        Language::Python => {
            let mut plan = match testrun::python_test(&lines, line) {
                Some(name) => Plan {
                    label: format!("test {name}"),
                    build: None,
                    launch: json!({ "module": "pytest", "args": [format!("{}::{name}", rel.display()), "-q", "-s"], "cwd": cwd, "justMyCode": true, "console": "internalConsole" }),
                },
                None => Plan {
                    label: rel.display().to_string(),
                    build: None,
                    launch: json!({ "program": path, "cwd": cwd, "justMyCode": true, "console": "internalConsole" }),
                },
            };
            // The program or pytest runs with the project's Python, whichever Python
            // the adapter itself comes from.
            let env = crate::python::project_env(root);
            if env.python.is_file() {
                plan.launch["python"] = json!([env.python.to_string_lossy()]);
            }
            Ok(plan)
        }
        Language::Robot => {
            // The test the line is in, or the whole file. RobotCode runs Robot with its own
            // Python; the project's libraries come from its environment through PYTHONPATH,
            // as for the language server. Reports go where Run Test puts them.
            let test = crate::robot::tests(text).into_iter().find(|(_, first, last)| *first <= line && line <= *last).map(|(name, _, _)| name);
            let args: Vec<String> = test.iter().flat_map(|n| ["--test".to_string(), n.clone()]).collect();
            let env: serde_json::Map<String, Value> = crate::lsp::server_env("robot", root).into_iter().map(|(k, v)| (k, json!(v))).collect();
            let out = std::env::temp_dir().join("codeos-robot");
            Ok(Plan {
                label: test.map_or_else(|| rel.display().to_string(), |n| format!("test {n}")),
                build: None,
                launch: json!({ "cwd": cwd, "target": path, "args": args, "env": env, "console": "internalConsole", "outputDir": out, "outputMessages": false }),
            })
        }
        other => Err(format!("Debugging {} is not supported yet", other.name())),
    }
}

/// A uv project whose .venv does not exist yet gets `uv sync` (quick, blocking) so there
/// is an interpreter to debug with.
pub(crate) fn ensure_python(root: &Path) -> Result<(), String> {
    let env = crate::python::project_env(root);
    if !env.uv || env.python.is_file() || crate::lsp::which("uv").is_none() {
        return Ok(());
    }
    let out = Command::new("uv").arg("sync").current_dir(root).stdin(Stdio::null()).output().map_err(|e| format!("could not run uv sync: {e}"))?;
    if !out.status.success() || !crate::python::project_env(root).python.is_file() {
        return Err(format!("uv sync did not create the environment: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(())
}

/// Runs a cargo build in the background; its output and the program it made come back
/// as events.
pub(crate) fn build(command: String, root: PathBuf, test: bool, target: Option<String>, tx: Sender<Event>) {
    std::thread::spawn(move || {
        let _ = tx.send(Event::Output(format!("$ {}", command.replace(" --message-format=json", ""))));
        let child = Command::new("sh")
            .arg("-c")
            .arg(format!("exec 2>&1; {command}"))
            .current_dir(&root)
            .env("CARGO_TERM_COLOR", "never")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(Event::Built(Err(e.to_string())));
                return;
            }
        };
        let mut json = String::new();
        if let Some(out) = child.stdout.take() {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                match serde_json::from_str::<Value>(&line) {
                    Ok(v) => {
                        if v["reason"] == "compiler-message"
                            && let Some(text) = v["message"]["rendered"].as_str()
                        {
                            for l in text.lines() {
                                let _ = tx.send(Event::Output(l.to_string()));
                            }
                        }
                        json.push_str(&line);
                        json.push('\n');
                    }
                    Err(_) => {
                        let _ = tx.send(Event::Output(line));
                    }
                }
            }
        }
        let ok = child.wait().is_ok_and(|s| s.success());
        let result = if !ok {
            Err("the build failed".to_string())
        } else {
            dap::cargo_executable(&json, test, target.as_deref()).ok_or_else(|| "cargo built no program to debug".to_string())
        };
        let _ = tx.send(Event::Built(result));
    });
}

impl Debug {
    /// Where it is stopped: the selected frame's file and line.
    pub fn exec(&self) -> Option<(PathBuf, usize)> {
        matches!(self.state, State::Stopped { .. }).then_some(())?;
        let f = self.frames.get(self.frame)?;
        Some((f.path.clone()?, f.line))
    }

    pub fn is_live(&self) -> bool {
        !matches!(self.state, State::Ended(_))
    }

    fn end(&mut self, why: String) {
        self.state = State::Ended(why);
        self.frames.clear();
        self.variables.clear();
        self.client = None;
    }
}

impl App {
    pub fn debug_stopped(&self) -> bool {
        self.debug.as_ref().is_some_and(|d| matches!(d.state, State::Stopped { .. }))
    }

    /// F5: continue when stopped, else start debugging the test at the cursor or the program.
    pub fn start_debugging(&mut self) {
        if let Some(d) = self.debug.as_mut()
            && d.is_live()
        {
            if let (State::Stopped { thread, .. }, Some(c)) = (&d.state, d.client.as_mut()) {
                c.request("continue", json!({ "threadId": thread }), Request::Other);
                d.state = State::Running;
            }
            return;
        }
        let Some(e) = self.current() else { return };
        let (Some(path), Some(language)) = (e.file.path.clone(), e.file.language) else {
            self.message = Some("Open a saved source file to debug".into());
            return;
        };
        let line = e.line_of(e.cursor);
        let text = e.file.text.to_string();
        let Some(adapter) = dap::adapter_for(language) else {
            self.message = Some(format!("No debugger for {} yet", language.name()));
            return;
        };
        let root = crate::cli::project_root(&path);
        if language == Language::Python
            && let Err(msg) = ensure_python(&root)
        {
            self.message = Some(msg);
            return;
        }
        if dap::command(adapter, &root).is_none() {
            self.message = Some(format!("{} is not installed: {}", adapter.name, dap::install_hint(adapter, &root)));
            return;
        }
        let plan = match plan(language, &root, &path, &text, line) {
            Ok(p) => p,
            Err(msg) => {
                self.message = Some(msg);
                return;
            }
        };
        self.save_all();
        let (tx, rx) = channel();
        let mut d = Debug {
            label: plan.label,
            state: State::Starting,
            frames: Vec::new(),
            frame: 0,
            variables: Vec::new(),
            output: Vec::new(),
            scroll: [0; 3],
            adapter,
            launch: plan.launch,
            root: root.clone(),
            client: None,
            tx,
            rx,
        };
        // Said up front: without debug info the run never stops at a breakpoint.
        if language == Language::Rust
            && let Some(why) = dap::rust_debug_info_off(&root)
        {
            d.output.push(why.clone());
            self.message = Some(why);
        }
        match plan.build {
            Some((cmd, test, target)) => {
                d.state = State::Building;
                build(cmd, root, test, target, d.tx.clone());
                self.debug = Some(d);
            }
            None => {
                self.debug = Some(d);
                self.debug_launch();
            }
        }
    }

    /// Starts the adapter and sends initialize; launch follows its answer.
    fn debug_launch(&mut self) {
        let Some(d) = self.debug.as_mut() else { return };
        let Some((argv, tcp)) = dap::command(d.adapter, &d.root) else { return };
        match Client::start(&argv, tcp, &d.root, d.tx.clone()) {
            Ok(mut c) => {
                c.request(
                    "initialize",
                    json!({
                        "clientID": "codeos", "clientName": "CodeOS", "adapterID": d.adapter.name,
                        "linesStartAt1": true, "columnsStartAt1": true, "pathFormat": "path",
                        "supportsVariableType": true
                    }),
                    Request::Initialize,
                );
                d.client = Some(c);
                d.state = State::Starting;
            }
            Err(e) => d.end(format!("could not start {}: {e}", d.adapter.name)),
        }
    }

    pub fn stop_debugging(&mut self) {
        // Dropping the client disconnects and ends the program.
        self.debug = None;
    }

    pub fn step(&mut self, command: &str) {
        let Some(d) = self.debug.as_mut() else { return };
        if let (State::Stopped { thread, .. }, Some(c)) = (&d.state, d.client.as_mut()) {
            c.request(command, json!({ "threadId": thread }), Request::Other);
            d.state = State::Running;
        }
    }

    /// Adds or removes a breakpoint on a line of the current file.
    pub fn toggle_breakpoint(&mut self, line: usize) {
        let Some(path) = self.current().and_then(|e| e.file.path.clone()) else { return };
        let set = self.breakpoints.entry(path.clone()).or_default();
        if !set.remove(&line) {
            set.insert(line);
        }
        self.send_breakpoints(&path);
    }

    pub fn toggle_breakpoint_here(&mut self) {
        if let Some(e) = self.current() {
            let line = e.line_of(e.cursor);
            self.toggle_breakpoint(line);
        }
    }

    fn send_breakpoints(&mut self, path: &Path) {
        let lines: Vec<Value> = self.breakpoints.get(path).into_iter().flatten().map(|l| json!({ "line": l + 1 })).collect();
        if let Some(c) = self.debug.as_mut().filter(|d| d.is_live()).and_then(|d| d.client.as_mut()) {
            c.request("setBreakpoints", json!({ "source": { "path": path }, "breakpoints": lines }), Request::SetBreakpoints);
        }
    }

    /// Takes what the build and the adapter sent; returns whether anything changed.
    pub fn debug_poll(&mut self) -> bool {
        let mut events = Vec::new();
        if let Some(d) = self.debug.as_ref() {
            while let Ok(e) = d.rx.try_recv() {
                events.push(e);
            }
        }
        let changed = !events.is_empty();
        for event in events {
            self.debug_event(event);
        }
        changed
    }

    fn debug_event(&mut self, event: Event) {
        let Some(d) = self.debug.as_mut() else { return };
        match event {
            Event::Output(line) => d.output.push(line),
            Event::Built(Ok(program)) => {
                d.launch["program"] = json!(program);
                self.debug_launch();
            }
            Event::Built(Err(e)) => d.end(e),
            Event::Closed => {
                if d.is_live() {
                    d.end("the debugger stopped".into());
                }
            }
            Event::Message(m) => {
                if let Some(c) = d.client.as_mut() {
                    c.sync_if_asked(&m);
                }
                match m["type"].as_str() {
                    Some("response") => self.debug_response(&m),
                    Some("event") => self.debug_dap_event(&m),
                    // A request from the adapter (runInTerminal): not supported, say so.
                    Some("request") => {
                        if let Some(c) = d.client.as_mut() {
                            c.refuse(&m);
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some(d) = self.debug.as_mut()
            && d.output.len() > 2000
        {
            d.output.drain(..d.output.len() - 2000);
        }
    }

    fn debug_response(&mut self, m: &Value) {
        let Some(d) = self.debug.as_mut() else { return };
        let Some(c) = d.client.as_mut() else { return };
        let Some(kind) = m["request_seq"].as_i64().and_then(|s| c.pending.remove(&s)) else { return };
        if m["success"].as_bool() == Some(false) {
            let msg = m["body"]["error"]["format"].as_str().or_else(|| m["message"].as_str()).unwrap_or("failed").to_string();
            d.output.push(format!("{}: {msg}", m["command"].as_str().unwrap_or("request")));
            if matches!(kind, Request::Launch | Request::Initialize) {
                d.end(format!("could not start: {msg}"));
            }
            return;
        }
        let body = &m["body"];
        match kind {
            Request::Initialize => {
                let mut launch = d.launch.clone();
                launch["request"] = json!("launch");
                c.request("launch", launch, Request::Launch);
            }
            Request::Launch => {
                if d.state == State::Starting {
                    d.state = State::Running;
                }
            }
            Request::StackTrace => {
                d.frames = body["stackFrames"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|f| Frame {
                        id: f["id"].as_i64().unwrap_or(0),
                        name: f["name"].as_str().unwrap_or("?").to_string(),
                        path: f["source"]["path"].as_str().map(PathBuf::from),
                        line: f["line"].as_u64().unwrap_or(1).saturating_sub(1) as usize,
                    })
                    .collect();
                // The first frame in a file that exists: the user's code, not libc.
                d.frame = d.frames.iter().position(|f| f.path.as_ref().is_some_and(|p| p.exists())).unwrap_or(0);
                if let Some(f) = d.frames.get(d.frame) {
                    c.request("scopes", json!({ "frameId": f.id }), Request::Scopes);
                }
                self.show_exec();
            }
            Request::Scopes => {
                let scopes = body["scopes"].as_array().cloned().unwrap_or_default();
                let scope = scopes
                    .iter()
                    .find(|s| s["name"].as_str().is_some_and(|n| n.to_lowercase().contains("local")))
                    .or_else(|| scopes.first());
                if let Some(r) = scope.and_then(|s| s["variablesReference"].as_i64())
                    && r > 0
                {
                    c.request("variables", json!({ "variablesReference": r }), Request::Variables);
                }
            }
            Request::Variables => {
                d.variables = body["variables"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|v| {
                        (
                            v["name"].as_str().unwrap_or("?").to_string(),
                            v["value"].as_str().unwrap_or("").to_string(),
                            v["type"].as_str().unwrap_or("").to_string(),
                        )
                    })
                    .collect();
            }
            Request::SetBreakpoints | Request::ConfigurationDone | Request::Other => {}
        }
    }

    fn debug_dap_event(&mut self, m: &Value) {
        let body = &m["body"];
        match m["event"].as_str().unwrap_or("") {
            "initialized" => {
                let paths: Vec<PathBuf> = self.breakpoints.iter().filter(|(_, s)| !s.is_empty()).map(|(p, _)| p.clone()).collect();
                for p in paths {
                    self.send_breakpoints(&p);
                }
                if let Some(c) = self.debug.as_mut().and_then(|d| d.client.as_mut()) {
                    c.request("configurationDone", json!({}), Request::ConfigurationDone);
                }
            }
            "stopped" => {
                let Some(d) = self.debug.as_mut() else { return };
                let thread = body["threadId"].as_i64().unwrap_or(1);
                let reason = body["description"].as_str().or_else(|| body["reason"].as_str()).unwrap_or("paused").to_string();
                d.state = State::Stopped { thread, reason };
                d.variables.clear();
                if let Some(c) = d.client.as_mut() {
                    c.request("stackTrace", json!({ "threadId": thread, "startFrame": 0, "levels": 30 }), Request::StackTrace);
                }
            }
            "continued" => {
                if let Some(d) = self.debug.as_mut() {
                    d.state = State::Running;
                }
            }
            "output" => {
                let Some(d) = self.debug.as_mut() else { return };
                if body["category"] == "telemetry" {
                    return;
                }
                for l in body["output"].as_str().unwrap_or("").lines() {
                    d.output.push(l.to_string());
                }
            }
            "exited" => {
                if let Some(d) = self.debug.as_mut() {
                    d.output.push(format!("exited with code {}", body["exitCode"]));
                }
            }
            "terminated" => {
                if let Some(d) = self.debug.as_mut() {
                    let why = d.output.iter().rev().find(|l| l.starts_with("exited with code")).cloned().unwrap_or("ended".into());
                    d.end(why);
                }
            }
            _ => {}
        }
    }

    /// Opens the stopped frame's file at its line.
    fn show_exec(&mut self) {
        let Some((path, line)) = self.debug.as_ref().and_then(Debug::exec) else { return };
        self.open_at(&path, &json!({ "line": line, "character": 0 }), true);
    }

    /// Selects another frame of the call stack: its file opens there and its variables show.
    pub fn select_frame(&mut self, i: usize) {
        let Some(d) = self.debug.as_mut() else { return };
        let Some(f) = d.frames.get(i) else { return };
        let id = f.id;
        d.frame = i;
        d.variables.clear();
        if let Some(c) = d.client.as_mut() {
            c.request("scopes", json!({ "frameId": id }), Request::Scopes);
        }
        self.show_exec();
    }
}

pub type Breakpoints = std::collections::BTreeMap<PathBuf, BTreeSet<usize>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_robot_test_is_debugged_alone_with_the_projects_libraries() {
        let root = std::env::temp_dir().join(format!("codeos-robot-debug-{}", std::process::id()));
        let site = root.join(".venv/lib/python3.12/site-packages");
        std::fs::create_dir_all(&site).unwrap();
        std::fs::write(root.join(".venv/pyvenv.cfg"), "home = /usr/bin\n").unwrap();
        std::fs::create_dir_all(root.join(".venv/bin")).unwrap();
        std::fs::write(root.join(".venv/bin/python"), "").unwrap();
        let suite = "*** Test Cases ***\nFirst\n    Log    1\n\nSecond\n    Log    2\n";
        let file = root.join("a.robot");
        let p = plan(Language::Robot, &root, &file, suite, 5).unwrap();
        assert_eq!(p.label, "test Second");
        assert_eq!(p.launch["args"], json!(["--test", "Second"]));
        assert_eq!(p.launch["target"], json!(file));
        assert!(p.launch["env"]["PYTHONPATH"].as_str().unwrap().starts_with(&site.to_string_lossy().to_string()), "{}", p.launch);
        // Outside a test: the whole suite.
        let p = plan(Language::Robot, &root, &file, suite, 0).unwrap();
        assert_eq!((p.label.as_str(), p.launch["args"].clone()), ("a.robot", json!([])));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn plans_a_test_or_the_program() {
        let root = Path::new("/p");
        let rust = "#[test]\nfn adds() {\n    assert!(true);\n}\nfn main() {}\n";
        let p = plan(Language::Rust, root, Path::new("/p/src/lib.rs"), rust, 2).unwrap();
        assert_eq!(p.build.as_ref().unwrap().0, "cargo test --no-run --message-format=json");
        assert_eq!(p.launch["args"][0], "adds");
        let p = plan(Language::Rust, root, Path::new("/p/src/main.rs"), rust, 4).unwrap();
        assert_eq!(p.build.unwrap().0, "cargo build --message-format=json");
        let p = plan(Language::Rust, root, Path::new("/p/tests/api.rs"), rust, 1).unwrap();
        assert_eq!(p.build.unwrap().2.as_deref(), Some("api"));

        let go = "package x\n\nfunc TestA(t *testing.T) {\n}\n";
        let p = plan(Language::Go, root, Path::new("/p/pkg/a_test.go"), go, 3).unwrap();
        assert_eq!(p.launch["mode"], "test");
        assert_eq!(p.launch["program"], "/p/pkg");
        assert_eq!(p.launch["args"][1], "^TestA$");
    }
}
