//! A language server for Karate feature files: `codeos karate-server`. Karate has no
//! language server of its own, so this one answers what its files need most:
//!
//! - Go to Definition: the file a `read('...')`, `call read('...@tag')`, `karate.call(...)`
//!   or `callSingle(...)` names (`classpath:`, `this:`, `file:` or relative), at the tagged
//!   scenario; a variable's `* def` (or Examples column); a `karate-config.js` key.
//! - Hover: where such a path leads and the scenarios there; a variable's `def` line.
//! - Completion: Karate's verbs at the start of a step, the file's variables, the config's
//!   keys and Karate's own names; paths inside `read('`; tags after `.feature@`.
//! - Diagnostics: a path that leads nowhere, a tag the called feature does not have.
//! - References: a variable's uses in the file; on the `Feature:` line, every file that
//!   reads or calls this one.
//!
//! Columns are bytes (it answers `positionEncoding: utf-8`).

use std::collections::HashMap;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::gherkin::{BUILTINS, SETTERS, VERBS};
use crate::lsp::{path_to_uri, read_message, uri_to_path};

/// The calls whose first argument, a quoted path, is a file Karate reads.
const CALLS: &[&str] = &["read", "readAsString", "call", "callonce", "callSingle"];

/// How a step can begin.
const STEPS: &[&str] = &["Given ", "When ", "Then ", "And ", "But ", "* "];

/// Files a path inside `read('` is offered from.
const READABLE: &[&str] = &["feature", "json", "js", "csv", "yaml", "yml", "txt", "xml", "graphql", "gql", "html", "pdf", "png", "jpg"];

/// A path written in a read or a call: its line, its bytes in the line, and what it says.
#[derive(Debug, PartialEq)]
pub struct Ref {
    pub line: usize,
    pub start: usize,
    pub end: usize,
    pub spec: String,
}

/// Every literal path read or called in `text`. A path joined to something else
/// (`read('a' + b)`) is left out: only its first piece is written.
pub fn refs(text: &str) -> Vec<Ref> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.trim_start().starts_with('#') {
            continue;
        }
        let b = line.as_bytes();
        let mut i = 0;
        while let Some(p) = line[i..].find('(') {
            let open = i + p;
            i = open + 1;
            let name_start = run_start(&line[..open], |c| c.is_alphanumeric() || c == '_');
            if !CALLS.contains(&&line[name_start..open]) {
                continue;
            }
            let mut q = open + 1;
            while q < b.len() && b[q] == b' ' {
                q += 1;
            }
            let Some(&quote) = b.get(q).filter(|c| **c == b'\'' || **c == b'"') else { continue };
            let Some(len) = line[q + 1..].find(quote as char) else { continue };
            let (start, end) = (q + 1, q + 1 + len);
            if line[end + 1..].trim_start().starts_with('+') {
                continue;
            }
            out.push(Ref { line: n, start, end, spec: line[start..end].to_string() });
        }
    }
    out
}

/// A path and the tag after it: `a.feature@smoke` is (`a.feature`, `smoke`).
pub fn split(spec: &str) -> (&str, Option<&str>) {
    match spec.find(".feature@") {
        Some(i) => (&spec[..i + 8], Some(&spec[i + 9..])),
        None => (spec, None),
    }
}

/// The project a feature file is in: the nearest folder with a Maven or Gradle build, else
/// the nearest git repository, else the file's folder.
pub fn project_root(file: &Path) -> PathBuf {
    let dir = file.parent().unwrap_or(Path::new("."));
    let has = |d: &Path, names: &[&str]| names.iter().any(|n| d.join(n).exists());
    dir.ancestors()
        .find(|d| has(d, &["pom.xml", "build.gradle", "build.gradle.kts"]))
        .or_else(|| dir.ancestors().find(|d| has(d, &[".git"])))
        .unwrap_or(dir)
        .to_path_buf()
}

/// Where `classpath:` paths are looked for: Maven's and Gradle's source and resource folders,
/// or the project itself when it has none (Karate's standalone runner).
pub fn classpath_dirs(root: &Path) -> Vec<PathBuf> {
    let dirs: Vec<PathBuf> = ["src/test/java", "src/test/resources", "src/main/resources", "src/main/java"].iter().map(|d| root.join(d)).filter(|d| d.is_dir()).collect();
    if dirs.is_empty() { vec![root.to_path_buf()] } else { dirs }
}

/// The file a path written in `file` names, if it is there.
pub fn resolve(file: &Path, path: &str) -> Option<PathBuf> {
    let here = file.parent().unwrap_or(Path::new("."));
    let candidates: Vec<PathBuf> = if let Some(rest) = path.strip_prefix("classpath:") {
        let rest = rest.trim_start_matches('/');
        classpath_dirs(&project_root(file)).into_iter().map(|d| d.join(rest)).collect()
    } else if let Some(rest) = path.strip_prefix("this:") {
        vec![here.join(rest)]
    } else if let Some(rest) = path.strip_prefix("file:") {
        let p = PathBuf::from(rest);
        vec![if p.is_absolute() { p } else { project_root(file).join(p) }]
    } else {
        vec![here.join(path)]
    };
    candidates.into_iter().find(|p| p.is_file())
}

/// The tags of a feature's scenarios (and of the feature): each with the line (from 0) of the
/// heading it is on.
pub fn tags(text: &str) -> Vec<(String, usize)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    for (n, line) in lines.iter().enumerate() {
        let t = line.trim();
        if !t.starts_with('@') {
            continue;
        }
        let heading = (n + 1..lines.len()).find(|&k| {
            let t = lines[k].trim();
            !t.is_empty() && !t.starts_with('@') && !t.starts_with('#')
        });
        for word in t.split_whitespace().take_while(|w| !w.starts_with('#')) {
            if let Some(tag) = word.strip_prefix('@') {
                out.push((tag.to_string(), heading.unwrap_or(n)));
            }
        }
    }
    out
}

/// The step text of a line, after its keyword, and where it starts.
fn step(line: &str) -> Option<(usize, &str)> {
    let indent = line.len() - line.trim_start().len();
    let rest = &line[indent..];
    STEPS.iter().find_map(|s| rest.strip_prefix(s)).map(|r| {
        let r2 = r.trim_start();
        (line.len() - r2.len(), r2)
    })
}

fn is_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Where the run of characters `keep` accepts that ends `s` starts.
fn run_start(s: &str, keep: impl Fn(char) -> bool) -> usize {
    s.char_indices().rev().find(|&(_, c)| !keep(c)).map_or(0, |(k, c)| k + c.len_utf8())
}

/// `col` moved back to a character boundary of `line`, and no further than its end.
fn boundary(line: &str, col: usize) -> usize {
    let mut col = col.min(line.len());
    while !line.is_char_boundary(col) {
        col -= 1;
    }
    col
}

/// The variables a file sets: `* def name = ...` and its kin, and the columns of Examples
/// tables. Each is (name, line, byte where the name starts).
pub fn variables(text: &str) -> Vec<(String, usize, usize)> {
    let mut out = Vec::new();
    let mut examples = false;
    for (n, line) in text.lines().enumerate() {
        let t = line.trim();
        if t.starts_with("Examples:") || t.starts_with("Scenarios:") {
            examples = true;
            continue;
        }
        if examples {
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            if t.starts_with('|') {
                let mut at = line.find('|').unwrap_or(0);
                for cell in t.trim_matches('|').split('|') {
                    let name = cell.trim();
                    at = line[at..].find(name).map_or(at, |k| at + k);
                    if !name.is_empty() && name.chars().all(is_name) {
                        out.push((name.to_string(), n, at));
                    }
                    at += name.len();
                }
            }
            examples = false;
            continue;
        }
        let Some((at, rest)) = step(line) else { continue };
        let verb: String = rest.chars().take_while(|c| c.is_alphanumeric()).collect();
        if !SETTERS.contains(&verb.as_str()) {
            continue;
        }
        let after = &rest[verb.len()..];
        let name_rel = after.len() - after.trim_start().len();
        let name: String = after.trim_start().chars().take_while(|&c| is_name(c)).collect();
        if !name.is_empty() {
            out.push((name, n, at + verb.len() + name_rel));
        }
    }
    out
}

/// A name with its line and byte.
pub type Named = (String, usize, usize);

/// karate-config.js of the project and the names it sets (`config.name = ...` or `name: ...`),
/// each with its line and byte.
pub fn config_keys(root: &Path) -> Option<(PathBuf, Vec<Named>)> {
    let file = classpath_dirs(root).into_iter().chain([root.to_path_buf()]).map(|d| d.join("karate-config.js")).find(|p| p.is_file())?;
    let text = std::fs::read_to_string(&file).ok()?;
    let mut keys = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let t = line.trim_start();
        let at = line.len() - t.len();
        let (name, start) = if let Some(rest) = t.strip_prefix("config.") {
            (rest.chars().take_while(|&c| is_name(c)).collect::<String>(), at + 7)
        } else {
            let name: String = t.chars().take_while(|&c| is_name(c)).collect();
            let after = t[name.len()..].trim_start();
            if after.starts_with(':') && !after.starts_with("::") { (name, at) } else { (String::new(), 0) }
        };
        if !name.is_empty() && !keys.iter().any(|(k, _, _): &(String, usize, usize)| *k == name) {
            keys.push((name, n, start));
        }
    }
    Some((file, keys))
}

/// The name around byte `col` of `line`.
fn word_at(line: &str, col: usize) -> Option<(usize, &str)> {
    let col = boundary(line, col);
    let start = run_start(&line[..col], is_name);
    let end = line[col..].find(|c: char| !is_name(c)).map_or(line.len(), |k| col + k);
    (end > start).then(|| (start, &line[start..end]))
}

/// A place in a file: (file, line, byte).
pub type Place = (PathBuf, usize, usize);

/// Where the thing at `line`/`col` of `file` (with text `text`) is defined.
pub fn definition(text: &str, file: &Path, line: usize, col: usize) -> Option<Place> {
    if let Some(r) = refs(text).into_iter().find(|r| r.line == line && r.start <= col && col <= r.end) {
        let (path, tag) = split(&r.spec);
        let target = resolve(file, path)?;
        let at = tag.and_then(|t| {
            let body = std::fs::read_to_string(&target).ok()?;
            tags(&body).into_iter().find(|(name, _)| name == t).map(|(_, l)| l)
        });
        return Some((target, at.unwrap_or(0), 0));
    }
    let src = text.lines().nth(line)?;
    let (_, word) = word_at(src, col)?;
    let vars = variables(text);
    let mine: Vec<&(String, usize, usize)> = vars.iter().filter(|(n, _, _)| n == word).collect();
    // The nearest one set before the line (a later scenario's def is not this one), or else
    // the first, such as an Examples column.
    if let Some((_, l, c)) = mine.iter().filter(|(_, l, _)| *l <= line).max_by_key(|(_, l, _)| *l).or(mine.first()) {
        return Some((file.to_path_buf(), *l, *c));
    }
    let (config, keys) = config_keys(&project_root(file))?;
    keys.into_iter().find(|(k, _, _)| k == word).map(|(_, l, c)| (config, l, c))
}

/// What a hover over `line`/`col` shows, as Markdown.
pub fn hover(text: &str, file: &Path, line: usize, col: usize) -> Option<String> {
    if let Some(r) = refs(text).into_iter().find(|r| r.line == line && r.start <= col && col <= r.end) {
        let (path, tag) = split(&r.spec);
        let Some(target) = resolve(file, path) else {
            return Some(format!("`{path}`: not found"));
        };
        let root = project_root(file);
        let shown = target.strip_prefix(&root).unwrap_or(&target).display().to_string();
        let mut out = format!("`{shown}`");
        if target.extension().is_some_and(|e| e == "feature")
            && let Ok(body) = std::fs::read_to_string(&target)
        {
            if let Some(title) = body.lines().find_map(|l| l.trim().strip_prefix("Feature:")) {
                out.push_str(&format!("\n\n**Feature:** {}", title.trim()));
            }
            let tagged = tags(&body);
            let names: Vec<String> = crate::gherkin::scenarios(&body)
                .into_iter()
                .filter(|(_, l, _)| tag.is_none_or(|t| tagged.iter().any(|(name, tl)| name == t && tl == l)))
                .take(12)
                .map(|(name, _, _)| format!("- {name}"))
                .collect();
            if !names.is_empty() {
                out.push_str(&format!("\n\n{}", names.join("\n")));
            }
        }
        return Some(out);
    }
    let src = text.lines().nth(line)?;
    let (_, word) = word_at(src, col)?;
    if let Some((f, l, _)) = definition(text, file, line, col) {
        let body = if f == file { text.to_string() } else { std::fs::read_to_string(&f).ok()? };
        let def = body.lines().nth(l)?.trim();
        let from = if f == file { String::new() } else { format!("{}\n\n", f.file_name()?.to_string_lossy()) };
        return Some(format!("{from}```karate\n{def}\n```"));
    }
    BUILTINS.contains(&word).then(|| format!("`{word}`: set by Karate"))
}

/// The uses of the thing at `line`/`col`: a variable's in this file; on the `Feature:` line,
/// every place in the project that reads or calls this file.
pub fn references(text: &str, file: &Path, line: usize, col: usize) -> Vec<Place> {
    let src = text.lines().nth(line).unwrap_or("");
    if src.trim_start().starts_with("Feature:") {
        return callers(file);
    }
    let Some((_, word)) = word_at(src, col) else { return Vec::new() };
    let mut out = Vec::new();
    for (n, l) in text.lines().enumerate() {
        let mut i = 0;
        while let Some(p) = l[i..].find(word) {
            let at = i + p;
            let before = l[..at].chars().next_back();
            let after = l[at + word.len()..].chars().next();
            if !before.is_some_and(|c| is_name(c) || c == '.') && !after.is_some_and(is_name) {
                out.push((file.to_path_buf(), n, at));
            }
            i = at + word.len();
        }
    }
    out
}

/// The files of a project worth searching for callers: features, JavaScript and Java,
/// outside build output.
fn project_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if p.is_dir() {
                if !name.starts_with('.') && !matches!(name.as_str(), "target" | "build" | "node_modules" | "out") {
                    stack.push(p);
                }
            } else if p.extension().is_some_and(|x| x == "feature" || x == "js" || x == "java") {
                out.push(p);
            }
            if out.len() > 5000 {
                return out;
            }
        }
    }
    out.sort();
    out
}

/// Every read or call of `file` in its project.
pub fn callers(file: &Path) -> Vec<Place> {
    let me = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let mut out = Vec::new();
    for f in project_files(&project_root(file)) {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        if !text.contains(me.file_name().and_then(|n| n.to_str()).unwrap_or("\u{0}")) {
            continue;
        }
        for r in refs(&text) {
            let (path, _) = split(&r.spec);
            if resolve(&f, path).and_then(|t| std::fs::canonicalize(t).ok()).is_some_and(|t| t == me) {
                out.push((f.clone(), r.line, r.start));
            }
        }
    }
    out
}

/// One completion: label, LSP kind, detail, and the bytes of the line it replaces.
pub type Item = (String, u8, String, usize, usize);

/// What can be typed at `line`/`col`.
pub fn complete(text: &str, file: &Path, line: usize, col: usize) -> Vec<Item> {
    let Some(src) = text.lines().nth(line) else { return Vec::new() };
    let col = boundary(src, col);
    let before = &src[..col];
    // Inside an open read('... or call('...: paths, or tags after .feature@.
    if let Some(q) = before.rfind(['\'', '"'])
        && q > 0
        && before[..q].trim_end().ends_with('(')
    {
        let open = before[..q].trim_end().len() - 1;
        let name_start = run_start(&before[..open], |c| c.is_alphanumeric() || c == '_');
        if CALLS.contains(&&before[name_start..open]) {
            return complete_path(file, &before[q + 1..], q + 1, col);
        }
    }
    let start = run_start(before, is_name);
    let mut out: Vec<Item> = Vec::new();
    let mut add = |label: &str, kind: u8, detail: &str| {
        if !out.iter().any(|i| i.0 == label) {
            out.push((label.to_string(), kind, detail.to_string(), start, col));
        }
    };
    // A step's first word: Karate's verbs.
    if step(src).is_some_and(|(at, _)| at == start) {
        for v in VERBS {
            add(v, 14, "Karate");
        }
    }
    for (name, l, _) in variables(text) {
        add(&name, 6, &format!("def, line {}", l + 1));
    }
    if let Some((_, keys)) = config_keys(&project_root(file)) {
        for (name, _, _) in keys {
            add(&name, 6, "karate-config.js");
        }
    }
    for b in BUILTINS {
        add(b, 6, "Karate");
    }
    out
}

/// Paths (or tags) for the `typed` part of a read('...'), which starts at byte `from`.
fn complete_path(file: &Path, typed: &str, from: usize, col: usize) -> Vec<Item> {
    let (path, tag) = split(typed);
    if let Some(tag) = tag {
        let Some(target) = resolve(file, path) else { return Vec::new() };
        let body = std::fs::read_to_string(target).unwrap_or_default();
        let start = col - tag.len();
        let mut out: Vec<Item> = Vec::new();
        for (t, l) in tags(&body) {
            if !out.iter().any(|i| i.0 == t) {
                out.push((t, 20, format!("line {}", l + 1), start, col));
            }
        }
        return out;
    }
    let (prefix, rest) = ["classpath:", "this:", "file:"].iter().find_map(|p| typed.strip_prefix(p).map(|r| (*p, r))).unwrap_or(("", typed));
    let (dir, _) = rest.rsplit_once('/').map_or(("", rest), |(d, n)| (d, n));
    let start = from + prefix.len() + if dir.is_empty() { 0 } else { dir.len() + 1 };
    let here = file.parent().unwrap_or(Path::new("."));
    let bases: Vec<PathBuf> = match prefix {
        "classpath:" => classpath_dirs(&project_root(file)).into_iter().map(|d| d.join(dir.trim_start_matches('/'))).collect(),
        "file:" => vec![project_root(file).join(dir)],
        _ => vec![here.join(dir)],
    };
    let mut out: Vec<Item> = Vec::new();
    for base in bases {
        let Ok(entries) = std::fs::read_dir(&base) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || out.iter().any(|i| i.0.trim_end_matches('/') == name) {
                continue;
            }
            let p = e.path();
            if p.is_dir() {
                if !matches!(name.as_str(), "target" | "build" | "node_modules") {
                    out.push((format!("{name}/"), 19, String::new(), start, col));
                }
            } else if p.extension().and_then(|x| x.to_str()).is_some_and(|x| READABLE.contains(&x)) {
                out.push((name, 17, String::new(), start, col));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Problems in a file's paths: (line, start, end, severity, message).
pub fn problems(text: &str, file: &Path) -> Vec<(usize, usize, usize, u8, String)> {
    let mut out = Vec::new();
    for r in refs(text) {
        let (path, tag) = split(&r.spec);
        // A path built at run time (#(...), ${...}) is not checked.
        if path.is_empty() || path.contains("#(") || path.contains("${") {
            continue;
        }
        match resolve(file, path) {
            None => out.push((r.line, r.start, r.end, 1, format!("Not found: {path}"))),
            Some(target) => {
                if let Some(tag) = tag.filter(|t| !t.is_empty()) {
                    let body = std::fs::read_to_string(&target).unwrap_or_default();
                    if !tags(&body).iter().any(|(t, _)| t == tag) {
                        out.push((r.line, r.start, r.end, 2, format!("No scenario tagged @{tag} in {path}")));
                    }
                }
            }
        }
    }
    out
}

fn location((file, line, col): &Place) -> Value {
    let pos = json!({ "line": line, "character": col });
    json!({ "uri": path_to_uri(file), "range": { "start": pos, "end": pos } })
}

fn send(out: &mut impl Write, msg: &Value) {
    let body = msg.to_string();
    let _ = write!(out, "Content-Length: {}\r\n\r\n{}", body.len(), body);
    let _ = out.flush();
}

/// The server's loop, on stdin and stdout.
pub fn serve() -> i32 {
    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let mut out = std::io::stdout();
    // The open files' text as the editor has it.
    let mut docs: HashMap<PathBuf, String> = HashMap::new();
    let publish = |out: &mut std::io::Stdout, file: &Path, text: &str| {
        let diags: Vec<Value> = problems(text, file)
            .into_iter()
            .map(|(l, a, b, severity, message)| {
                json!({ "range": { "start": { "line": l, "character": a }, "end": { "line": l, "character": b } }, "severity": severity, "source": "karate", "message": message })
            })
            .collect();
        send(out, &json!({ "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": { "uri": path_to_uri(file), "diagnostics": diags } }));
    };
    while let Some(msg) = read_message(&mut reader) {
        let method = msg["method"].as_str().unwrap_or("");
        let id = msg.get("id").cloned();
        let params = &msg["params"];
        let path = params["textDocument"]["uri"].as_str().and_then(uri_to_path);
        let at = (params["position"]["line"].as_u64().unwrap_or(0) as usize, params["position"]["character"].as_u64().unwrap_or(0) as usize);
        let text = |docs: &HashMap<PathBuf, String>, p: &Path| docs.get(p).cloned().or_else(|| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let reply = |out: &mut std::io::Stdout, result: Value| send(out, &json!({ "jsonrpc": "2.0", "id": id, "result": result }));
        match method {
            "initialize" => reply(
                &mut out,
                json!({
                    "capabilities": {
                        "positionEncoding": "utf-8",
                        "textDocumentSync": { "openClose": true, "change": 1, "save": { "includeText": false } },
                        "definitionProvider": true,
                        "hoverProvider": true,
                        "referencesProvider": true,
                        "completionProvider": { "triggerCharacters": ["'", "\"", "/", "@", ":"] },
                    },
                    "serverInfo": { "name": "codeos karate-server" }
                }),
            ),
            "shutdown" => reply(&mut out, Value::Null),
            "exit" => return 0,
            "textDocument/didOpen" => {
                let Some(p) = path else { continue };
                let t = params["textDocument"]["text"].as_str().unwrap_or("").to_string();
                publish(&mut out, &p, &t);
                docs.insert(p, t);
            }
            "textDocument/didChange" => {
                let Some(p) = path else { continue };
                if let Some(t) = params["contentChanges"].as_array().and_then(|c| c.last()).and_then(|c| c["text"].as_str()) {
                    publish(&mut out, &p, t);
                    docs.insert(p, t.to_string());
                }
            }
            "textDocument/didSave" => {
                // A save elsewhere can make a path here resolve: every open file is checked.
                for (p, t) in &docs {
                    publish(&mut out, p, t);
                }
            }
            "textDocument/didClose" => {
                if let Some(p) = path {
                    docs.remove(&p);
                }
            }
            "textDocument/definition" => {
                let r = path.and_then(|p| definition(&text(&docs, &p), &p, at.0, at.1));
                reply(&mut out, r.as_ref().map_or(Value::Null, location));
            }
            "textDocument/hover" => {
                let r = path.and_then(|p| hover(&text(&docs, &p), &p, at.0, at.1));
                reply(&mut out, r.map_or(Value::Null, |md| json!({ "contents": { "kind": "markdown", "value": md } })));
            }
            "textDocument/references" => {
                let r = path.map(|p| references(&text(&docs, &p), &p, at.0, at.1)).unwrap_or_default();
                reply(&mut out, Value::Array(r.iter().map(location).collect()));
            }
            "textDocument/completion" => {
                let items: Vec<Value> = path
                    .map(|p| complete(&text(&docs, &p), &p, at.0, at.1))
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(label, kind, detail, a, b)| {
                        let range = json!({ "start": { "line": at.0, "character": a }, "end": { "line": at.0, "character": b } });
                        json!({ "label": label, "kind": kind, "detail": detail, "textEdit": { "range": range, "newText": label } })
                    })
                    .collect();
                reply(&mut out, json!({ "isIncomplete": false, "items": items }));
            }
            _ => {
                if id.is_some() && !method.is_empty() {
                    reply(&mut out, Value::Null);
                }
            }
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Maven Karate project: a runner's feature calling auth.feature by classpath and a
    /// JSON file next to it.
    fn project() -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("codeos-karate-ls-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        let java = dir.join("src/test/java");
        std::fs::create_dir_all(java.join("users")).unwrap();
        std::fs::create_dir_all(java.join("common")).unwrap();
        std::fs::write(dir.join("pom.xml"), "<project/>").unwrap();
        std::fs::write(java.join("karate-config.js"), "function fn() {\n  var config = {\n    baseUrl: 'http://localhost',\n  };\n  config.token = 'x';\n  return config;\n}\n").unwrap();
        std::fs::write(java.join("common/auth.feature"), "Feature: Auth\n\n  @login\n  Scenario: log in\n    * def token = 'abc'\n\n  @logout @slow\n  Scenario: log out\n    * print 'bye'\n").unwrap();
        std::fs::write(java.join("users/user.json"), "{}").unwrap();
        std::fs::write(java.join("users/users.feature"), USERS).unwrap();
        dir
    }

    const USERS: &str = "Feature: Users\n\n  Background:\n    * url baseUrl\n    * def auth = call read('classpath:common/auth.feature@login')\n\n  Scenario: get\n    * def body = read('user.json')\n    * request body\n    * def missing = read('classpath:nope.feature')\n    * def bad = call read('classpath:common/auth.feature@nope')\n    * def built = read('a' + x)\n    * print auth.token, token\n";

    #[test]
    fn paths_in_reads_and_calls_are_found_with_their_tags() {
        let r = refs(USERS);
        let specs: Vec<&str> = r.iter().map(|r| r.spec.as_str()).collect();
        assert_eq!(specs, ["classpath:common/auth.feature@login", "user.json", "classpath:nope.feature", "classpath:common/auth.feature@nope"]);
        assert_eq!((r[1].line, &USERS.lines().nth(7).unwrap()[r[1].start..r[1].end]), (7, "user.json"));
        assert_eq!(split("x/a.feature@smoke"), ("x/a.feature", Some("smoke")));
        assert_eq!(split("a.json"), ("a.json", None));
        assert_eq!(refs("* def x = karate.callSingle(\"classpath:a.js\")\n# read('no.json')\n")[0].spec, "classpath:a.js");
        assert_eq!(refs("# read('no.json')\n").len(), 0);
    }

    #[test]
    fn definitions_lead_to_files_tagged_scenarios_variables_and_the_config() {
        let dir = project();
        let file = dir.join("src/test/java/users/users.feature");
        let auth = dir.join("src/test/java/common/auth.feature");
        // On the classpath path: the tagged scenario's heading.
        assert_eq!(definition(USERS, &file, 4, 40), Some((auth.clone(), 3, 0)));
        // A relative path, from the feature's folder.
        assert_eq!(definition(USERS, &file, 7, 25).map(|p| p.0), Some(dir.join("src/test/java/users/user.json")));
        // A variable: its def.
        assert_eq!(definition(USERS, &file, 8, 15), Some((file.clone(), 7, 10)));
        // A config key, in either form.
        let config = dir.join("src/test/java/karate-config.js");
        assert_eq!(definition(USERS, &file, 3, 10), Some((config.clone(), 2, 4)));
        assert_eq!(definition(USERS, &file, 12, 26), Some((config, 4, 9)));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn missing_files_and_tags_are_problems_and_built_paths_are_not() {
        let dir = project();
        let file = dir.join("src/test/java/users/users.feature");
        let p: Vec<(usize, u8, String)> = problems(USERS, &file).into_iter().map(|(l, _, _, s, m)| (l, s, m)).collect();
        assert_eq!(p, [(9, 1, "Not found: classpath:nope.feature".to_string()), (10, 2, "No scenario tagged @nope in classpath:common/auth.feature".to_string())]);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn completion_offers_verbs_variables_paths_and_tags() {
        let dir = project();
        let file = dir.join("src/test/java/users/users.feature");
        let labels = |text: &str, line: usize, col: usize| complete(text, &file, line, col).into_iter().map(|i| i.0).collect::<Vec<_>>();
        let verbs = labels("Feature: x\n  Scenario: y\n    * ma\n", 2, 8);
        assert!(verbs.contains(&"match".to_string()) && verbs.contains(&"def".to_string()), "{verbs:?}");
        let vars = labels(USERS, 12, 16);
        assert!(vars.contains(&"auth".to_string()) && vars.contains(&"baseUrl".to_string()) && vars.contains(&"response".to_string()), "{vars:?}");
        assert!(!vars.contains(&"match".to_string()), "verbs only start a step: {vars:?}");
        let paths = labels("* def a = read('classpath:", 0, 26);
        assert_eq!(paths, ["common/", "karate-config.js", "users/"]);
        let inside = labels("* def a = read('classpath:common/", 0, 33);
        assert_eq!(inside, ["auth.feature"]);
        let here = complete("* def a = read('us", &file, 0, 18);
        assert_eq!(here.iter().map(|i| (i.0.as_str(), i.3)).collect::<Vec<_>>(), [("user.json", 16), ("users.feature", 16)]);
        let tags = labels("* call read('classpath:common/auth.feature@", 0, 43);
        assert_eq!(tags, ["login", "logout", "slow"]);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn hover_and_references() {
        let dir = project();
        let file = dir.join("src/test/java/users/users.feature");
        let h = hover(USERS, &file, 4, 40).unwrap();
        assert_eq!(h, "`src/test/java/common/auth.feature`\n\n**Feature:** Auth\n\n- log in");
        assert_eq!(hover(USERS, &file, 8, 15).unwrap(), "```karate\n* def body = read('user.json')\n```");
        assert_eq!(hover(USERS, &file, 9, 30).unwrap(), "`classpath:nope.feature`: not found");
        let uses: Vec<usize> = references(USERS, &file, 7, 12).into_iter().map(|p| p.1).collect();
        assert_eq!(uses, [7, 8]);
        // On auth.feature's Feature: line: users.feature calls it twice.
        let auth = dir.join("src/test/java/common/auth.feature");
        let body = std::fs::read_to_string(&auth).unwrap();
        let callers: Vec<(String, usize)> = references(&body, &auth, 0, 3).into_iter().map(|p| (p.0.file_name().unwrap().to_string_lossy().into_owned(), p.1)).collect();
        assert_eq!(callers, [("users.feature".to_string(), 4), ("users.feature".to_string(), 10)]);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn examples_columns_are_variables() {
        let src = "Feature: x\n  Scenario Outline: y\n    * print name\n    Examples:\n      | name | age |\n      | bob  | 4   |\n";
        let v = variables(src);
        assert_eq!(v, [("name".to_string(), 4, 8), ("age".to_string(), 4, 15)]);
    }
}
