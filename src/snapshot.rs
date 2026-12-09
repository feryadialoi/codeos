//! `codeos debug`: a breakpoint snapshot for agents. It runs a test or the program under the
//! debugger the editor uses (lldb-dap, dlv, debugpy), and each time a breakpoint is hit it
//! records the call stack and the local variables (one level into structures), then lets
//! the program go on, up to a number of hits. In Rust a panic is caught the same way, so a
//! failing test shows where it panicked and with what values. One call instead of rounds of
//! print, rebuild and rerun, and no change to the code.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::dap::{self, Client, Event};
use crate::syntax::Language;

pub const USAGE: &str = "\
Usage:
  codeos debug --break <file>:<line> [--break ...] [options]

Runs a test or the program under the debugger, and at each breakpoint hit prints the call
stack and the local variables, then continues, up to --hits hits. In Rust a panic stops it
too, so a failing test shows where it panicked and with what values.

Options:
  --break <file>:<line>   A breakpoint (lines from 1); repeat for more
  --when <expression>     Stop only when this is true, in the debugger's language
                          (for lldb a C-like expression such as \"qty > 10\")
  --run <file>:<line>     What to run: the test at that line, or the program when the line
                          is in no test. Default: the first --break position
  --hits <n>              Hits to record before stopping the program (default 3)
  --timeout <seconds>     Give up on the run after this long (default 120; the build is not
                          counted)
  --json                  One JSON object

Debuggers: lldb-dap for Rust, C, C++ and Swift; dlv for Go; debugpy for Python.";

#[derive(Debug)]
pub struct Options {
    pub breaks: Vec<(PathBuf, usize)>,
    pub when: Option<String>,
    pub run: Option<(PathBuf, usize)>,
    pub hits: usize,
    pub timeout: Duration,
    pub json: bool,
}

fn file_line(s: &str) -> Result<(PathBuf, usize), String> {
    let (file, line) = s.rsplit_once(':').ok_or_else(|| format!("{s}: give <file>:<line>"))?;
    // file:line:column is fine too; the column is not used.
    let (file, line) = match file.rsplit_once(':') {
        Some((f, l)) if l.parse::<usize>().is_ok() && line.parse::<usize>().is_ok() => (f, l),
        _ => (file, line),
    };
    let line: usize = line.parse().ok().filter(|l| *l >= 1).ok_or_else(|| format!("{s}: the line counts from 1"))?;
    Ok((crate::cli::full_path(file)?, line))
}

pub fn options(list: &[String]) -> Result<Options, String> {
    let mut o = Options { breaks: Vec::new(), when: None, run: None, hits: 3, timeout: Duration::from_secs(120), json: false };
    let mut it = list.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--break" | "-b" => o.breaks.push(file_line(&value()?)?),
            "--when" => o.when = Some(value()?),
            "--run" => o.run = Some(file_line(&value()?)?),
            "--hits" => o.hits = value()?.parse().ok().filter(|n| *n >= 1).ok_or("--hits: a number from 1")?,
            "--timeout" => o.timeout = Duration::from_secs(value()?.parse().map_err(|_| "--timeout: seconds")?),
            "--json" => o.json = true,
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if o.breaks.is_empty() {
        return Err("give at least one --break <file>:<line>".into());
    }
    Ok(o)
}

/// One variable: name, type, value, and its fields when it is a structure.
#[derive(Debug, Clone)]
pub struct Var {
    pub name: String,
    pub kind: String,
    pub value: String,
    pub fields: Vec<Var>,
}

#[derive(Debug, Clone)]
pub struct Frame {
    pub name: String,
    pub place: Option<(String, usize)>,
}

#[derive(Debug, Clone)]
pub struct Hit {
    pub reason: String,
    pub frames: Vec<Frame>,
    /// Frames left out: library and runtime code outside the project.
    pub hidden: usize,
    pub locals: Vec<Var>,
}

pub struct Report {
    pub label: String,
    pub hits: Vec<Hit>,
    /// Breakpoints the debugger could not place, or moved, with why.
    pub notes: Vec<String>,
    /// How the run ended.
    pub ended: String,
    pub output: Vec<String>,
}

const LOCALS: usize = 40;
const EXPANDED: usize = 15;
const FIELDS: usize = 12;
const VALUE: usize = 200;

fn clip(s: &str) -> String {
    let s = s.replace('\n', " ");
    if s.chars().count() > VALUE { format!("{}...", s.chars().take(VALUE).collect::<String>()) } else { s }
}

/// A DAP session driven one request at a time: an answer is waited for, and events that
/// arrive meanwhile are kept for the main loop.
struct Session {
    client: Client,
    rx: Receiver<Event>,
    backlog: VecDeque<Event>,
    deadline: Instant,
}

impl Session {
    fn next(&mut self) -> Option<Event> {
        if let Some(e) = self.backlog.pop_front() {
            return Some(e);
        }
        let left = self.deadline.checked_duration_since(Instant::now())?;
        self.rx.recv_timeout(left).ok()
    }

    fn call(&mut self, command: &str, arguments: Value) -> Result<Value, String> {
        let seq = self.client.send(command, arguments);
        loop {
            let left = self.deadline.checked_duration_since(Instant::now()).ok_or("timed out")?;
            match self.rx.recv_timeout(left) {
                Ok(Event::Message(m)) if m["type"] == "response" && m["request_seq"].as_i64() == Some(seq) => {
                    self.client.pending.remove(&seq);
                    if m["success"].as_bool() == Some(false) {
                        let msg = m["body"]["error"]["format"].as_str().or_else(|| m["message"].as_str()).unwrap_or("failed");
                        return Err(format!("{command}: {msg}"));
                    }
                    return Ok(m["body"].clone());
                }
                Ok(Event::Closed) => return Err("the debugger stopped".into()),
                Ok(e) => self.backlog.push_back(e),
                Err(_) => return Err("timed out".into()),
            }
        }
    }

    fn variables(&mut self, reference: i64, limit: usize) -> Vec<Var> {
        let Ok(body) = self.call("variables", json!({ "variablesReference": reference })) else { return Vec::new() };
        body["variables"]
            .as_array()
            .into_iter()
            .flatten()
            // debugpy's groups of dunder and function members.
            .filter(|v| !matches!(v["name"].as_str(), Some("special variables" | "function variables" | "class variables" | "protected variables")))
            .take(limit)
            .map(|v| Var {
                name: v["name"].as_str().unwrap_or("?").to_string(),
                kind: v["type"].as_str().unwrap_or("").to_string(),
                value: clip(v["value"].as_str().unwrap_or("")),
                // Kept in `fields` as a marker for now: filled in by `hit`.
                fields: match v["variablesReference"].as_i64() {
                    Some(r) if r > 0 => vec![Var { name: String::new(), kind: String::new(), value: r.to_string(), fields: Vec::new() }],
                    _ => Vec::new(),
                },
            })
            .collect()
    }

    /// What the program looks like where it stopped.
    fn hit(&mut self, thread: i64, reason: String, root: &Path) -> Hit {
        let stack = self.call("stackTrace", json!({ "threadId": thread, "startFrame": 0, "levels": 40 })).unwrap_or_default();
        let all: Vec<(i64, Frame, bool)> = stack["stackFrames"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| {
                let path = f["source"]["path"].as_str().map(PathBuf::from);
                let mine = path.as_ref().is_some_and(|p| p.starts_with(root) && p.exists());
                let place = path.map(|p| (p.strip_prefix(root).unwrap_or(&p).display().to_string(), f["line"].as_u64().unwrap_or(0) as usize));
                let name = f["name"].as_str().unwrap_or("?").trim_end_matches(" (Current frame)").to_string();
                (f["id"].as_i64().unwrap_or(0), Frame { name, place }, mine)
            })
            .collect();
        let top = all.iter().find(|f| f.2).or(all.first()).map(|f| f.0);
        let frames: Vec<Frame> = all.iter().filter(|f| f.2).map(|f| f.1.clone()).collect();
        let hidden = all.len() - frames.len();
        let mut locals = Vec::new();
        if let Some(id) = top
            && let Ok(body) = self.call("scopes", json!({ "frameId": id }))
        {
            let scopes = body["scopes"].as_array().cloned().unwrap_or_default();
            let scope = scopes.iter().find(|s| s["name"].as_str().is_some_and(|n| n.to_lowercase().contains("local"))).or(scopes.first());
            if let Some(r) = scope.and_then(|s| s["variablesReference"].as_i64()).filter(|r| *r > 0) {
                locals = self.variables(r, LOCALS);
                for (i, v) in locals.iter_mut().enumerate() {
                    let reference = v.fields.first().and_then(|m| m.value.parse::<i64>().ok());
                    v.fields = match reference {
                        Some(r) if i < EXPANDED => self.variables(r, FIELDS).into_iter().map(|mut f| {
                            f.fields.clear();
                            f
                        }).collect(),
                        _ => Vec::new(),
                    };
                }
            }
        }
        Hit { reason, frames, hidden, locals }
    }
}

/// Runs the snapshot.
pub fn run(o: &Options) -> Result<Report, String> {
    let (run_path, run_line) = o.run.clone().unwrap_or_else(|| o.breaks[0].clone());
    let language = Language::detect(&run_path).ok_or_else(|| format!("{}: unknown language", run_path.display()))?;
    let adapter = dap::adapter_for(language).ok_or_else(|| format!("no debugger for {} yet", language.name()))?;
    let root = crate::cli::project_root(&run_path);
    if language == Language::Python {
        crate::debug::ensure_python(&root)?;
    }
    let (argv, tcp) = dap::command(adapter, &root).ok_or_else(|| format!("{} is not installed: {}", adapter.name, dap::install_hint(adapter, &root)))?;
    let text = std::fs::read_to_string(&run_path).map_err(|e| format!("{}: {e}", run_path.display()))?;
    let plan = crate::debug::plan(language, &root, &run_path, &text, run_line - 1)?;
    let mut launch = plan.launch;

    let (tx, rx) = channel();
    let mut output: Vec<String> = Vec::new();
    if let Some((command, test, target)) = plan.build {
        crate::debug::build(command, root.clone(), test, target, tx.clone());
        loop {
            match rx.recv_timeout(Duration::from_secs(1800)) {
                Ok(Event::Output(l)) => output.push(l),
                Ok(Event::Built(Ok(program))) => {
                    launch["program"] = json!(program);
                    break;
                }
                Ok(Event::Built(Err(e))) => {
                    let tail = output.iter().rev().take(30).rev().cloned().collect::<Vec<_>>().join("\n");
                    return Err(format!("{e}\n{tail}"));
                }
                _ => return Err("the build did not finish".into()),
            }
        }
        output.clear();
    }

    let client = Client::start(&argv, tcp, &root, tx)?;
    let mut s = Session { client, rx, backlog: VecDeque::new(), deadline: Instant::now() + o.timeout };
    s.call(
        "initialize",
        json!({
            "clientID": "codeos", "clientName": "CodeOS", "adapterID": adapter.name,
            "linesStartAt1": true, "columnsStartAt1": true, "pathFormat": "path", "supportsVariableType": true
        }),
    )?;
    launch["request"] = json!("launch");
    let launch_seq = s.client.send("launch", launch);

    let mut report = Report { label: plan.label, hits: Vec::new(), notes: Vec::new(), ended: String::new(), output: Vec::new() };
    let mut placed = false;
    // The ids of the panic breakpoints, to name their stops.
    let mut panic_ids: Vec<i64> = Vec::new();
    let mut exit_code: Option<i64> = None;
    loop {
        let Some(event) = s.next() else {
            report.ended = format!("timed out after {} s (--timeout)", o.timeout.as_secs());
            break;
        };
        let m = match event {
            Event::Output(l) => {
                output.push(l);
                continue;
            }
            Event::Closed => {
                report.ended = "the debugger stopped".into();
                break;
            }
            Event::Built(_) => continue,
            Event::Message(m) => m,
        };
        s.client.sync_if_asked(&m);
        match (m["type"].as_str(), m["event"].as_str()) {
            (Some("response"), _) if m["request_seq"].as_i64() == Some(launch_seq) && m["success"] == false => {
                let msg = m["body"]["error"]["format"].as_str().or_else(|| m["message"].as_str()).unwrap_or("failed");
                return Err(format!("could not start: {msg}"));
            }
            (Some("request"), _) => s.client.refuse(&m),
            (Some("event"), Some("initialized")) if !placed => {
                placed = true;
                let mut files: Vec<&PathBuf> = o.breaks.iter().map(|b| &b.0).collect();
                files.dedup();
                for file in files {
                    let lines: Vec<usize> = o.breaks.iter().filter(|b| &b.0 == file).map(|b| b.1).collect();
                    let bps: Vec<Value> = lines
                        .iter()
                        .map(|l| match &o.when {
                            Some(c) => json!({ "line": l, "condition": c }),
                            None => json!({ "line": l }),
                        })
                        .collect();
                    let shown = file.strip_prefix(&root).unwrap_or(file).display().to_string();
                    match s.call("setBreakpoints", json!({ "source": { "path": file }, "breakpoints": bps })) {
                        Ok(body) => {
                            for (asked, got) in lines.iter().zip(body["breakpoints"].as_array().into_iter().flatten()) {
                                let at = got["line"].as_u64().map(|l| l as usize);
                                if got["verified"] == false {
                                    let off = if language == Language::Rust { crate::dap::rust_debug_info_off(&root) } else { None };
                                    let why = off.as_deref().or(got["message"].as_str()).unwrap_or("no code there yet, or not in the program run");
                                    report.notes.push(format!("{shown}:{asked}: not placed yet ({why})"));
                                } else if let Some(at) = at.filter(|a| a != asked) {
                                    report.notes.push(format!("{shown}:{asked}: placed on line {at}, the next line with code"));
                                }
                            }
                        }
                        Err(e) => report.notes.push(format!("{shown}: {e}")),
                    }
                }
                // A Rust panic stops where it happens: rust_panic is its name in older
                // toolchains, __rustc::rust_panic (v0 mangling) in newer ones.
                if language == Language::Rust
                    && let Ok(body) = s.call("setFunctionBreakpoints", json!({ "breakpoints": [{ "name": "rust_panic" }, { "name": "__rustc::rust_panic" }] }))
                {
                    panic_ids = body["breakpoints"].as_array().into_iter().flatten().filter_map(|b| b["id"].as_i64()).collect();
                }
                // A Python exception that leaves the user's code (a failing assert in a test)
                // stops where it is raised.
                if language == Language::Python {
                    let _ = s.call("setExceptionBreakpoints", json!({ "filters": ["userUnhandled"] }));
                }
                let _ = s.call("configurationDone", json!({}));
            }
            (Some("event"), Some("stopped")) => {
                let body = &m["body"];
                let thread = body["threadId"].as_i64().unwrap_or(1);
                let mut reason = body["description"].as_str().or_else(|| body["reason"].as_str()).unwrap_or("paused").to_string();
                let hit = s.hit(thread, reason.clone(), &root);
                if hit.frames.is_empty() && hit.locals.is_empty() && reason.contains("entry") {
                    // Stopped on entry: not a hit.
                    let _ = s.call("continue", json!({ "threadId": thread }));
                    continue;
                }
                let hit_ids: Vec<i64> = body["hitBreakpointIds"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
                if hit_ids.iter().any(|id| panic_ids.contains(id)) {
                    reason = "panic".into();
                } else if body["reason"] == "exception" {
                    // debugpy appends "(note: ...)" about where it paused.
                    let text = body["text"].as_str().map(|t| t.split("(note:").next().unwrap_or(t).split_whitespace().collect::<Vec<_>>().join(" "));
                    reason = match text.as_deref().filter(|t| !t.is_empty()) {
                        Some(t) => format!("exception {}", clip(t)),
                        None => "exception".into(),
                    };
                }
                report.hits.push(Hit { reason, ..hit });
                if report.hits.len() >= o.hits {
                    let n = report.hits.len();
                    report.ended = format!("stopped after {n} hit{} (--hits)", if n == 1 { "" } else { "s" });
                    break;
                }
                let _ = s.call("continue", json!({ "threadId": thread }));
            }
            (Some("event"), Some("output")) => {
                if m["body"]["category"] != "telemetry" {
                    output.extend(m["body"]["output"].as_str().unwrap_or("").lines().map(String::from));
                }
            }
            (Some("event"), Some("exited")) => exit_code = m["body"]["exitCode"].as_i64(),
            (Some("event"), Some("terminated")) => {
                report.ended = match exit_code {
                    Some(c) => format!("the program exited with code {c}"),
                    None => "the program ended".into(),
                };
                break;
            }
            _ => {}
        }
    }
    // Dropping the session disconnects and ends the program.
    drop(s);
    let skip = output.len().saturating_sub(40);
    report.output = output.split_off(skip);
    Ok(report)
}

pub fn text(r: &Report) -> String {
    let mut out = format!("Debugged {}: {} hit{}, {}\n", r.label, r.hits.len(), if r.hits.len() == 1 { "" } else { "s" }, r.ended);
    for n in &r.notes {
        out.push_str(&format!("note: {n}\n"));
    }
    for (i, h) in r.hits.iter().enumerate() {
        let at = h.frames.first().map(|f| match &f.place {
            Some((p, l)) => format!(" at {p}:{l} in {}", f.name),
            None => format!(" in {}", f.name),
        });
        out.push_str(&format!("\nHit {}: {}{}\n", i + 1, h.reason, at.unwrap_or_default()));
        out.push_str("  stack:\n");
        for f in &h.frames {
            match &f.place {
                Some((p, l)) => out.push_str(&format!("    {p}:{l}  {}\n", f.name)),
                None => out.push_str(&format!("    {}\n", f.name)),
            }
        }
        if h.hidden > 0 {
            out.push_str(&format!("    ({} frames outside the project)\n", h.hidden));
        }
        out.push_str(if h.locals.is_empty() { "  locals: none\n" } else { "  locals:\n" });
        for v in &h.locals {
            let kind = if v.kind.is_empty() { String::new() } else { format!(": {}", v.kind) };
            out.push_str(&format!("    {}{kind} = {}\n", v.name, v.value));
            for f in &v.fields {
                let kind = if f.kind.is_empty() { String::new() } else { format!(": {}", f.kind) };
                out.push_str(&format!("      {}{kind} = {}\n", f.name, f.value));
            }
        }
    }
    if !r.output.is_empty() {
        out.push_str(&format!("\nOutput (last {} lines):\n", r.output.len()));
        for l in &r.output {
            out.push_str(&format!("  {l}\n"));
        }
    }
    out
}

fn var_json(v: &Var) -> Value {
    json!({ "name": v.name, "type": v.kind, "value": v.value, "fields": v.fields.iter().map(var_json).collect::<Vec<_>>() })
}

pub fn to_json(r: &Report) -> Value {
    json!({
        "ok": true,
        "label": r.label,
        "ended": r.ended,
        "notes": r.notes,
        "hits": r.hits.iter().map(|h| json!({
            "reason": h.reason,
            "stack": h.frames.iter().map(|f| json!({ "name": f.name, "path": f.place.as_ref().map(|p| &p.0), "line": f.place.as_ref().map(|p| p.1) })).collect::<Vec<_>>(),
            "hidden_frames": h.hidden,
            "locals": h.locals.iter().map(var_json).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "output": r.output,
    })
}

/// `codeos debug ...`; the exit code.
pub fn cli(args: &[String]) -> i32 {
    let o = match options(args) {
        Ok(o) => o,
        Err(e) if e.is_empty() => {
            println!("{USAGE}");
            return 0;
        }
        Err(e) => {
            eprintln!("codeos debug: {e}\n\n{USAGE}");
            return 2;
        }
    };
    match run(&o) {
        Ok(r) if o.json => {
            println!("{}", to_json(&r));
            0
        }
        Ok(r) => {
            print!("{}", text(&r));
            0
        }
        Err(e) => {
            if o.json {
                println!("{}", json!({ "ok": false, "error": e }));
            } else {
                eprintln!("codeos debug: {e}");
            }
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_read_breaks_and_limits() {
        let dir = std::env::temp_dir();
        let f = dir.join("snap.rs");
        std::fs::write(&f, "").unwrap();
        let s = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let p = f.display().to_string();
        let o = options(&s(&["--break", &format!("{p}:4"), "--break", &format!("{p}:9:3"), "--when", "n > 2", "--hits", "1", "--json"])).unwrap();
        assert_eq!(o.breaks.iter().map(|b| b.1).collect::<Vec<_>>(), [4, 9]);
        assert_eq!(o.when.as_deref(), Some("n > 2"));
        assert_eq!(o.hits, 1);
        assert!(o.json);
        assert!(options(&s(&[])).unwrap_err().contains("--break"));
        assert!(options(&s(&["--break", &format!("{p}:0")])).unwrap_err().contains("from 1"));
        assert!(options(&s(&["--break", &p])).is_err());
    }

    #[test]
    fn the_text_shows_stack_and_locals() {
        let r = Report {
            label: "test adds".into(),
            hits: vec![Hit {
                reason: "breakpoint 1.1".into(),
                frames: vec![Frame { name: "app::total".into(), place: Some(("src/lib.rs".into(), 12)) }],
                hidden: 4,
                locals: vec![Var {
                    name: "order".into(),
                    kind: "Order".into(),
                    value: "{...}".into(),
                    fields: vec![Var { name: "qty".into(), kind: "i32".into(), value: "12".into(), fields: Vec::new() }],
                }],
            }],
            notes: vec!["src/lib.rs:3: placed on line 4, the next line with code".into()],
            ended: "the program exited with code 0".into(),
            output: vec!["running 1 test".into()],
        };
        let t = text(&r);
        assert!(t.starts_with("Debugged test adds: 1 hit, the program exited with code 0\nnote: src/lib.rs:3"), "{t}");
        assert!(t.contains("Hit 1: breakpoint 1.1 at src/lib.rs:12 in app::total"));
        assert!(t.contains("    order: Order = {...}\n      qty: i32 = 12\n"));
        assert!(t.contains("(4 frames outside the project)"));
        assert_eq!(to_json(&r)["hits"][0]["locals"][0]["fields"][0]["value"], "12");
    }
}
