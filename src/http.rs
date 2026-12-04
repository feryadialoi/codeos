//! REST client for .http and .rest files, in the JetBrains / VS Code REST Client format that
//! kulala.nvim reads: requests separated by `###`, `METHOD url HTTP/1.1`, headers, a blank
//! line and the body; `@name = value` variables used as `{{name}}`; `{{$uuid}}`,
//! `{{$timestamp}}`, `{{$randomInt}}`; environments from http-client.env.json (and
//! http-client.private.env.json); and `# @name login` with `{{login.response.body.$.token}}`
//! taken from that request's last response.
//!
//! Requests go out on a background thread through ureq (rustls), with a timeout, so the
//! editor never waits on the network. The response opens in a split beside the file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use crate::app::App;
use crate::syntax::{Span, highlight_id};

/// How long a request may take, connecting included.
const TIMEOUT: Duration = Duration::from_secs(30);

/// The methods a request line may start with.
const METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "TRACE", "CONNECT"];

/// A request as written in the file, variables not yet filled in.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Request {
    /// From `# @name login`, for `{{login.response...}}` in later requests.
    pub name: Option<String>,
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    /// The request line (where its lens goes), and the block's first and last lines.
    pub line: usize,
    pub first: usize,
    pub last: usize,
}

/// A file's `@name = value` variables, in order, and its requests.
#[derive(Debug, Default)]
pub struct Document {
    pub vars: Vec<(String, String)>,
    pub requests: Vec<Request>,
}

/// `@name = value`, if the line is a variable.
fn variable(line: &str) -> Option<(String, String)> {
    let rest = line.trim().strip_prefix('@')?;
    let (name, value) = rest.split_once('=')?;
    let name = name.trim();
    (!name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '.'))
        .then(|| (name.to_string(), value.trim().to_string()))
}

/// Whether a line is a comment: `#` or `//`.
fn comment(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with('#') || t.starts_with("//")
}

/// The name in `# @name login` (also `// @name login` and `# @name=login`).
fn name_tag(line: &str) -> Option<String> {
    let t = line.trim_start();
    let t = t.strip_prefix('#').or_else(|| t.strip_prefix("//"))?.trim_start();
    let rest = t.strip_prefix("@name")?;
    let name = rest.trim_start_matches([' ', '=']).trim();
    (!name.is_empty() && !rest.starts_with(|c: char| c.is_alphanumeric())).then(|| name.to_string())
}

/// `METHOD url [HTTP/1.1]` or a bare URL (GET).
fn request_line(line: &str) -> Option<(String, String)> {
    let t = line.trim();
    let mut words = t.split_whitespace();
    let first = words.next()?;
    let (method, rest) = if METHODS.contains(&first) { (first.to_string(), t[first.len()..].trim()) } else { ("GET".to_string(), t) };
    let url = match rest.rsplit_once(' ') {
        Some((url, version)) if version.starts_with("HTTP/") => url.trim(),
        _ => rest,
    };
    if url.is_empty() {
        return None;
    }
    // A bare line is only a request when it looks like a URL.
    if method == "GET" && first != "GET" && !(url.contains("://") || url.starts_with("{{") || url.starts_with('/')) {
        return None;
    }
    Some((method, url.to_string()))
}

pub fn parse(text: &str) -> Document {
    let lines: Vec<&str> = text.lines().collect();
    let mut doc = Document::default();
    let mut first = 0;
    while first < lines.len() {
        let mut last = first;
        while last + 1 < lines.len() && !lines[last + 1].starts_with("###") {
            last += 1;
        }
        block(&lines, first, last, &mut doc);
        first = last + 1;
    }
    doc
}

/// One `###` block: comments and variables, the request line, headers, then the body.
fn block(lines: &[&str], first: usize, last: usize, doc: &mut Document) {
    let mut name = None;
    let mut i = first;
    let mut request: Option<Request> = None;
    while i <= last {
        let line = lines[i];
        if i == first && line.starts_with("###") {
            i += 1;
            continue;
        }
        if let Some(n) = name_tag(line) {
            name = Some(n);
        } else if let Some(v) = variable(line) {
            doc.vars.push(v);
        } else if !line.trim().is_empty() && !comment(line)
            && let Some((method, url)) = request_line(line)
        {
            request = Some(Request { name: name.take(), method, url, line: i, first, last, ..Default::default() });
            i += 1;
            break;
        }
        i += 1;
    }
    let Some(mut req) = request else { return };
    // Query lines that continue the URL, then headers up to the first blank line.
    while i <= last {
        let t = lines[i].trim();
        if t.starts_with('?') || t.starts_with('&') {
            req.url.push_str(t);
        } else if t.is_empty() {
            i += 1;
            break;
        } else if comment(lines[i]) {
        } else if let Some((k, v)) = t.split_once(':') {
            req.headers.push((k.trim().to_string(), v.trim().to_string()));
        }
        i += 1;
    }
    // The body, without a response handler (`> {% ... %}`, `> file.js`) or output redirect.
    let mut body: Vec<&str> = Vec::new();
    while i <= last {
        let t = lines[i].trim_start();
        if t.starts_with("> ") || t.starts_with(">> ") || t.starts_with(">>! ") || t.starts_with("<> ") {
            break;
        }
        body.push(lines[i]);
        i += 1;
    }
    while body.last().is_some_and(|l| l.trim().is_empty()) {
        body.pop();
    }
    req.body = body.join("\n");
    doc.requests.push(req);
}

/// The response kept for a named request, for `{{name.response...}}`.
#[derive(Clone, Debug, Default)]
pub struct Response {
    pub version: String,
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub elapsed: Duration,
}

/// What variables are filled in from.
pub struct Context<'a> {
    pub vars: &'a [(String, String)],
    pub env: &'a HashMap<String, String>,
    pub responses: &'a HashMap<String, Response>,
}

/// `text` with every `{{...}}` filled in.
pub fn resolve(text: &str, cx: &Context) -> Result<String, String> {
    resolve_depth(text, cx, 0)
}

fn resolve_depth(text: &str, cx: &Context, depth: usize) -> Result<String, String> {
    if depth > 10 {
        return Err("Variables refer to each other in a loop".into());
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            out.push_str(&rest[start..]);
            return Ok(out);
        };
        let expr = after[..end].trim();
        out.push_str(&value(expr, cx, depth)?);
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The value of one `{{expr}}`.
fn value(expr: &str, cx: &Context, depth: usize) -> Result<String, String> {
    if let Some(dynamic) = expr.strip_prefix('$') {
        return dynamic_value(dynamic);
    }
    // File variables first (the last one written wins), then the environment.
    if let Some((_, v)) = cx.vars.iter().rev().find(|(n, _)| n == expr) {
        return resolve_depth(v, cx, depth + 1);
    }
    if let Some(v) = cx.env.get(expr) {
        return resolve_depth(v, cx, depth + 1);
    }
    if let Some((name, path)) = expr.split_once(".response.") {
        let Some(resp) = cx.responses.get(name) else {
            return Err(format!("{{{{{expr}}}}}: send the request named {name} first"));
        };
        return response_value(resp, path).ok_or_else(|| format!("{{{{{expr}}}}}: not in {name}'s response"));
    }
    Err(format!("{{{{{expr}}}}} is not defined (no @{expr} = ... and not in the environment)"))
}

/// `$uuid`, `$timestamp`, `$isoTimestamp`, `$randomInt [min max]`, `$processEnv NAME`.
fn dynamic_value(expr: &str) -> Result<String, String> {
    let mut words = expr.split_whitespace();
    let name = words.next().unwrap_or("");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    Ok(match name {
        "uuid" | "random.uuid" | "guid" => uuid(),
        "timestamp" => now.as_secs().to_string(),
        "isoTimestamp" | "datetime" => iso_time(now.as_secs()),
        "randomInt" | "random.integer" => {
            let nums: Vec<i64> = words.filter_map(|w| w.parse().ok()).collect();
            let (lo, hi) = match nums.as_slice() {
                [lo, hi, ..] if hi > lo => (*lo, *hi),
                _ => (0, 1000),
            };
            (lo + (random() % (hi - lo) as u64) as i64).to_string()
        }
        "processEnv" | "env" => {
            let var = words.next().ok_or("$processEnv needs a name")?;
            std::env::var(var).map_err(|_| format!("$processEnv {var}: not set"))?
        }
        other => return Err(format!("{{{{${other}}}}} is not a dynamic variable ($uuid, $timestamp, $isoTimestamp, $randomInt, $processEnv)")),
    })
}

/// A random number from the standard library's per-process random hash keys.
fn random() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    h.finish()
}

/// A random (version 4) UUID.
fn uuid() -> String {
    let (a, b) = (random(), random());
    let b = (b & 0x3fff_ffff_ffff_ffff) | 0x8000_0000_0000_0000;
    let a = (a & 0xffff_ffff_ffff_0fff) | 0x4000;
    format!("{:08x}-{:04x}-{:04x}-{:04x}-{:012x}", a >> 32, (a >> 16) & 0xffff, a & 0xffff, b >> 48, b & 0xffff_ffff_ffff)
}

/// Seconds since 1970 as an ISO 8601 time in UTC.
fn iso_time(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    // Howard Hinnant's days-to-civil.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// `body`, `body.$.a.b[0]`, `headers.Content-Type` of a response.
fn response_value(resp: &Response, path: &str) -> Option<String> {
    if let Some(name) = path.strip_prefix("headers.") {
        return resp.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone());
    }
    let rest = path.strip_prefix("body")?;
    if rest.is_empty() {
        return Some(resp.body.clone());
    }
    let rest = rest.strip_prefix('.')?;
    let json: serde_json::Value = serde_json::from_str(&resp.body).ok()?;
    let found = json_path(&json, rest)?;
    Some(match found {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    })
}

/// A small JSONPath: `$`, `.key`, `['key']`, `[0]`; the leading `$.` may be left out.
pub fn json_path<'a>(value: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    let path = path.strip_prefix('$').unwrap_or(path);
    let mut at = value;
    let mut rest = path;
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('.') {
            rest = r;
            continue;
        }
        if let Some(r) = rest.strip_prefix('[') {
            let end = r.find(']')?;
            let inner = r[..end].trim();
            at = match inner.parse::<usize>() {
                Ok(i) => at.get(i)?,
                Err(_) => at.get(inner.trim_matches(['\'', '"']))?,
            };
            rest = &r[end + 1..];
            continue;
        }
        let end = rest.find(['.', '[']).unwrap_or(rest.len());
        at = at.get(&rest[..end])?;
        rest = &rest[end..];
    }
    Some(at)
}

/// The environments in http-client.env.json and http-client.private.env.json found from
/// `dir` up to `root`: each name with its variables, `$shared` merged into each.
pub fn environments(dir: &Path, root: &Path) -> Vec<(String, HashMap<String, String>)> {
    let mut at = Some(dir);
    while let Some(d) = at {
        if d.join("http-client.env.json").exists() || d.join("http-client.private.env.json").exists() {
            let read = |name: &str| -> serde_json::Map<String, serde_json::Value> {
                std::fs::read_to_string(d.join(name))
                    .ok()
                    .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                    .and_then(|v| v.as_object().cloned())
                    .unwrap_or_default()
            };
            return merge_environments(&read("http-client.env.json"), &read("http-client.private.env.json"));
        }
        if d == root {
            break;
        }
        at = d.parent();
    }
    Vec::new()
}

fn merge_environments(public: &serde_json::Map<String, serde_json::Value>, private: &serde_json::Map<String, serde_json::Value>) -> Vec<(String, HashMap<String, String>)> {
    let vars = |m: &serde_json::Map<String, serde_json::Value>, env: &str, into: &mut HashMap<String, String>| {
        if let Some(obj) = m.get(env).and_then(|v| v.as_object()) {
            for (k, v) in obj {
                into.insert(k.clone(), v.as_str().map(String::from).unwrap_or_else(|| v.to_string()));
            }
        }
    };
    let mut names: Vec<String> = public.keys().chain(private.keys()).filter(|k| *k != "$shared").cloned().collect();
    names.sort();
    names.dedup();
    names
        .into_iter()
        .map(|name| {
            let mut env = HashMap::new();
            for m in [public, private] {
                vars(m, "$shared", &mut env);
            }
            for m in [public, private] {
                vars(m, &name, &mut env);
            }
            (name, env)
        })
        .collect()
}

/// A request with its variables filled in, ready to send.
#[derive(Clone, Debug, PartialEq)]
pub struct Ready {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub fn prepare(req: &Request, cx: &Context, dir: &Path) -> Result<Ready, String> {
    let url = resolve(&req.url, cx)?;
    let headers = req.headers.iter().map(|(k, v)| Ok((resolve(k, cx)?, resolve(v, cx)?))).collect::<Result<Vec<_>, String>>()?;
    // `< ./file.json` sends a file as the body.
    let body = match req.body.trim().strip_prefix("< ") {
        Some(file) if !req.body.trim().contains('\n') => {
            let path = dir.join(resolve(file.trim(), cx)?);
            std::fs::read(&path).map_err(|e| format!("Can't read {}: {e}", path.display()))?
        }
        _ => resolve(&req.body, cx)?.into_bytes(),
    };
    Ok(Ready { method: req.method.clone(), url, headers, body })
}

/// Sends a request and reads the whole response. Runs on a background thread.
pub fn send(ready: &Ready) -> Result<Response, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .allow_non_standard_methods(true)
        .build()
        .into();
    let mut builder = ureq::http::Request::builder().method(ready.method.as_str()).uri(ready.url.as_str());
    for (k, v) in &ready.headers {
        builder = builder.header(k.as_str(), v.as_str());
    }
    let started = Instant::now();
    let result = if ready.body.is_empty() {
        agent.run(builder.body(()).map_err(|e| e.to_string())?)
    } else {
        agent.run(builder.body(ready.body.clone()).map_err(|e| e.to_string())?)
    };
    let mut resp = result.map_err(|e| e.to_string())?;
    let status = resp.status();
    let version = format!("{:?}", resp.version());
    let headers = resp.headers().iter().map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect();
    let bytes = resp.body_mut().with_config().limit(64 * 1024 * 1024).read_to_vec().map_err(|e| e.to_string())?;
    Ok(Response {
        version,
        status: status.as_u16(),
        reason: status.canonical_reason().unwrap_or("").to_string(),
        headers,
        body: String::from_utf8_lossy(&bytes).into_owned(),
        elapsed: started.elapsed(),
    })
}

/// A size in bytes for people: 512 B, 1.2 KB, 3.4 MB.
fn size(n: usize) -> String {
    match n {
        n if n < 1024 => format!("{n} B"),
        n if n < 1024 * 1024 => format!("{:.1} KB", n as f64 / 1024.0),
        n => format!("{:.1} MB", n as f64 / (1024.0 * 1024.0)),
    }
}

/// The response as the view shows it: the status line with time and size, the headers, a
/// blank line, and the body pretty-printed by its content type.
pub fn render(resp: &Response) -> String {
    let mut out = format!("{} {} {}  ·  {} ms  ·  {}\n", resp.version, resp.status, resp.reason, resp.elapsed.as_millis(), size(resp.body.len()));
    for (k, v) in &resp.headers {
        out.push_str(&format!("{k}: {v}\n"));
    }
    out.push('\n');
    let kind = content_kind(resp.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).map(|(_, v)| v.as_str()), &resp.body);
    out.push_str(&match kind {
        Kind::Json => json_pretty(&resp.body),
        Kind::Markup if !resp.body.trim().contains('\n') => markup_pretty(&resp.body),
        _ => resp.body.clone(),
    });
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Json,
    Markup,
    Plain,
}

/// What a body is, from its Content-Type, else from how it starts.
fn content_kind(content_type: Option<&str>, body: &str) -> Kind {
    let ct = content_type.unwrap_or("").to_ascii_lowercase();
    if ct.contains("json") {
        Kind::Json
    } else if ct.contains("html") || ct.contains("xml") {
        Kind::Markup
    } else if ct.is_empty() && body.trim_start().starts_with(['{', '[']) {
        Kind::Json
    } else if ct.is_empty() && body.trim_start().starts_with('<') {
        Kind::Markup
    } else {
        Kind::Plain
    }
}

/// JSON re-indented by two spaces, keys in their order (a parse to a value would sort them).
/// Text that is not JSON comes back as it was.
pub fn json_pretty(text: &str) -> String {
    if serde_json::from_str::<serde_json::Value>(text).is_err() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() * 2);
    let mut depth = 0usize;
    let mut chars = text.trim().chars().peekable();
    let newline = |out: &mut String, depth: usize| {
        out.push('\n');
        out.push_str(&"  ".repeat(depth));
    };
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                out.push('"');
                while let Some(s) = chars.next() {
                    out.push(s);
                    if s == '\\' {
                        if let Some(n) = chars.next() {
                            out.push(n);
                        }
                    } else if s == '"' {
                        break;
                    }
                }
            }
            '{' | '[' => {
                out.push(c);
                while chars.peek().is_some_and(|n| n.is_whitespace()) {
                    chars.next();
                }
                // {} and [] stay on one line.
                if chars.peek().is_some_and(|&n| n == '}' || n == ']') {
                    out.push(chars.next().unwrap_or(' '));
                } else {
                    depth += 1;
                    newline(&mut out, depth);
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                newline(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(',');
                newline(&mut out, depth);
            }
            ':' => out.push_str(": "),
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    out
}

/// HTML or XML on one line, one tag per line, indented by nesting.
fn markup_pretty(text: &str) -> String {
    const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr", "!doctype"];
    let mut out = String::new();
    let mut depth = 0usize;
    let mut rest = text.trim();
    while !rest.is_empty() {
        let piece_end = if rest.starts_with('<') { rest.find('>').map_or(rest.len(), |i| i + 1) } else { rest.find('<').unwrap_or(rest.len()) };
        let piece = rest[..piece_end].trim();
        rest = &rest[piece_end..];
        if piece.is_empty() {
            continue;
        }
        let closing = piece.starts_with("</");
        if closing {
            depth = depth.saturating_sub(1);
        }
        out.push_str(&"  ".repeat(depth));
        out.push_str(piece);
        out.push('\n');
        let name: String = piece.trim_start_matches('<').chars().take_while(|c| c.is_alphanumeric() || *c == '!' || *c == '-').collect::<String>().to_ascii_lowercase();
        let opens = piece.starts_with('<') && !closing && !piece.ends_with("/>") && !piece.starts_with("<?") && !piece.starts_with("<!--") && !VOID.contains(&name.as_str());
        if opens {
            depth += 1;
        }
    }
    out
}

// ---- colors ------------------------------------------------------------------------------

fn push(out: &mut Vec<Span>, start: usize, end: usize, name: &str) {
    if end > start
        && let Some(highlight) = highlight_id(name)
    {
        out.push(Span { start, end, highlight });
    }
}

/// `{{...}}` inside `[start, end)` as variables, the rest as `name`.
fn with_vars(out: &mut Vec<Span>, src: &[u8], start: usize, end: usize, name: &str) {
    let mut at = start;
    let mut i = start;
    while i + 1 < end {
        if &src[i..i + 2] == b"{{" {
            let close = src[i..end].windows(2).position(|w| w == b"}}").map(|p| i + p + 2).unwrap_or(end);
            push(out, at, i, name);
            push(out, i, close, "variable.builtin");
            at = close;
            i = close;
        } else {
            i += 1;
        }
    }
    push(out, at, end, name);
}

/// Colored runs of a .http file, and of a response view (which starts `HTTP/1.1 200 OK`):
/// separators and comments, `# @name`, variables, the method, URL and version, headers, and
/// the body as JSON, HTML or XML by its Content-Type.
pub fn spans(src: &[u8]) -> Vec<Span> {
    #[derive(PartialEq)]
    enum State {
        Before,
        Headers,
    }
    let text = String::from_utf8_lossy(src);
    let mut out = Vec::new();
    let mut state = State::Before;
    let mut content_type: Option<String> = None;
    let mut pos = 0;
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut i = 0;
    while i < lines.len() {
        let raw = lines[i];
        let line = raw.trim_end_matches(['\n', '\r']);
        let end = pos + line.len();
        let t = line.trim_start();
        let indent = line.len() - t.len();
        if line.starts_with("###") {
            push(&mut out, pos, end, "comment");
            state = State::Before;
            content_type = None;
        } else if state == State::Before {
            if let Some(name) = name_tag(line) {
                let at = pos + line.find("@name").unwrap_or(0);
                push(&mut out, pos, at, "comment");
                push(&mut out, at, at + 5, "attribute");
                let name_at = pos + line.rfind(&name).unwrap_or(0);
                push(&mut out, name_at, name_at + name.len(), "function");
            } else if comment(line) {
                push(&mut out, pos, end, "comment");
            } else if let Some(eq) = t.strip_prefix('@').and(line.find('=')).filter(|_| variable(line).is_some()) {
                push(&mut out, pos + indent, pos + eq, "variable.parameter");
                push(&mut out, pos + eq, pos + eq + 1, "operator");
                with_vars(&mut out, src, pos + eq + 1, end, "string");
            } else if let Some(rest) = t.strip_prefix("HTTP/") {
                // A response's status line: version, code by class, and the time and size.
                let version_end = pos + indent + 5 + rest.find(' ').unwrap_or(rest.len());
                push(&mut out, pos + indent, version_end, "comment");
                let code = rest.split_whitespace().nth(1).unwrap_or("");
                let color = match code.chars().next() {
                    Some('2') => "string",
                    Some('3') => "type",
                    _ => "tag",
                };
                let meta = line.find("  ·").map(|m| pos + m).unwrap_or(end);
                push(&mut out, version_end, meta, color);
                push(&mut out, meta, end, "comment");
                state = State::Headers;
            } else if !t.is_empty()
                && let Some((method, _)) = request_line(line)
            {
                let mut at = pos + indent;
                if t.starts_with(&method) {
                    push(&mut out, at, at + method.len(), "keyword");
                    at += method.len();
                }
                let version = line.rfind(" HTTP/").map(|v| pos + v).unwrap_or(end);
                with_vars(&mut out, src, at, version, "string.special");
                push(&mut out, version, end, "comment");
                state = State::Headers;
            }
        } else if t.is_empty() {
            // The body: to the next ### (or the end).
            let body_start = pos + raw.len();
            let mut j = i + 1;
            let mut body_end = body_start;
            while j < lines.len() && !lines[j].starts_with("###") {
                body_end += lines[j].len();
                j += 1;
            }
            body(&mut out, src, body_start, body_end, content_type.as_deref());
            pos = body_end;
            i = j;
            state = State::Before;
            content_type = None;
            continue;
        } else if t.starts_with('?') || t.starts_with('&') {
            with_vars(&mut out, src, pos + indent, end, "string.special");
        } else if comment(line) {
            push(&mut out, pos, end, "comment");
        } else if let Some(colon) = line.find(':') {
            push(&mut out, pos + indent, pos + colon, "property");
            with_vars(&mut out, src, pos + colon + 1, end, "string");
            if line[..colon].trim().eq_ignore_ascii_case("content-type") {
                content_type = Some(line[colon + 1..].trim().to_string());
            }
        }
        pos += raw.len();
        i += 1;
    }
    out
}

/// A body's colors: JSON through its grammar, HTML and XML through `markup`, with
/// `{{variables}}` on top.
fn body(out: &mut Vec<Span>, src: &[u8], start: usize, end: usize, content_type: Option<&str>) {
    let text = String::from_utf8_lossy(&src[start..end]);
    match content_kind(content_type, &text) {
        Kind::Json => {
            for s in crate::syntax::highlight(crate::syntax::Language::Json, &src[start..end]).unwrap_or_default() {
                out.push(Span { start: s.start + start, end: s.end + start, highlight: s.highlight });
            }
        }
        Kind::Markup => markup(out, src, start, end),
        Kind::Plain => {}
    }
    // Variables over whatever color is under them.
    let mut vars = Vec::new();
    with_vars(&mut vars, src, start, end, "");
    let vars: Vec<Span> = vars.into_iter().filter(|s| Some(s.highlight) == highlight_id("variable.builtin")).collect();
    if !vars.is_empty() {
        out.retain(|s| !vars.iter().any(|v| s.start < v.end && v.start < s.end));
        out.extend(vars);
        out.sort_by_key(|s| s.start);
    }
}

/// HTML and XML: tag names, attribute names and values, and comments.
fn markup(out: &mut Vec<Span>, src: &[u8], start: usize, end: usize) {
    let mut i = start;
    while i < end {
        if src[i..end].starts_with(b"<!--") {
            let close = src[i..end].windows(3).position(|w| w == b"-->").map(|p| i + p + 3).unwrap_or(end);
            push(out, i, close, "comment");
            i = close;
        } else if src[i] == b'<' {
            let close = src[i..end].iter().position(|&b| b == b'>').map(|p| i + p + 1).unwrap_or(end);
            let mut j = i + 1;
            while j < close && matches!(src[j], b'/' | b'?' | b'!') {
                j += 1;
            }
            let name_end = (j..close).find(|&k| src[k].is_ascii_whitespace() || matches!(src[k], b'>' | b'/')).unwrap_or(close);
            push(out, i, j, "punctuation");
            push(out, j, name_end, "tag");
            let mut k = name_end;
            while k < close {
                let b = src[k];
                if b == b'"' || b == b'\'' {
                    let q = (k + 1..close).find(|&m| src[m] == b).map(|m| m + 1).unwrap_or(close);
                    push(out, k, q, "string");
                    k = q;
                } else if b.is_ascii_alphabetic() {
                    let a = (k..close).find(|&m| !(src[m].is_ascii_alphanumeric() || matches!(src[m], b'-' | b':' | b'_'))).unwrap_or(close);
                    push(out, k, a, "attribute");
                    k = a;
                } else {
                    k += 1;
                }
            }
            i = close;
        } else {
            i += 1;
        }
    }
}

// ---- in the editor -----------------------------------------------------------------------

/// The last result of a request, for its lens.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Sending,
    Status(u16),
    Failed,
}

struct Pending {
    rx: Receiver<Result<Response, String>>,
    name: Option<String>,
    key: (PathBuf, u64, usize),
    what: String,
}

#[derive(Default)]
pub struct State {
    /// The environment chosen with HTTP: Select Environment.
    pub env: Option<String>,
    /// Each named request's last response, for `{{name.response...}}`.
    pub responses: HashMap<String, Response>,
    /// The last result of each request: by file, its revision and the request line.
    pub outcomes: HashMap<(PathBuf, usize), (u64, Outcome)>,
    pending: Vec<Pending>,
}

impl App {
    /// Space t, or ▶ Send, in a .http file: sends the request the cursor is in.
    pub fn send_request(&mut self) {
        let Some(e) = self.current() else { return };
        let (Some(path), Some(crate::syntax::Language::Http)) = (e.file.path.clone(), e.file.language) else {
            self.message = Some("HTTP: Send Request works in a saved .http or .rest file".into());
            return;
        };
        let text = e.file.text.to_string();
        let line = e.line_of(e.cursor);
        let revision = e.file.revision();
        let doc = parse(&text);
        let Some(req) = doc.requests.iter().find(|r| (r.first..=r.last).contains(&line)) else {
            self.message = Some("No request here: put the cursor in one (METHOD url, between ### lines)".into());
            return;
        };
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_else(|| self.root.clone());
        let envs = environments(&dir, &self.root);
        let chosen = self.http.env.clone().or_else(|| (envs.len() == 1).then(|| envs[0].0.clone()));
        let env = chosen.as_ref().and_then(|c| envs.iter().find(|(n, _)| n == c)).map(|(_, e)| e.clone()).unwrap_or_default();
        let cx = Context { vars: &doc.vars, env: &env, responses: &self.http.responses };
        let ready = match prepare(req, &cx, &dir) {
            Ok(r) => r,
            Err(e) => {
                let hint = if envs.len() > 1 && chosen.is_none() { " (no environment chosen: HTTP: Select Environment)" } else { "" };
                self.message = Some(format!("{e}{hint}"));
                return;
            }
        };
        let what = format!("{} {}", ready.method, ready.url);
        self.message = Some(format!("Sending {what} …"));
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(send(&ready));
        });
        self.http.outcomes.insert((path.clone(), req.line), (revision, Outcome::Sending));
        self.http.pending.push(Pending { rx, name: req.name.clone(), key: (path, revision, req.line), what });
    }

    /// Responses that arrived: each opens beside its file. Returns whether any did.
    pub fn http_poll(&mut self) -> bool {
        let mut done = Vec::new();
        self.http.pending.retain(|p| match p.rx.try_recv() {
            Ok(result) => {
                done.push((p.name.clone(), p.key.clone(), p.what.clone(), result));
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
        });
        let any = !done.is_empty();
        for (name, (path, revision, line), what, result) in done {
            let (text, outcome, message) = match result {
                Ok(resp) => {
                    let message = format!("{what}: {} {} in {} ms", resp.status, resp.reason, resp.elapsed.as_millis());
                    let outcome = Outcome::Status(resp.status);
                    let text = render(&resp);
                    if let Some(n) = name {
                        self.http.responses.insert(n, resp);
                    }
                    (text, outcome, message)
                }
                Err(e) => (format!("# {what}\n# failed: {e}\n"), Outcome::Failed, format!("{what}: {e}")),
            };
            self.http.outcomes.insert((path, line), (revision, outcome));
            self.message = Some(message);
            let file = crate::file::File::view("Response".into(), ropey::Rope::from_str(&text), Some(crate::syntax::Language::Http));
            self.show_beside(file, "Response");
        }
        any
    }

    /// HTTP: Select Environment: the environments of the current file's http-client.env.json.
    pub fn pick_http_env(&mut self) {
        let dir = self.current().and_then(|e| e.file.path.as_deref()?.parent().map(Path::to_path_buf)).unwrap_or_else(|| self.root.clone());
        let envs = environments(&dir, &self.root);
        if envs.is_empty() {
            self.message = Some("No http-client.env.json next to this file or above it".into());
            return;
        }
        let items = envs
            .iter()
            .map(|(name, vars)| crate::palette::Item {
                label: name.clone(),
                detail: if self.http.env.as_ref() == Some(name) { format!("current · {} variables", vars.len()) } else { format!("{} variables", vars.len()) },
                target: crate::palette::Target::Tool(name.clone()),
            })
            .collect();
        self.open_tool_picker(crate::toolbox::Picker::HttpEnv, items);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "@host = http://127.0.0.1:8088\n@title = buy milk\n\n### Create\n# @name create\nPOST {{host}}/tasks HTTP/1.1\nContent-Type: application/json\n\n{\"title\": \"{{title}}\"}\n\n### List\nGET {{host}}/tasks\n  ?limit=10\n  &done=false\nAccept: application/json\n\n###\n// @name one\nGET {{host}}/tasks/{{create.response.body.$.id}}\n";

    #[test]
    fn requests_split_at_separators_with_names_headers_and_bodies() {
        let doc = parse(FILE);
        assert_eq!(doc.vars, [("host".to_string(), "http://127.0.0.1:8088".to_string()), ("title".to_string(), "buy milk".to_string())]);
        assert_eq!(doc.requests.len(), 3);
        let r = &doc.requests[0];
        assert_eq!((r.name.as_deref(), r.method.as_str(), r.url.as_str(), r.line), (Some("create"), "POST", "{{host}}/tasks", 5));
        assert_eq!(r.headers, [("Content-Type".to_string(), "application/json".to_string())]);
        assert_eq!(r.body, "{\"title\": \"{{title}}\"}");
        assert_eq!(doc.requests[1].url, "{{host}}/tasks?limit=10&done=false");
        assert_eq!(doc.requests[1].body, "");
        assert_eq!(doc.requests[2].name.as_deref(), Some("one"));
        assert_eq!((doc.requests[2].first, doc.requests[2].last), (16, 18));
    }

    #[test]
    fn a_bare_url_is_a_get_and_text_is_not_a_request() {
        assert_eq!(request_line("https://x.dev/a"), Some(("GET".into(), "https://x.dev/a".into())));
        assert_eq!(request_line("DELETE /a/1 HTTP/2"), Some(("DELETE".into(), "/a/1".into())));
        assert_eq!(request_line("hello there"), None);
    }

    #[test]
    fn variables_environments_and_responses_fill_in() {
        let doc = parse(FILE);
        let env: HashMap<String, String> = [("token".to_string(), "t-{{title}}".to_string())].into();
        let mut responses = HashMap::new();
        let cx = Context { vars: &doc.vars, env: &env, responses: &responses };
        assert_eq!(resolve("{{host}}/x?t={{token}}", &cx).unwrap(), "http://127.0.0.1:8088/x?t=t-buy milk");
        assert!(resolve("{{nope}}", &cx).unwrap_err().contains("not defined"));
        assert!(resolve("{{create.response.body.$.id}}", &cx).unwrap_err().contains("send the request named create first"));
        responses.insert(
            "create".to_string(),
            Response { body: r#"{"id": 7, "tags": [{"n": "a"}], "who": "x"}"#.into(), headers: vec![("x-id".into(), "9".into())], ..Default::default() },
        );
        let cx = Context { vars: &doc.vars, env: &env, responses: &responses };
        assert_eq!(resolve("{{create.response.body.$.id}}", &cx).unwrap(), "7");
        assert_eq!(resolve("{{create.response.body.$.tags[0].n}}", &cx).unwrap(), "a");
        assert_eq!(resolve("{{create.response.body.who}}", &cx).unwrap(), "x");
        assert_eq!(resolve("{{create.response.headers.X-Id}}", &cx).unwrap(), "9");
        let ready = prepare(&doc.requests[0], &cx, Path::new("/")).unwrap();
        assert_eq!(ready.body, br#"{"title": "buy milk"}"#);
    }

    #[test]
    fn dynamic_variables() {
        let id = dynamic_value("uuid").unwrap();
        assert_eq!(id.len(), 36);
        assert_eq!(id.as_bytes()[14], b'4');
        assert_ne!(id, dynamic_value("uuid").unwrap());
        assert!(dynamic_value("timestamp").unwrap().parse::<u64>().unwrap() > 1_700_000_000);
        let n: i64 = dynamic_value("randomInt 5 8").unwrap().parse().unwrap();
        assert!((5..8).contains(&n));
        assert_eq!(iso_time(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_time(1_709_251_199), "2024-02-29T23:59:59Z");
        assert!(dynamic_value("nope").is_err());
    }

    #[test]
    fn environments_merge_shared_and_private() {
        let public: serde_json::Value = serde_json::from_str(r#"{"$shared": {"v": "1", "host": "h"}, "dev": {"host": "localhost"}, "prod": {"host": "x.dev"}}"#).unwrap();
        let private: serde_json::Value = serde_json::from_str(r#"{"dev": {"token": "secret"}}"#).unwrap();
        let envs = merge_environments(public.as_object().unwrap(), private.as_object().unwrap());
        assert_eq!(envs.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), ["dev", "prod"]);
        let dev = &envs[0].1;
        assert_eq!((dev["host"].as_str(), dev["token"].as_str(), dev["v"].as_str()), ("localhost", "secret", "1"));
    }

    #[test]
    fn json_is_pretty_printed_in_its_own_order() {
        assert_eq!(json_pretty(r#"{"b":1,"a":[1,{"x":"y,z"}],"e":{}}"#), "{\n  \"b\": 1,\n  \"a\": [\n    1,\n    {\n      \"x\": \"y,z\"\n    }\n  ],\n  \"e\": {}\n}");
        assert_eq!(json_pretty("not json"), "not json");
        assert_eq!(markup_pretty("<a><b x=\"1\">t</b><br></a>"), "<a>\n  <b x=\"1\">\n    t\n  </b>\n  <br>\n</a>\n");
    }

    #[test]
    fn colors_for_requests_and_responses() {
        let named = |src: &str, text: &str| -> Vec<&'static str> {
            let spans = spans(src.as_bytes());
            let at = src.find(text).unwrap();
            spans.iter().filter(|s| s.start <= at && at < s.end).map(|s| crate::syntax::name_of(s.highlight)).collect()
        };
        assert_eq!(named(FILE, "POST"), ["keyword"]);
        assert_eq!(named(FILE, "/tasks HTTP"), ["string.special"]);
        assert_eq!(named(FILE, "{{host}}/tasks HTTP"), ["variable.builtin"]);
        assert_eq!(named(FILE, "Content-Type"), ["property"]);
        assert_eq!(named(FILE, "### List"), ["comment"]);
        assert_eq!(named(FILE, "create\nPOST"), ["function"]);
        assert_eq!(named(FILE, "\"title\": "), ["string"]);
        assert_eq!(named(FILE, "@host"), ["variable.parameter"]);
        let resp = Response { version: "HTTP/1.1".into(), status: 404, reason: "Not Found".into(), headers: vec![("content-type".into(), "text/html".into())], body: "<p class=\"x\">no</p>".into(), elapsed: Duration::from_millis(3) };
        let text = render(&resp);
        assert!(text.starts_with("HTTP/1.1 404 Not Found  ·  3 ms  ·  19 B\n"), "{text}");
        assert_eq!(named(&text, "404"), ["tag"]);
        assert_eq!(named(&text, "class"), ["attribute"]);
        assert_eq!(named(&text, "content-type"), ["property"]);
    }

    #[test]
    fn sends_to_a_local_server() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            // The whole request (headers, then the 2-byte body), so closing never resets the
            // client while it still writes.
            let mut req = String::new();
            let mut buf = [0u8; 4096];
            while !(req.contains("\r\n\r\n") && req.ends_with("{}")) {
                let n = s.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                req.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            let body = if req.starts_with("POST /tasks") && req.contains("x-a: 1") { r#"{"id":1}"# } else { "bad" };
            write!(s, "HTTP/1.1 201 Created\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        });
        let ready = Ready { method: "POST".into(), url: format!("http://{addr}/tasks"), headers: vec![("x-a".into(), "1".into())], body: b"{}".to_vec() };
        let resp = send(&ready).unwrap();
        assert_eq!((resp.status, resp.body.as_str()), (201, r#"{"id":1}"#));
        assert!(render(&resp).ends_with("{\n  \"id\": 1\n}\n"));
        // Nothing listening: an error, not a panic.
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert!(send(&Ready { method: "GET".into(), url: format!("http://{closed}/"), headers: vec![], body: vec![] }).is_err());
    }
}
