//! FleetOS, read live for the Attention pane (src/attention.rs): its tasks, the approvals
//! waiting on a person, and what each worker is doing.
//!
//! fleetosd answers JSON-RPC 2.0, one JSON object per line, on `$FLEETOS_HOME/fleetosd.sock`
//! (`~/.fleetos/fleetosd.sock` by default), a new connection for each call. Nothing here runs
//! on a timer: after a first read of the tasks, approvals and workers, one thread asks for
//! `events` since the last one it saw, and fleetosd holds that call open until there is an
//! event (or 50 s pass, when the thread just asks again). Each event that changes a task
//! reads that task again. When fleetosd is not there, the thread waits to be woken: the
//! editor's file watcher sees the socket appear and wakes it.
//!
//! FleetOS's protocol has no version, so everything is read leniently: an unknown field or
//! event kind is skipped, a missing one is empty.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use serde_json::{Value, json};

/// How long one `events` call may wait for an event; fleetosd allows at most 50 s.
const WAIT_S: u64 = 50;

/// The event kinds asked for. fleetosd returns only the kinds named (none for an empty
/// list): what changes a task's state, what a worker does and says, and every approval.
pub const KINDS: [&str; 18] = [
    "dispatched",
    "started",
    "ready",
    "tool",
    "said",
    "steered",
    "stalled",
    "retrying",
    "check",
    "turn_ended",
    "cancel_requested",
    "spawned",
    "exited",
    "approval_needed",
    "approval_requested",
    "approval_answered",
    "approval_auto",
    "approval_blocked",
];

/// The folder FleetOS keeps its socket in.
pub fn home() -> PathBuf {
    match std::env::var_os("FLEETOS_HOME") {
        Some(h) if !h.is_empty() => PathBuf::from(h),
        _ => std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(".fleetos"),
    }
}

pub fn socket() -> PathBuf {
    home().join("fleetosd.sock")
}

/// A task, as `tasks` and `result` give it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Task {
    pub id: String,
    pub worker: String,
    pub prompt: String,
    /// queued, running, awaiting_approval, done, cancelled, failed
    pub state: String,
    pub result: String,
    pub check: String,
    /// The worker's git remote and branch.
    pub repo: String,
    pub branch: String,
    /// Unix seconds.
    pub created: i64,
    pub updated: i64,
}

impl Task {
    pub fn from(v: &Value) -> Option<Task> {
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let id = s("id");
        if id.is_empty() {
            return None;
        }
        Some(Task {
            id,
            worker: s("worker"),
            prompt: s("prompt"),
            state: s("state"),
            result: s("result"),
            check: s("check"),
            repo: s("repo"),
            branch: s("branch"),
            created: v["created_at"].as_str().and_then(unix_time).unwrap_or(0),
            updated: v["updated_at"].as_str().and_then(unix_time).unwrap_or(0),
        })
    }

    pub fn finished(&self) -> bool {
        matches!(self.state.as_str(), "done" | "cancelled" | "failed")
    }
}

/// A request waiting on an answer: a worker's tool call, or an agent's question to the human.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Approval {
    pub request_id: String,
    pub worker: String,
    pub task: String,
    pub tool: String,
    pub detail: String,
    /// The whole request: the full command or tool input, or the question and its detail.
    pub full: String,
    /// `human` when only a person may answer, else `supervisor`.
    pub approvals: String,
}

impl Approval {
    pub fn from(v: &Value) -> Option<Approval> {
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let request_id = s("request_id");
        (!request_id.is_empty()).then(|| Approval {
            request_id,
            worker: s("worker"),
            task: s("task"),
            tool: s("tool"),
            detail: s("detail"),
            full: s("full"),
            approvals: s("approvals"),
        })
    }
}

/// A live worker, as `status` gives it: where it works.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Worker {
    pub name: String,
    pub cwd: String,
    pub worktree: String,
}

impl Worker {
    pub fn from(v: &Value) -> Option<Worker> {
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let name = s("name");
        (!name.is_empty()).then(|| Worker { name, cwd: s("cwd"), worktree: s("worktree") })
    }
}

/// One event of `events`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Event {
    pub seq: i64,
    pub task: String,
    pub worker: String,
    pub kind: String,
    pub data: Value,
    pub at: i64,
}

impl Event {
    pub fn from(v: &Value) -> Option<Event> {
        Some(Event {
            seq: v["seq"].as_i64()?,
            task: v["task"].as_str().unwrap_or_default().to_string(),
            worker: v["worker"].as_str().unwrap_or_default().to_string(),
            kind: v["kind"].as_str().unwrap_or_default().to_string(),
            data: v["data"].clone(),
            at: v["at"].as_str().and_then(unix_time).unwrap_or(0),
        })
    }

    /// What the worker is doing, for a running task's row: its tool call or what it said.
    pub fn doing(&self) -> Option<String> {
        let one_line = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        match self.kind.as_str() {
            "tool" => {
                let name = self.data["name"].as_str().unwrap_or("tool");
                let detail = self.data["detail"].as_str().unwrap_or("");
                Some(one_line(&format!("{name}: {detail}")))
            }
            "said" => self.data["text"].as_str().map(|t| format!("said: {}", one_line(t))),
            _ => None,
        }
    }
}

/// What the thread tells the editor.
#[derive(Debug)]
pub enum Msg {
    /// fleetosd can't be reached, why, and when its socket last changed then (to tell a new
    /// socket from the stale one a crash leaves).
    Down(String, Option<std::time::SystemTime>),
    /// Every task, read at the start.
    Tasks(Vec<Task>),
    /// One task read again after an event.
    Task(Task),
    Approvals(Vec<Approval>),
    Workers(Vec<Worker>),
    Events(Vec<Event>),
    /// The answer to an approval: what was answered, or why it was refused.
    Answered(Result<String, String>),
}

/// The thread reading FleetOS, and how to wake it.
pub struct Fleet {
    pub rx: Receiver<Msg>,
    tx: Sender<Msg>,
    wake: Sender<()>,
    pub socket: PathBuf,
}

impl Fleet {
    pub fn start(socket: PathBuf) -> Fleet {
        let (tx, rx) = channel();
        let (wake, woken) = channel();
        let (sock, out) = (socket.clone(), tx.clone());
        std::thread::spawn(move || run(&sock, &out, &woken));
        Fleet { rx, tx, wake, socket }
    }

    /// Tries fleetosd again (its socket appeared).
    pub fn wake(&self) {
        let _ = self.wake.send(());
    }

    /// Answers approval `request_id` as the person at the keyboard, on a thread of its own.
    pub fn approve(&self, request_id: &str, allow: bool, for_task: bool) {
        let (sock, tx, id) = (self.socket.clone(), self.tx.clone(), request_id.to_string());
        std::thread::spawn(move || {
            let params = json!({ "as": "human", "request_id": id, "allow": allow, "for_task": for_task && allow });
            let said = match (allow, for_task) {
                (false, _) => "Denied",
                (true, true) => "Allowed for this task",
                (true, false) => "Allowed",
            };
            let answer = call(&sock, "approve", params, Duration::from_secs(10)).map(|_| said.to_string());
            let _ = tx.send(Msg::Answered(answer));
        });
    }
}

/// Why a session with fleetosd ended.
enum End {
    /// fleetosd went away or refused: wait for it.
    Down(String),
    /// The editor dropped its end: stop.
    Gone,
}

fn run(sock: &Path, tx: &Sender<Msg>, woken: &Receiver<()>) {
    loop {
        match session(sock, tx) {
            End::Gone => return,
            End::Down(why) => {
                let changed = std::fs::metadata(sock).and_then(|m| m.modified()).ok();
                if tx.send(Msg::Down(why, changed)).is_err() {
                    return;
                }
            }
        }
        // Until the socket changes; then once, whatever else woke it meanwhile.
        if woken.recv().is_err() {
            return;
        }
        while woken.try_recv().is_ok() {}
    }
}

fn session(sock: &Path, tx: &Sender<Msg>) -> End {
    let quick = Duration::from_secs(10);
    let send = |m: Msg| tx.send(m).map_err(|_| End::Gone);
    let go = || -> Result<(), End> {
        let down = End::Down;
        let tasks = call(sock, "tasks", json!({ "limit": 100 }), quick).map_err(down)?;
        send(Msg::Tasks(tasks.as_array().into_iter().flatten().filter_map(Task::from).collect()))?;
        read_approvals(sock, tx).map_err(down)?;
        read_workers(sock, tx).map_err(down)?;
        // The latest events, for what each running task was last doing, and the cursor.
        let first = call(sock, "events", json!({ "kinds": KINDS, "timeout_s": 0 }), quick).map_err(down)?;
        let mut cursor = first["cursor"].as_i64().unwrap_or(0);
        send(Msg::Events(first["events"].as_array().into_iter().flatten().filter_map(Event::from).collect()))?;
        loop {
            let got = call(sock, "events", json!({ "since": cursor, "kinds": KINDS, "timeout_s": WAIT_S }), Duration::from_secs(WAIT_S + 15))
                .map_err(down)?;
            cursor = got["cursor"].as_i64().unwrap_or(cursor);
            let events: Vec<Event> = got["events"].as_array().into_iter().flatten().filter_map(Event::from).collect();
            if events.is_empty() {
                continue;
            }
            let (tasks, approvals, workers) = follow_up(&events);
            send(Msg::Events(events))?;
            for id in tasks {
                if let Ok(v) = call(sock, "result", json!({ "task": id }), quick)
                    && let Some(t) = Task::from(&v)
                {
                    send(Msg::Task(t))?;
                }
            }
            if approvals {
                read_approvals(sock, tx).map_err(down)?;
            }
            if workers {
                read_workers(sock, tx).map_err(down)?;
            }
        }
    };
    match go() {
        Ok(()) => End::Gone,
        Err(e) => e,
    }
}

/// What a batch of events means to read again: the tasks whose state may have changed, and
/// whether the approvals and the workers may have.
pub fn follow_up(events: &[Event]) -> (Vec<String>, bool, bool) {
    let mut tasks: Vec<String> = Vec::new();
    let (mut approvals, mut workers) = (false, false);
    for e in events {
        // Tool calls and words change no task's state; they only say what it is doing.
        if !matches!(e.kind.as_str(), "tool" | "said" | "note") && !e.task.is_empty() && !tasks.contains(&e.task) {
            tasks.push(e.task.clone());
        }
        if e.kind.starts_with("approval") || e.kind.contains("ask") {
            approvals = true;
        }
        if matches!(e.kind.as_str(), "spawned" | "ready" | "exited") {
            workers = true;
        }
    }
    (tasks, approvals, workers)
}

fn read_approvals(sock: &Path, tx: &Sender<Msg>) -> Result<(), String> {
    let v = call(sock, "approvals", json!({}), Duration::from_secs(10))?;
    let _ = tx.send(Msg::Approvals(v.as_array().into_iter().flatten().filter_map(Approval::from).collect()));
    Ok(())
}

fn read_workers(sock: &Path, tx: &Sender<Msg>) -> Result<(), String> {
    let v = call(sock, "status", json!({}), Duration::from_secs(10))?;
    let _ = tx.send(Msg::Workers(v.as_array().into_iter().flatten().filter_map(Worker::from).collect()));
    Ok(())
}

/// One JSON-RPC call on a connection of its own: the result, or why there is none.
pub fn call(sock: &Path, method: &str, params: Value, wait: Duration) -> Result<Value, String> {
    let mut stream = UnixStream::connect(sock).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => "FleetOS is not running".to_string(),
        _ => format!("Can't reach FleetOS: {e}"),
    })?;
    stream.set_read_timeout(Some(wait)).ok();
    let mut line = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string();
    line.push('\n');
    stream.write_all(line.as_bytes()).map_err(|e| format!("FleetOS: {e}"))?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer).map_err(|e| format!("FleetOS did not answer {method}: {e}"))?;
    if answer.trim().is_empty() {
        return Err("FleetOS closed the connection".into());
    }
    let v: Value = serde_json::from_str(&answer).map_err(|e| format!("FleetOS answered {method} with something unreadable: {e}"))?;
    if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
        let reason = err["data"]["reason"].as_str().unwrap_or_default();
        let message = err["message"].as_str().unwrap_or("error");
        return Err(if reason.is_empty() { message.to_string() } else { format!("{message} ({reason})") });
    }
    Ok(v["result"].clone())
}

/// Unix seconds of an RFC 3339 time (`2026-12-13T09:41:02.123+07:00`).
pub fn unix_time(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, sec) = (n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19)?);
    let mut rest = &s[19..];
    if let Some(frac) = rest.strip_prefix('.') {
        rest = frac.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    let offset = match rest {
        "Z" | "z" | "" => 0,
        o if o.len() == 6 && (o.starts_with('+') || o.starts_with('-')) => {
            let mins = o[1..3].parse::<i64>().ok()? * 60 + o[4..6].parse::<i64>().ok()?;
            if o.starts_with('-') { -mins * 60 } else { mins * 60 }
        }
        _ => return None,
    };
    // Days since 1970-01-01 (Howard Hinnant's days_from_civil).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3600 + mi * 60 + sec - offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_as_unix_seconds() {
        assert_eq!(unix_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_time("2026-12-13T09:41:02.123456Z"), Some(1_797_154_862));
        assert_eq!(unix_time("2026-12-13T16:41:02+07:00"), Some(1_797_154_862));
        assert_eq!(unix_time("2000-02-29T00:00:00Z"), Some(951_782_400));
        assert_eq!(unix_time("yesterday"), None);
    }

    #[test]
    fn tasks_read_leniently() {
        let v = json!({
            "id": "0195", "worker": "claude.fix", "prompt": "fix it", "state": "running",
            "result": null, "repo": "git@github.com:me/codeos.git", "branch": "feat/x",
            "created_at": "1970-01-01T00:01:00Z", "updated_at": "1970-01-01T00:02:00Z", "unknown": 3,
        });
        let t = Task::from(&v).unwrap();
        assert_eq!((t.worker.as_str(), t.state.as_str(), t.result.as_str(), t.branch.as_str()), ("claude.fix", "running", "", "feat/x"));
        assert_eq!((t.created, t.updated), (60, 120));
        assert!(!t.finished());
        assert!(Task::from(&json!({ "worker": "x" })).is_none());
    }

    #[test]
    fn events_say_what_a_worker_is_doing() {
        let e = Event::from(&json!({ "seq": 7, "task": "t", "worker": "w", "kind": "tool", "data": { "name": "Bash", "detail": "cargo\n test" }, "at": "1970-01-01T00:00:05Z" })).unwrap();
        assert_eq!((e.seq, e.at), (7, 5));
        assert_eq!(e.doing().as_deref(), Some("Bash: cargo test"));
        let said = Event { kind: "said".into(), data: json!({ "text": "reading  Slack" }), ..Event::default() };
        assert_eq!(said.doing().as_deref(), Some("said: reading Slack"));
        assert_eq!(Event { kind: "started".into(), ..Event::default() }.doing(), None);
    }

    #[test]
    fn only_state_changes_read_a_task_again() {
        let ev = |task: &str, kind: &str| Event { task: task.into(), kind: kind.into(), ..Event::default() };
        let (tasks, approvals, workers) =
            follow_up(&[ev("a", "tool"), ev("a", "said"), ev("b", "turn_ended"), ev("b", "check"), ev("c", "approval_needed"), ev("", "spawned")]);
        assert_eq!(tasks, vec!["b".to_string(), "c".to_string()]);
        assert!(approvals && workers);
        assert_eq!(follow_up(&[ev("a", "tool")]), (Vec::new(), false, false));
    }

    #[test]
    fn a_missing_socket_says_fleetos_is_not_running() {
        let err = call(Path::new("/nonexistent/fleetosd.sock"), "tasks", json!({}), Duration::from_secs(1)).unwrap_err();
        assert_eq!(err, "FleetOS is not running");
    }

    /// A fleetosd stand-in on a real socket: it answers each call from `answer` by method.
    pub fn serve(dir: &Path, answer: impl Fn(&str, &Value) -> Value + Send + 'static) -> PathBuf {
        let sock = dir.join("fleetosd.sock");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                let mut line = String::new();
                if BufReader::new(&stream).read_line(&mut line).is_err() {
                    continue;
                }
                let req: Value = serde_json::from_str(&line).unwrap_or_default();
                let result = answer(req["method"].as_str().unwrap_or(""), &req["params"]);
                let mut out = json!({ "jsonrpc": "2.0", "id": req["id"], "result": result }).to_string();
                out.push('\n');
                let _ = (&stream).write_all(out.as_bytes());
            }
        });
        sock
    }

    #[test]
    fn the_thread_reads_a_snapshot_then_follows_events() {
        let dir = std::env::temp_dir().join(format!("codeos-fleet-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let calls = std::sync::Arc::new(std::sync::Mutex::new(0));
        let n = calls.clone();
        let sock = serve(&dir, move |method, params| match method {
            "tasks" => json!([{ "id": "t1", "worker": "w", "state": "running" }]),
            "approvals" => json!([]),
            "status" => json!([{ "name": "w", "cwd": "/p" }]),
            "events" if params.get("since").is_none() => json!({ "events": [], "cursor": 4 }),
            "events" => {
                let mut k = n.lock().unwrap();
                *k += 1;
                if *k == 1 {
                    assert_eq!(params["since"], 4);
                    // As fleetosd does: only the kinds asked for, none for an empty list.
                    let asked = |k: &str| params["kinds"].as_array().is_some_and(|a| a.iter().any(|x| x == k));
                    let events: Vec<Value> = ["turn_ended", "unasked_kind"]
                        .iter()
                        .enumerate()
                        .filter(|(_, k)| asked(k))
                        .map(|(i, k)| json!({ "seq": 5 + i, "task": "t1", "worker": "w", "kind": k, "data": {}, "at": "1970-01-01T00:00:00Z" }))
                        .collect();
                    json!({ "events": events, "cursor": 5 })
                } else {
                    std::thread::sleep(Duration::from_millis(200));
                    json!({ "events": [], "cursor": 5 })
                }
            }
            "result" => json!({ "id": "t1", "worker": "w", "state": "done", "result": "ok" }),
            _ => Value::Null,
        });
        let fleet = Fleet::start(sock);
        let mut got = Vec::new();
        while !got.iter().any(|m| matches!(m, Msg::Task(_))) {
            got.push(fleet.rx.recv_timeout(Duration::from_secs(5)).expect("no message"));
        }
        assert!(matches!(&got[0], Msg::Tasks(t) if t[0].state == "running"));
        assert!(got.iter().any(|m| matches!(m, Msg::Workers(w) if w[0].cwd == "/p")));
        assert!(got.iter().any(|m| matches!(m, Msg::Events(e) if e.len() == 1 && e[0].kind == "turn_ended")));
        assert!(matches!(got.last(), Some(Msg::Task(t)) if t.state == "done" && t.result == "ok"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
