//! Commands that run without the editor: `codeos lsp status|install` and `codeos rename`,
//! which lets an AI agent rename a symbol through the language server and see what is left.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::config::Config;
use crate::file::File;
use crate::lsp::{self, Incoming, Pending, Server};

pub const LSP_USAGE: &str = "\
Usage:
  codeos lsp status                 Show which language servers are ready
  codeos lsp install <name>...      Install servers: rust go python typescript html java swift bend
  codeos lsp warm [path]            Start the project's servers in the background for queries
  codeos lsp stop                   Stop every background server";

pub const RENAME_USAGE: &str = "\
Usage: codeos rename <file>:<line>:<column> <new-name> [--dry-run] [--json]

Renames the symbol at a position (line and column count from 1) through the file's
language server, in every file that refers to it. Afterwards it lists mentions of the old
name the server did not change (comments, docs, strings), so nothing is left behind silently.

  --dry-run   Show the edits, change nothing
  --json      Print the result as JSON";

pub fn lsp(args: &[String]) -> i32 {
    let config = Config::load();
    match args.first().map(String::as_str) {
        Some("status") | None => {
            for spec in lsp::specs() {
                let langs: Vec<&str> = spec.languages.iter().map(|l| l.name()).collect();
                let status = match lsp::command_for(spec, &config.lsp) {
                    Some(cmd) => format!("ready     {}", cmd.join(" ")),
                    None => format!("missing   install: codeos lsp install {}", spec.name),
                };
                println!("{:<12} {:<40} {status}", spec.name, langs.join(", "));
            }
            for problem in &config.problems {
                eprintln!("config.toml: {problem}");
            }
            0
        }
        Some("install") => {
            if args.len() < 2 {
                eprintln!("{LSP_USAGE}");
                return 2;
            }
            let mut failed = 0;
            for name in &args[1..] {
                let Some(spec) = lsp::spec_named(name) else {
                    eprintln!("codeos: no language server named {name:?}");
                    failed += 1;
                    continue;
                };
                if lsp::command_for(spec, &HashMap::new()).is_some() {
                    println!("{}: already installed", spec.name);
                    continue;
                }
                if spec.install.is_empty() {
                    eprintln!("{}: no install command; add install = \"...\" to [lsp.{}] in config.toml", spec.name, spec.name);
                    failed += 1;
                    continue;
                }
                println!("{}: {}", spec.name, spec.install);
                let ok = std::process::Command::new("sh").arg("-c").arg(spec.install).status().is_ok_and(|s| s.success());
                if !ok {
                    eprintln!("{}: install failed", spec.name);
                    failed += 1;
                }
            }
            if failed > 0 { 1 } else { 0 }
        }
        Some("warm") => match crate::daemon::warm(args.get(1).map(String::as_str).unwrap_or(".")) {
            Ok(text) => {
                println!("{text}");
                0
            }
            Err(e) => {
                eprintln!("codeos lsp warm: {e}");
                1
            }
        },
        Some("stop") => {
            println!("Stopped {} background servers", crate::daemon::stop_all());
            0
        }
        // Started by queries; not for people.
        Some("daemon") => match args.get(1) {
            Some(root) => crate::daemon::serve(Path::new(root)),
            None => 2,
        },
        Some(other) => {
            eprintln!("codeos lsp: unknown command {other:?}\n\n{LSP_USAGE}");
            2
        }
    }
}

/// The project folder of a file: the nearest folder with a project marker, else the cwd.
pub fn project_root(file: &Path) -> PathBuf {
    const MARKERS: &[&str] = &[
        "Cargo.toml",
        "go.mod",
        "package.json",
        "pyproject.toml",
        "setup.py",
        "pom.xml",
        "build.gradle",
        "Package.swift",
        ".git",
    ];
    let mut dir = file.parent();
    while let Some(d) = dir {
        if MARKERS.iter().any(|m| d.join(m).exists()) {
            return d.to_path_buf();
        }
        dir = d.parent();
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

struct Leftover {
    path: PathBuf,
    line: usize,
    text: String,
}

/// Whole-word mentions of `name` in the project's text files.
fn leftovers(root: &Path, name: &str) -> Vec<Leftover> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = Vec::new();
    let walk = ignore::WalkBuilder::new(root).hidden(false).require_git(false).build();
    for entry in walk.flatten() {
        let path = entry.path();
        if !entry.file_type().is_some_and(|t| t.is_file()) || path.components().any(|c| c.as_os_str() == ".git") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        for (i, line) in text.lines().enumerate() {
            let found = line.match_indices(name).any(|(at, _)| {
                let before = line[..at].chars().next_back();
                let after = line[at + name.len()..].chars().next();
                !before.is_some_and(is_word) && !after.is_some_and(is_word)
            });
            if found {
                out.push(Leftover { path: path.to_path_buf(), line: i + 1, text: line.trim().to_string() });
            }
        }
    }
    out
}

pub fn rename(args: &[String]) -> i32 {
    let mut dry_run = false;
    let mut as_json = false;
    let mut positional = Vec::new();
    for a in args {
        match a.as_str() {
            "--dry-run" => dry_run = true,
            "--json" => as_json = true,
            "-h" | "--help" => {
                println!("{RENAME_USAGE}");
                return 0;
            }
            _ => positional.push(a.clone()),
        }
    }
    let [target, new_name] = positional.as_slice() else {
        eprintln!("{RENAME_USAGE}");
        return 2;
    };
    match run_rename(target, new_name, dry_run, as_json) {
        Ok(code) => code,
        Err(e) => {
            if as_json {
                println!("{}", json!({ "ok": false, "error": e }));
            } else {
                eprintln!("codeos rename: {e}");
            }
            1
        }
    }
}

/// A position argument: `<file>:<line>:<column>`, where the file name may hold colons.
pub fn parse_target(target: &str) -> Result<(String, usize, usize), String> {
    let mut parts = target.rsplitn(3, ':');
    let (col, line, file) = (parts.next(), parts.next(), parts.next());
    match (file, line.and_then(|l| l.parse::<usize>().ok()), col.and_then(|c| c.parse::<usize>().ok())) {
        (Some(file), Some(line), Some(col)) => Ok((file.to_string(), line, col)),
        _ => Err(format!("{target:?} is not <file>:<line>:<column>")),
    }
}

/// A language server started without the editor, for `codeos refs` and the like: it opens
/// files, waits for the server to finish loading, and asks. One command makes one; the
/// background daemon (`src/daemon.rs`) keeps them for later commands, so a session also
/// notices files that changed on disk since it last looked.
pub struct Session {
    server: Server,
    rx: std::sync::mpsc::Receiver<Incoming>,
    pub program: String,
    pub root: PathBuf,
    /// The server's name, such as rust or go: files for one server share a session.
    pub spec: &'static str,
    /// Every file opened in the server: its text, version and modification stamp.
    docs: HashMap<PathBuf, Doc>,
    started: Instant,
    /// Servers report loading as $/progress; asking before it ends gets "nothing here".
    progress: std::collections::HashSet<String>,
    last_activity: Instant,
    /// Pushed diagnostics, by file, as the server sent them.
    pub pushed: HashMap<PathBuf, Vec<Value>>,
    /// The project's files and their modification times, to tell the server what changed.
    seen: Option<HashMap<PathBuf, std::time::SystemTime>>,
    /// Changes were sent that the server has not been seen to check yet.
    unchecked: bool,
    /// Edits the server asked us to apply (workspace/applyEdit), such as the ones a code
    /// action's command makes; `call` leaves them here for the caller (src/actions.rs).
    pub applied: Vec<Value>,
}

/// An opened file: its text, the version the server has, and its stamp on disk.
type Doc = (ropey::Rope, i32, Option<(std::time::SystemTime, u64)>);

/// Progress titles that report a state rather than work: gopls opens "Error loading
/// workspace" when the project cannot load (a go.mod that does not parse) and closes it only
/// once that is fixed, having already sent the error as a diagnostic. Waiting for it to end
/// would wait for the user's fix.
const STATUS_TITLES: &[&str] = &["Error loading workspace"];

/// Whether a `$/progress` begin is work to wait for, not a standing status.
fn is_loading(begin: &Value) -> bool {
    !STATUS_TITLES.contains(&begin["title"].as_str().unwrap_or(""))
}

/// The language and server spec of a file.
fn spec_of(path: &Path) -> Result<(crate::syntax::Language, &'static lsp::Spec), String> {
    let language = crate::syntax::Language::detect(path).ok_or_else(|| format!("{}: unknown language", path.display()))?;
    let spec = lsp::spec_for(language).ok_or_else(|| format!("no language server for {}", language.name()))?;
    Ok((language, spec))
}

/// A 1-based line and column of `text` as a char index, checked.
pub fn char_at(text: &ropey::Rope, line: usize, col: usize) -> Result<usize, String> {
    if line == 0 || line > text.len_lines() {
        return Err(format!("line {line} is outside the file"));
    }
    Ok(text.line_to_char(line - 1) + col.saturating_sub(1).min(text.line(line - 1).len_chars()))
}

impl Session {
    /// Starts the server for the language and project of `path` (a full path).
    pub fn start(path: &Path) -> Result<Session, String> {
        let (_, spec) = spec_of(path)?;
        let config = Config::load();
        let command = lsp::command_for(spec, &config.lsp)
            .ok_or_else(|| format!("the {0} language server is not installed: codeos lsp install {0}", spec.name))?;
        let root = project_root(path);
        let (tx, rx) = lsp::channel_pair();
        let server = Server::start(spec, &command, &root, tx).map_err(|e| format!("can't start {}: {e}", command[0]))?;
        Ok(Session {
            server,
            rx,
            program: command[0].clone(),
            root,
            spec: spec.name,
            docs: HashMap::new(),
            started: Instant::now(),
            progress: Default::default(),
            last_activity: Instant::now(),
            pushed: HashMap::new(),
            seen: None,
            unchecked: true,
            applied: Vec::new(),
        })
    }

    /// Whether `path` belongs to this session's server and project.
    pub fn serves(&self, path: &Path) -> bool {
        spec_of(path).is_ok_and(|(_, s)| s.name == self.spec) && project_root(path) == self.root
    }

    /// The text of `path` as the server has it: opened on first use, and sent again when the
    /// file changed on disk since.
    pub fn doc(&mut self, path: &Path) -> Result<ropey::Rope, String> {
        let stamp = crate::file::stamp(path);
        if let Some((text, _, seen)) = self.docs.get(path)
            && *seen == stamp
        {
            return Ok(text.clone());
        }
        let opened = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let (language, _) = spec_of(path)?;
        let uri = lsp::path_to_uri(path);
        let full = opened.text.to_string();
        match self.docs.get(path) {
            None => {
                self.server.notify(
                    "textDocument/didOpen",
                    json!({ "textDocument": { "uri": uri, "languageId": lsp::language_id(language), "version": 1, "text": full } }),
                );
                self.docs.insert(path.to_path_buf(), (opened.text.clone(), 1, stamp));
            }
            Some((_, version, _)) => {
                let version = version + 1;
                self.server.notify(
                    "textDocument/didChange",
                    json!({ "textDocument": { "uri": uri, "version": version }, "contentChanges": [{ "text": full }] }),
                );
                // A change on disk is a save: servers run their full check (cargo check) on it.
                self.server.notify("textDocument/didSave", json!({ "textDocument": { "uri": uri }, "text": full }));
                self.docs.insert(path.to_path_buf(), (opened.text.clone(), version, stamp));
                // The server re-checks: wait for it as for loading.
                self.last_activity = Instant::now();
                self.unchecked = true;
            }
        }
        Ok(opened.text)
    }

    /// Tells the server which of the project's files were created, changed or deleted since
    /// it last looked (workspace/didChangeWatchedFiles), as an editor's file watcher would.
    /// The first call only takes stock. Open files are kept fresh by `doc` instead.
    pub fn sync_files(&mut self) {
        let mut now = HashMap::new();
        let walk = ignore::WalkBuilder::new(&self.root).hidden(false).require_git(false).build();
        for entry in walk.flatten() {
            if entry.file_type().is_some_and(|t| t.is_file())
                // Build output (cargo check writes target/ after every check) is no change.
                && !entry.path().strip_prefix(&self.root).unwrap_or(entry.path()).components().any(|c| matches!(c.as_os_str().to_str(), Some(".git" | "target" | "node_modules")))
                && let Some(m) = entry.metadata().ok().and_then(|m| m.modified().ok())
            {
                now.insert(entry.path().to_path_buf(), m);
            }
        }
        if let Some(before) = &self.seen {
            let mut changes = Vec::new();
            for (p, m) in &now {
                match before.get(p) {
                    None => changes.push((p, 1)),
                    Some(old) if old != m => changes.push((p, 2)),
                    _ => {}
                }
            }
            for p in before.keys().filter(|p| !now.contains_key(*p)) {
                changes.push((p, 3));
            }
            if !changes.is_empty() {
                let list: Vec<Value> = changes.iter().map(|(p, t)| json!({ "uri": lsp::path_to_uri(p), "type": t })).collect();
                self.server.notify("workspace/didChangeWatchedFiles", json!({ "changes": list }));
                self.last_activity = Instant::now();
                self.unchecked = true;
            }
        }
        self.seen = Some(now);
    }

    /// Waits until the server has answered initialize and loaded the project, as `ask` does
    /// before asking.
    pub fn loaded(&mut self) -> Result<(), String> {
        let since = Instant::now();
        loop {
            self.deadline_passed(since)?;
            let warm = self.started.elapsed() > Duration::from_secs(20);
            if if warm { self.server.ready && self.progress.is_empty() } else { self.settled(Duration::from_millis(1500)) } {
                return Ok(());
            }
            self.pump(Duration::from_millis(200));
        }
    }

    /// Waits until the server has answered initialize, so `capabilities` is known; unlike
    /// `loaded` it does not wait for the project to finish loading.
    pub fn initialized(&mut self) -> Result<(), String> {
        let since = Instant::now();
        while !self.server.ready {
            self.deadline_passed(since)?;
            self.pump(Duration::from_millis(200));
        }
        Ok(())
    }

    /// What the server said it can do, in its answer to initialize.
    pub fn capabilities(&self) -> &Value {
        &self.server.capabilities
    }

    /// Whether the server answers textDocument/diagnostic (pull) as well as pushing.
    pub fn pulls_diagnostics(&self) -> bool {
        !self.server.capabilities["diagnosticProvider"].is_null()
    }

    /// Whether the server has loaded and been quiet for `quiet`.
    fn settled(&self, quiet: Duration) -> bool {
        self.server.ready && self.progress.is_empty() && self.last_activity.elapsed() > quiet
    }

    /// Handles what the server sent while nobody asked (between daemon requests).
    pub fn drain(&mut self) {
        while self.pump(Duration::ZERO).is_some() {}
    }

    /// Reads one message, waiting up to `wait`, and handles what is not an answer (progress,
    /// the server's own requests, diagnostics). Answers come back with what they were for;
    /// `Some(None)` means a message that was handled.
    fn pump(&mut self, wait: Duration) -> Option<Option<(Pending, Value)>> {
        let message = match self.rx.recv_timeout(wait) {
            Ok(Incoming { message, .. }) => message,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => return None,
            // The server's output closed: wait as asked rather than spin; the caller's
            // deadline check says why it stopped.
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                std::thread::sleep(wait);
                return None;
            }
        };
        let method = message["method"].as_str().map(String::from);
        match (message.get("id"), method) {
            (Some(id), Some(method)) if method == "workspace/applyEdit" => {
                self.applied.push(message["params"]["edit"].clone());
                self.server.respond(id, json!({ "applied": true }));
            }
            (Some(id), Some(method)) => self.server.reply(id, &method, &message["params"]),
            (None, Some(method)) => match method.as_str() {
                "$/progress" => {
                    self.last_activity = Instant::now();
                    let token = message["params"]["token"].to_string();
                    match message["params"]["value"]["kind"].as_str() {
                        Some("begin") if is_loading(&message["params"]["value"]) => {
                            self.progress.insert(token);
                        }
                        Some("end") => {
                            self.progress.remove(&token);
                        }
                        _ => {}
                    }
                }
                "textDocument/publishDiagnostics" => {
                    self.last_activity = Instant::now();
                    if let Some(path) = message["params"]["uri"].as_str().and_then(lsp::uri_to_path) {
                        let list = message["params"]["diagnostics"].as_array().cloned().unwrap_or_default();
                        self.pushed.insert(path, list);
                    }
                }
                _ => {}
            },
            (Some(id), None) => {
                let Some(pending) = id.as_i64().and_then(|id| self.server.pending.remove(&id)) else { return Some(None) };
                if let Pending::Initialize = pending {
                    self.server.initialized(&message["result"]);
                    self.last_activity = Instant::now();
                    return Some(None);
                }
                return Some(Some((pending, message)));
            }
            _ => {}
        }
        Some(None)
    }

    fn deadline_passed(&mut self, since: Instant) -> Result<(), String> {
        if let Some(why) = self.server.exited() {
            return Err(format!("{} {why}", self.program));
        }
        if since.elapsed() > Duration::from_secs(180) {
            return Err(format!("{} did not answer within 180 s", self.program));
        }
        Ok(())
    }

    /// Waits until the server has loaded and been quiet for `quiet`, when it is starting or
    /// has changes to check; a warm server with nothing new answers from what it has.
    pub fn settle(&mut self, quiet: Duration) -> Result<(), String> {
        if !self.unchecked && self.server.ready && self.progress.is_empty() {
            return Ok(());
        }
        let since = Instant::now();
        while !self.settled(quiet) {
            self.deadline_passed(since)?;
            self.pump(Duration::from_millis(200));
        }
        self.unchecked = false;
        Ok(())
    }

    /// Asks once the server has loaded. Answers in the server's first 20 s (or while it loads)
    /// that find nothing or fail are asked again once it settles. `params` gets whether
    /// positions count UTF-8 bytes.
    pub fn ask(&mut self, method: &str, params: impl Fn(bool) -> Value, pending: impl Fn() -> Pending) -> Result<Value, String> {
        let since = Instant::now();
        let mut asked = false;
        loop {
            self.deadline_passed(since)?;
            // While a server starts it answers "nothing here" until it has loaded, so wait for
            // it to go quiet; a warm one (in the daemon) is asked at once, and a change it has
            // not taken in yet comes back as "content modified" and is asked again.
            let warm = self.started.elapsed() > Duration::from_secs(20);
            let ready = if warm { self.server.ready && self.progress.is_empty() } else { self.settled(Duration::from_millis(1500)) };
            if !asked && ready {
                let p = params(self.server.utf8);
                self.server.request(method, p, pending());
                asked = true;
            }
            let Some(Some((_, message))) = self.pump(Duration::from_millis(200)) else { continue };
            asked = false;
            let early = self.started.elapsed() < Duration::from_secs(20) || !self.progress.is_empty();
            if let Some(error) = message.get("error") {
                let text = error["message"].as_str().unwrap_or("").to_string();
                if !early && error["code"].as_i64() != Some(-32801) {
                    return Err(format!("{}: {text}", self.program));
                }
                self.last_activity = Instant::now();
            } else if message["result"].is_null() && early {
                self.last_activity = Instant::now();
            } else {
                return Ok(message["result"].clone());
            }
        }
    }

    /// Sends one request once the server has settled and returns its answer, whatever it is:
    /// an empty answer is an answer, and the request is never sent twice (`ask` sends again
    /// while a server loads, which would run a command twice).
    pub fn call(&mut self, method: &str, params: Value, pending: Pending) -> Result<Value, String> {
        self.settle(Duration::from_millis(1500))?;
        let since = Instant::now();
        self.server.request(method, params, pending);
        loop {
            self.deadline_passed(since)?;
            let Some(Some((_, message))) = self.pump(Duration::from_millis(200)) else { continue };
            if let Some(error) = message.get("error") {
                return Err(format!("{}: {}", self.program, error["message"].as_str().unwrap_or("the request failed")));
            }
            return Ok(message["result"].clone());
        }
    }

    /// Every opened file's text, to turn positions into lines.
    pub fn texts(&self) -> HashMap<PathBuf, ropey::Rope> {
        self.docs.iter().map(|(p, (t, _, _))| (p.clone(), t.clone())).collect()
    }

    pub fn utf8(&self) -> bool {
        self.server.utf8
    }

    pub fn shows(&self, p: &Path) -> String {
        p.strip_prefix(&self.root).unwrap_or(p).display().to_string()
    }
}

/// The sessions of one process: one per language server and project, made on first use.
#[derive(Default)]
pub struct Sessions {
    pub list: Vec<Session>,
}

impl Sessions {
    /// The session for `path` (a full path), started if there is none yet.
    pub fn for_path(&mut self, path: &Path) -> Result<&mut Session, String> {
        // A server that stopped (crashed, or was stopped from outside) starts again.
        self.list.retain_mut(|s| s.server.exited().is_none());
        let i = match self.list.iter().position(|s| s.serves(path)) {
            Some(i) => i,
            None => {
                self.list.push(Session::start(path)?);
                self.list.len() - 1
            }
        };
        let s = &mut self.list[i];
        s.sync_files();
        Ok(s)
    }
}

/// A file argument as a full path.
pub fn full_path(file: &str) -> Result<PathBuf, String> {
    std::fs::canonicalize(file).map_err(|e| format!("{file}: {e}"))
}

fn run_rename(target: &str, new_name: &str, dry_run: bool, as_json: bool) -> Result<i32, String> {
    let (file, line, col) = parse_target(target)?;
    let path = full_path(&file)?;
    let mut session = Session::start(&path)?;
    let text = session.doc(&path)?;
    let pos = char_at(&text, line, col)?;

    // The old name under the position.
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let (mut a, mut b) = (pos, pos);
    while a > 0 && is_word(text.char(a - 1)) {
        a -= 1;
    }
    while b < text.len_chars() && is_word(text.char(b)) {
        b += 1;
    }
    if a == b {
        return Err(format!("no name at {line}:{col}"));
    }
    let old_name = text.slice(a..b).to_string();
    let uri = lsp::path_to_uri(&path);
    let result = session.ask(
        "textDocument/rename",
        |utf8| json!({ "textDocument": { "uri": uri }, "position": lsp::to_position(&text, pos, utf8), "newName": new_name }),
        || Pending::Rename { new_name: new_name.to_string() },
    )?;
    let root = session.root.clone();
    let utf8 = session.utf8();
    let program = session.program.clone();
    let mut changes = lsp::workspace_edits(&result);
    let file_ops = lsp::file_operations(&result);
    // A file the rename moves: the server gives the edits that follow it (a module's `mod`
    // line and paths, from rust-analyzer) when asked about the move, as for `codeos mv`.
    let will_rename = session.capabilities()["workspace"]["fileOperations"]["willRename"].clone();
    for op in &file_ops {
        if let lsp::FileOp::Rename(from, to) = op
            && crate::mv::wants(&will_rename, from, from.is_dir())
        {
            let p = crate::mv::params(from, to);
            let pending = || Pending::WillRename { from: from.clone(), to: to.clone(), input: to.display().to_string() };
            let moved = session.ask("workspace/willRenameFiles", |_| p.clone(), pending)?;
            for (path, list) in lsp::workspace_edits(&moved) {
                match changes.iter_mut().find(|(p, _)| *p == path) {
                    Some((_, existing)) => existing.extend(list),
                    None => changes.push((path, list)),
                }
            }
        }
    }
    changes.retain(|(_, list)| !list.is_empty());
    let edits: usize = changes.iter().map(|(_, e)| e.len()).sum();
    if edits == 0 && file_ops.is_empty() {
        return Err(format!("{} found nothing to rename at {line}:{col} ({old_name})", program));
    }

    if !dry_run {
        lsp::apply_file_operations(&file_ops, true).map_err(|e| e.to_string())?;
        for (file, list) in &changes {
            let mut f = File::open(file).map_err(|e| format!("{}: {e}", file.display()))?;
            lsp::apply_edits(&mut f.text, list, utf8);
            f.changed();
            f.save().map_err(|e| format!("{}: {e}", file.display()))?;
        }
        lsp::apply_file_operations(&file_ops, false).map_err(|e| e.to_string())?;
    }
    // Files the rename moved, as `from → to`, shown after the edited files.
    let moves: Vec<(PathBuf, PathBuf)> = file_ops
        .iter()
        .filter_map(|op| if let lsp::FileOp::Rename(a, b) = op { Some((a.clone(), b.clone())) } else { None })
        .collect();
    drop(session);

    let relative = |p: &Path| p.strip_prefix(&root).unwrap_or(p).display().to_string();
    // After a real rename every mention left is one the server did not change. In a dry
    // run the files are unchanged, so leftovers are mentions not in the edits.
    let edited_lines: Vec<(PathBuf, usize)> = changes
        .iter()
        .flat_map(|(p, list)| list.iter().map(move |e| (p.clone(), e.start["line"].as_u64().unwrap_or(0) as usize + 1)))
        .collect();
    let left: Vec<Leftover> = if old_name == new_name {
        Vec::new()
    } else {
        leftovers(&root, &old_name)
            .into_iter()
            .filter(|l| !dry_run || !edited_lines.contains(&(l.path.clone(), l.line)))
            .collect()
    };

    if as_json {
        let out = json!({
            "ok": true,
            "dry_run": dry_run,
            "old_name": old_name,
            "new_name": new_name,
            "server": program,
            "edits": edits,
            "files": changes.iter().map(|(p, e)| json!({ "path": relative(p), "edits": e.len() })).collect::<Vec<_>>(),
            "moved": moves.iter().map(|(a, b)| json!({ "from": relative(a), "to": relative(b) })).collect::<Vec<_>>(),
            "leftovers": left.iter().map(|l| json!({ "path": relative(&l.path), "line": l.line, "text": l.text })).collect::<Vec<_>>(),
        });
        println!("{out}");
    } else {
        let mut out = std::io::stdout().lock();
        let verb = if dry_run { "Would rename" } else { "Renamed" };
        let _ = writeln!(out, "{verb} {old_name} → {new_name} with {}: {edits} edits in {} files", program, changes.len());
        let width = changes.iter().map(|(p, _)| relative(p).len()).max().unwrap_or(0);
        for (p, e) in &changes {
            let _ = writeln!(out, "  {:<width$}  {}", relative(p), e.len());
        }
        for (a, b) in &moves {
            let verb = if dry_run { "would move to" } else { "moved to" };
            let _ = writeln!(out, "  {} {verb} {}", relative(a), relative(b));
        }
        if !left.is_empty() {
            let _ = writeln!(out, "Not renamed: {} mentions the language server does not track", left.len());
            for l in &left {
                let _ = writeln!(out, "  {}:{}  {}", relative(&l.path), l.line, l.text);
            }
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_standing_error_status_is_not_loading() {
        assert!(is_loading(&json!({ "kind": "begin", "title": "Setting up workspace" })));
        assert!(!is_loading(&json!({ "kind": "begin", "title": "Error loading workspace", "message": "go.mod:5: ..." })));
    }
}
