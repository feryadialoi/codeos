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
  codeos lsp install <name>...      Install servers: rust go python typescript html java swift bend";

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
            for spec in lsp::SPECS {
                let langs: Vec<&str> = spec.languages.iter().map(|l| l.name()).collect();
                let status = match lsp::command_for(spec, &config.lsp) {
                    Some(cmd) => format!("ready     {}", cmd.join(" ")),
                    None => format!("missing   install: codeos lsp install {}", spec.name),
                };
                println!("{:<12} {:<40} {status}", spec.name, langs.join(", "));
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
                println!("{}: {}", spec.name, spec.install);
                let ok = std::process::Command::new("sh").arg("-c").arg(spec.install).status().is_ok_and(|s| s.success());
                if !ok {
                    eprintln!("{}: install failed", spec.name);
                    failed += 1;
                }
            }
            if failed > 0 { 1 } else { 0 }
        }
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

fn run_rename(target: &str, new_name: &str, dry_run: bool, as_json: bool) -> Result<i32, String> {
    // file:line:column, where the file name itself may contain colons.
    let mut parts = target.rsplitn(3, ':');
    let (col, line, file) = (parts.next(), parts.next(), parts.next());
    let (Some(file), Some(line), Some(col)) = (file, line.and_then(|l| l.parse::<usize>().ok()), col.and_then(|c| c.parse::<usize>().ok()))
    else {
        return Err(format!("{target:?} is not <file>:<line>:<column>"));
    };
    let path = std::fs::canonicalize(file).map_err(|e| format!("{file}: {e}"))?;
    let opened = File::open(&path).map_err(|e| format!("{file}: {e}"))?;
    let language = opened.language.ok_or_else(|| format!("{file}: unknown language"))?;
    let spec = lsp::spec_for(language).ok_or_else(|| format!("no language server for {}", language.name()))?;
    let config = Config::load();
    let command = lsp::command_for(spec, &config.lsp)
        .ok_or_else(|| format!("the {0} language server is not installed: codeos lsp install {0}", spec.name))?;

    // The position as a char index, then the old name under it.
    let text = &opened.text;
    if line == 0 || line > text.len_lines() {
        return Err(format!("line {line} is outside the file"));
    }
    let line_start = text.line_to_char(line - 1);
    let pos = line_start + col.saturating_sub(1).min(text.line(line - 1).len_chars());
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

    let root = project_root(&path);
    let (tx, rx) = lsp::channel_pair();
    let mut server = Server::start(spec, &command, &root, tx).map_err(|e| format!("can't start {}: {e}", command[0]))?;
    let uri = lsp::path_to_uri(&path);
    server.notify(
        "textDocument/didOpen",
        json!({ "textDocument": { "uri": uri, "languageId": lsp::language_id(language), "version": 1, "text": text.to_string() } }),
    );

    // Ask once the server has finished loading: servers report loading as $/progress, and
    // answer "nothing here" or "content modified" before that.
    let started = Instant::now();
    let deadline = started + Duration::from_secs(180);
    let mut progress: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut last_activity = Instant::now();
    let mut asked = false;
    let mut result = None;
    while result.is_none() {
        if Instant::now() > deadline {
            return Err(format!("{} did not answer within 180 s", command[0]));
        }
        let settled = progress.is_empty() && last_activity.elapsed() > Duration::from_millis(1500);
        if server.ready && !asked && settled {
            let position = lsp::to_position(text, pos, server.utf8);
            server.request(
                "textDocument/rename",
                json!({ "textDocument": { "uri": uri }, "position": position, "newName": new_name }),
                Pending::Rename { new_name: new_name.to_string() },
            );
            asked = true;
        }
        let Ok(Incoming { message, .. }) = rx.recv_timeout(Duration::from_millis(200)) else { continue };
        let method = message["method"].as_str().map(String::from);
        match (message.get("id"), method) {
            (Some(id), Some(method)) => server.reply(id, &method, &message["params"]),
            (None, Some(method)) => {
                if method == "$/progress" {
                    last_activity = Instant::now();
                    let token = message["params"]["token"].to_string();
                    match message["params"]["value"]["kind"].as_str() {
                        Some("begin") => {
                            progress.insert(token);
                        }
                        Some("end") => {
                            progress.remove(&token);
                        }
                        _ => {}
                    }
                }
            }
            (Some(id), None) => {
                let Some(pending) = id.as_i64().and_then(|id| server.pending.remove(&id)) else { continue };
                if let Pending::Initialize = pending {
                    server.initialized(&message["result"]);
                    last_activity = Instant::now();
                    continue;
                }
                asked = false;
                // Loading can start after the first answer; answers in the first 20 s that
                // find nothing are asked again once the server settles.
                let early = started.elapsed() < Duration::from_secs(20) || !progress.is_empty();
                if let Some(error) = message.get("error") {
                    let text = error["message"].as_str().unwrap_or("").to_string();
                    if !early && error["code"].as_i64() != Some(-32801) {
                        return Err(format!("{}: {text}", command[0]));
                    }
                    last_activity = Instant::now();
                } else if message["result"].is_null() && early {
                    last_activity = Instant::now();
                } else {
                    result = Some(message["result"].clone());
                }
            }
            _ => {}
        }
    }
    let result = result.unwrap_or(Value::Null);
    let changes = lsp::workspace_edits(&result);
    let edits: usize = changes.iter().map(|(_, e)| e.len()).sum();
    if edits == 0 {
        return Err(format!("{} found nothing to rename at {line}:{col} ({old_name})", command[0]));
    }

    if !dry_run {
        for (file, list) in &changes {
            let mut f = File::open(file).map_err(|e| format!("{}: {e}", file.display()))?;
            lsp::apply_edits(&mut f.text, list, server.utf8);
            f.changed();
            f.save().map_err(|e| format!("{}: {e}", file.display()))?;
        }
    }
    drop(server);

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
            "server": command[0],
            "edits": edits,
            "files": changes.iter().map(|(p, e)| json!({ "path": relative(p), "edits": e.len() })).collect::<Vec<_>>(),
            "leftovers": left.iter().map(|l| json!({ "path": relative(&l.path), "line": l.line, "text": l.text })).collect::<Vec<_>>(),
        });
        println!("{out}");
    } else {
        let mut out = std::io::stdout().lock();
        let verb = if dry_run { "Would rename" } else { "Renamed" };
        let _ = writeln!(out, "{verb} {old_name} → {new_name} with {}: {edits} edits in {} files", command[0], changes.len());
        let width = changes.iter().map(|(p, _)| relative(p).len()).max().unwrap_or(0);
        for (p, e) in &changes {
            let _ = writeln!(out, "  {:<width$}  {}", relative(p), e.len());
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
