//! The background daemon behind `codeos refs`, `def`, `hover`, `calls`, `impact`, `context`, `symbols`,
//! `diagnostics` and the language server half of `verify`: one per project, holding its language servers loaded so a query answers
//! at once instead of starting a server (7 s for rust-analyzer on CodeOS itself).
//!
//! The first query in a project starts it (`codeos lsp daemon <root>`, detached) and asks
//! through a Unix socket in the cache folder; `codeos lsp warm` starts it ahead of time. It
//! keeps each open file fresh from disk and tells the servers what else changed, exits after
//! 15 idle minutes or when the codeos binary is replaced, and `codeos lsp stop` stops them
//! all. `--no-daemon` or `CODEOS_NO_DAEMON=1` runs a query in its own process instead.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::cli::{Sessions, full_path, parse_target, project_root};
use crate::query::{self, Output};

const IDLE: Duration = Duration::from_secs(15 * 60);

/// Where the daemons' sockets and logs live.
pub fn dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("codeos").join("daemons")
}

/// The socket of a project's daemon: short, since socket paths are limited to about 100 bytes.
pub fn socket_for(root: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    root.hash(&mut h);
    dir().join(format!("{:016x}.sock", h.finish()))
}

/// The project of a command's first file argument.
fn root_of(command: &str, a: &query::Args) -> Option<PathBuf> {
    // problems names a folder (the current one by default): the project holding it. A file
    // name below it makes `project_root` start at the folder itself.
    if command == "problems" {
        let dir = full_path(a.positional.first().map_or(".", String::as_str)).ok()?;
        return Some(project_root(&dir.join("_")));
    }
    let first = if command == "edit" { a.positional.get(1)? } else { a.positional.first()? };
    let file = if matches!(command, "refs" | "def" | "typedef" | "impl" | "hover" | "calls" | "impact" | "graph" | "context") { parse_target(first).ok()?.0 } else { first.clone() };
    Some(project_root(&full_path(&file).ok()?))
}

/// Sends one request and reads the reply.
fn request(socket: &Path, req: &Value) -> Option<Value> {
    let mut stream = UnixStream::connect(socket).ok()?;
    stream.write_all(format!("{req}\n").as_bytes()).ok()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).ok()?;
    serde_json::from_str(&line).ok()
}

/// Starts the daemon of `root` unless it runs, and waits up to 5 s for its socket.
fn ensure(root: &Path) -> Option<PathBuf> {
    let socket = socket_for(root);
    if UnixStream::connect(&socket).is_ok() {
        return Some(socket);
    }
    std::fs::create_dir_all(dir()).ok()?;
    let log = std::fs::File::create(socket.with_extension("log")).ok()?;
    let exe = std::env::current_exe().ok()?;
    use std::os::unix::process::CommandExt;
    std::process::Command::new(exe)
        .args(["lsp", "daemon"])
        .arg(root)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(log)
        .process_group(0)
        .spawn()
        .ok()?;
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        if UnixStream::connect(&socket).is_ok() {
            return Some(socket);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

fn local_only(a: &query::Args) -> bool {
    a.local || std::env::var_os("CODEOS_NO_DAEMON").is_some_and(|v| v != "0")
}

/// Asks the project's daemon to answer a command, starting it if needed. None when the
/// command should run here instead (no daemon wanted, or none could be reached).
pub fn ask(command: &str, list: &[String]) -> Option<Result<Output, String>> {
    let a = query::args(list).ok()?;
    if local_only(&a) {
        return None;
    }
    let root = root_of(command, &a)?;
    let socket = ensure(&root)?;
    let cwd = std::env::current_dir().ok()?;
    let reply = request(&socket, &json!({ "command": command, "args": list, "cwd": cwd }))?;
    Some(if reply["ok"] == true {
        Ok(Output { text: reply["text"].as_str().unwrap_or("").to_string(), json: reply["json"].clone() })
    } else {
        Err(reply["error"].as_str().unwrap_or("the daemon failed").to_string())
    })
}

/// `codeos lsp warm [path]`: starts the daemon of the project at `path` (a folder or file)
/// and its servers for the languages found there, without waiting for them to load.
pub fn warm(path: &str) -> Result<String, String> {
    let full = full_path(path)?;
    let files = if full.is_dir() { samples(&full) } else { vec![full.clone()] };
    if files.is_empty() {
        return Err(format!("{path}: no file with a language server"));
    }
    let root = project_root(&files[0]);
    let socket = ensure(&root).ok_or("can't start the daemon")?;
    let reply = request(&socket, &json!({ "command": "warm", "files": files })).ok_or("the daemon did not answer")?;
    if reply["ok"] == true { Ok(reply["text"].as_str().unwrap_or("").to_string()) } else { Err(reply["error"].as_str().unwrap_or("").to_string()) }
}

/// One file for each language server the folder's files need (from its first 2000 files).
fn samples(folder: &Path) -> Vec<PathBuf> {
    let mut by_spec: Vec<(&'static str, PathBuf)> = Vec::new();
    let walk = ignore::WalkBuilder::new(folder).build();
    for entry in walk.flatten().take(2000) {
        let path = entry.path();
        let Some(spec) = crate::syntax::Language::detect(path).and_then(crate::lsp::spec_for) else { continue };
        if entry.file_type().is_some_and(|t| t.is_file()) && !by_spec.iter().any(|(s, _)| *s == spec.name) {
            by_spec.push((spec.name, path.to_path_buf()));
        }
    }
    by_spec.into_iter().map(|(_, p)| p).collect()
}

/// `codeos lsp stop`: stops every daemon; how many.
pub fn stop_all() -> usize {
    let Ok(entries) = std::fs::read_dir(dir()) else { return 0 };
    let mut stopped = 0;
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "sock") {
            if request(&p, &json!({ "command": "stop" })).is_some() {
                stopped += 1;
            }
            let _ = std::fs::remove_file(&p);
        }
    }
    stopped
}

/// `codeos lsp daemon <root>`: serves the project until idle.
pub fn serve(root: &Path) -> i32 {
    let socket = socket_for(root);
    let _ = std::fs::create_dir_all(dir());
    serve_at(&socket)
}

/// The modification time of the running binary: a new install ends the daemon.
fn exe_stamp() -> Option<std::time::SystemTime> {
    std::fs::metadata(std::env::current_exe().ok()?).and_then(|m| m.modified()).ok()
}

pub fn serve_at(socket: &Path) -> i32 {
    // Another daemon already serves it.
    if UnixStream::connect(socket).is_ok() {
        return 0;
    }
    let _ = std::fs::remove_file(socket);
    let Ok(listener) = UnixListener::bind(socket) else {
        eprintln!("codeos daemon: can't listen on {}", socket.display());
        return 1;
    };
    if listener.set_nonblocking(true).is_err() {
        return 1;
    }
    let born = exe_stamp();
    let mut sessions = Sessions::default();
    let mut last = Instant::now();
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                last = Instant::now();
                if !handle(stream, &mut sessions) {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                // Keep up with the servers between requests (progress, diagnostics).
                for s in &mut sessions.list {
                    s.drain();
                }
                if last.elapsed() > IDLE || exe_stamp() != born {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => break,
        }
    }
    let _ = std::fs::remove_file(socket);
    0
}

/// Answers one connection; false when the daemon should stop.
fn handle(stream: UnixStream, sessions: &mut Sessions) -> bool {
    let _ = stream.set_nonblocking(false);
    let mut reader = BufReader::new(&stream);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return true;
    }
    let req: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
    let command = req["command"].as_str().unwrap_or("");
    let (keep, reply) = match command {
        "stop" => (false, json!({ "ok": true })),
        "warm" => {
            let mut started = Vec::new();
            let mut error = None;
            for f in req["files"].as_array().into_iter().flatten().filter_map(|f| f.as_str()) {
                let path = PathBuf::from(f);
                match sessions.for_path(&path).and_then(|s| s.doc(&path).map(|_| s.program.clone())) {
                    Ok(program) => started.push(program),
                    Err(e) => error = Some(e),
                }
            }
            match error {
                Some(e) if started.is_empty() => (true, json!({ "ok": false, "error": e })),
                _ => (true, json!({ "ok": true, "text": format!("Warming {}", started.join(", ")) })),
            }
        }
        _ => {
            if let Some(cwd) = req["cwd"].as_str()
                && std::env::current_dir().ok().as_deref() != Some(Path::new(cwd))
            {
                let _ = std::env::set_current_dir(cwd);
            }
            let list: Vec<String> = req["args"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(String::from)).collect();
            let result = query::args(&list).and_then(|a| query::answer(command, &a, sessions));
            match result {
                Ok(out) => (true, json!({ "ok": true, "text": out.text, "json": out.json })),
                Err(e) => (true, json!({ "ok": false, "error": e })),
            }
        }
    };
    let mut w = &stream;
    let _ = w.write_all(format!("{reply}\n").as_bytes());
    keep
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_daemon_answers_over_its_socket_and_stops() {
        let dir = std::env::temp_dir().join(format!("cd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("t.sock");
        let s = socket.clone();
        let server = std::thread::spawn(move || serve_at(&s));
        while UnixStream::connect(&socket).is_err() {
            std::thread::sleep(Duration::from_millis(10));
        }
        // A file with no language server: the error comes back through the socket.
        let txt = dir.join("notes.txt");
        std::fs::write(&txt, "hello\n").unwrap();
        let cwd = std::env::current_dir().unwrap();
        let reply = request(&socket, &json!({ "command": "symbols", "args": [txt], "cwd": cwd })).unwrap();
        assert_eq!(reply["ok"], false);
        assert!(reply["error"].as_str().unwrap().contains("unknown language"), "{reply}");
        // A second daemon on the same socket leaves at once.
        assert_eq!(serve_at(&socket), 0);
        assert_eq!(request(&socket, &json!({ "command": "stop" })).unwrap()["ok"], true);
        assert_eq!(server.join().unwrap(), 0);
        assert!(!socket.exists());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn sockets_are_short_and_per_project() {
        let a = socket_for(Path::new("/work/a"));
        assert_ne!(a, socket_for(Path::new("/work/b")));
        assert_eq!(a, socket_for(Path::new("/work/a")));
        assert!(a.file_name().unwrap().len() < 30);
    }
}
