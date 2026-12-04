//! Database client, as vim-dadbod-ui: connections from config.toml (`[db.<name>] url = ...`)
//! and the project's .env (DATABASE_URL, MONGODB_URI); `▶ Run` on each statement of a .sql
//! file and `Space t` run the statement under the cursor (or the selection); Database:
//! Browse lists a connection's tables, Enter shows the first 100 rows and `d` the columns and
//! indexes.
//!
//! Queries go through the databases' own command line clients (`psql -X --csv`,
//! `mysql --batch`, `sqlite3 -csv -header`, `mongosh`) on a background thread with a
//! timeout: no driver crates, and the same connection URLs and auth the user already has
//! working. The result opens beside the file in the CSV table view.
//!
//! MongoDB, as the VS Code extension's playgrounds: a .mongodb.js file holds mongosh code,
//! and each block (lines up to a blank line) runs as one. Its last statement's value is the
//! result: a cursor gives its first 100 documents, one column per field.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use crate::app::App;
use crate::syntax::Language;

/// How long a query may run before it is stopped.
const TIMEOUT: Duration = Duration::from_secs(60);

/// What the result tabs' titles start with.
pub const RESULT: &str = "Result #";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Postgres,
    Mysql,
    Sqlite,
    Mongo,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Conn {
    pub name: String,
    pub url: String,
}

impl Conn {
    pub fn kind(&self) -> Option<Kind> {
        let scheme = self.url.split(':').next().unwrap_or("").to_ascii_lowercase();
        match scheme.as_str() {
            "postgres" | "postgresql" => Some(Kind::Postgres),
            "mysql" | "mariadb" => Some(Kind::Mysql),
            "sqlite" | "sqlite3" | "file" => Some(Kind::Sqlite),
            "mongodb" | "mongodb+srv" => Some(Kind::Mongo),
            _ if [".db", ".sqlite", ".sqlite3"].iter().any(|e| self.url.ends_with(e)) => Some(Kind::Sqlite),
            _ => None,
        }
    }

    /// The URL with its password hidden, to show.
    pub fn shown(&self) -> String {
        match (self.url.find("://"), self.url.rfind('@')) {
            (Some(s), Some(at)) if at > s => {
                let auth = &self.url[s + 3..at];
                match auth.split_once(':') {
                    Some((user, _)) => format!("{}{user}:***{}", &self.url[..s + 3], &self.url[at..]),
                    None => self.url.clone(),
                }
            }
            _ => self.url.clone(),
        }
    }
}

/// The .env keys a connection URL is read from, with the name the connection gets.
const DOTENV_KEYS: &[(&str, &str)] = &[("DATABASE_URL", ".env"), ("MONGODB_URI", ".env mongodb"), ("MONGO_URI", ".env mongodb"), ("MONGO_URL", ".env mongodb")];

/// A key's value in a .env file's text.
pub fn dotenv_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let l = l.trim();
        let l = l.strip_prefix("export ").unwrap_or(l);
        let v = l.strip_prefix(key)?.trim_start().strip_prefix('=')?.trim();
        let v = v.trim_matches(|c| c == '"' || c == '\'');
        (!v.is_empty()).then(|| v.to_string())
    })
}

/// The connections: config.toml's, then the project's .env DATABASE_URL and MONGODB_URI.
pub fn connections(root: &Path) -> Vec<Conn> {
    let mut out: Vec<Conn> = crate::toolbox::user_config().dbs.into_iter().map(|(name, url)| Conn { name, url }).collect();
    let env = std::fs::read_to_string(root.join(".env")).unwrap_or_default();
    for (key, name) in DOTENV_KEYS {
        if let Some(url) = dotenv_value(&env, key)
            && !out.iter().any(|c| c.url == url || c.name == *name)
        {
            out.push(Conn { name: name.to_string(), url });
        }
    }
    out
}

/// A statement of a .sql file: its first and last lines and its text.
#[derive(Clone, Debug, PartialEq)]
pub struct Statement {
    pub first: usize,
    pub last: usize,
    pub text: String,
}

/// The statements of a SQL text, split at `;` outside quotes ('', "", ``, $tag$...$tag$)
/// and comments (--, /* */). A statement's first line is its first line of code.
pub fn statements(text: &str) -> Vec<Statement> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let mut i = 0;
    let line_at = |pos: usize| b[..pos].iter().filter(|&&c| c == b'\n').count();
    let finish = |start: usize, end: usize, out: &mut Vec<Statement>| {
        let s = text[start..end].trim().to_string();
        if !s.is_empty() && s != ";" {
            out.push(Statement { first: line_at(start), last: line_at(end.saturating_sub(1).max(start)), text: s });
        }
    };
    while i < b.len() {
        let c = b[i];
        if c == b'-' && b.get(i + 1) == Some(&b'-') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i = text[i + 2..].find("*/").map_or(b.len(), |p| i + 2 + p + 2);
            continue;
        }
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let s = *start.get_or_insert(i);
        match c {
            b'\'' | b'"' | b'`' => {
                i += 1;
                while i < b.len() {
                    if b[i] == c {
                        // A doubled quote is one quote inside.
                        if b.get(i + 1) == Some(&c) {
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    if b[i] == b'\\' && c != b'"' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'$' => {
                // $tag$ ... $tag$ (PostgreSQL), else a plain $1.
                let tag_end = text[i + 1..].find(|ch: char| !(ch.is_alphanumeric() || ch == '_')).map(|p| i + 1 + p);
                match tag_end.filter(|&e| b[e] == b'$') {
                    Some(e) => {
                        let tag = &text[i..=e];
                        i = text[e + 1..].find(tag).map_or(b.len(), |p| e + 1 + p + tag.len());
                    }
                    None => i += 1,
                }
            }
            b';' => {
                finish(s, i + 1, &mut out);
                start = None;
                i += 1;
            }
            _ => i += 1,
        }
    }
    if let Some(s) = start {
        finish(s, b.len(), &mut out);
    }
    out
}

/// The statement the cursor's line belongs to: the one it is in, else the one before it
/// (blank lines and comments after a statement belong to it), else the first.
pub fn statement_at(list: &[Statement], line: usize) -> Option<&Statement> {
    list.iter().rev().find(|s| s.first <= line).or(list.first())
}

/// For each byte of JavaScript, whether it is code: not inside a string, a template or a
/// comment.
fn code_mask(b: &[u8]) -> Vec<bool> {
    let mut out = vec![true; b.len()];
    let mut i = 0;
    while i < b.len() {
        let (c, start) = (b[i], i);
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i = b[i + 2..].windows(2).position(|w| w == b"*/").map_or(b.len(), |p| i + 2 + p + 2);
        } else if matches!(c, b'\'' | b'"' | b'`') {
            i += 1;
            while i < b.len() && b[i] != c {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(b.len());
        } else {
            i += 1;
            continue;
        }
        out[start..i].iter_mut().for_each(|x| *x = false);
    }
    out
}

/// The change in bracket depth over code bytes `from..to`.
fn depth_change(b: &[u8], mask: &[bool], from: usize, to: usize) -> i32 {
    (from..to)
        .filter(|&p| mask[p])
        .map(|p| match b[p] {
            b'(' | b'[' | b'{' => 1,
            b')' | b']' | b'}' => -1,
            _ => 0,
        })
        .sum()
}

/// The blocks of a MongoDB playground: code up to a blank line outside brackets. Comment
/// lines before a block are left out, so a block's first line is its first line of code.
pub fn mongo_blocks(text: &str) -> Vec<Statement> {
    let b = text.as_bytes();
    let mask = code_mask(b);
    let mut out = Vec::new();
    // The open block: its first and last lines and their byte range.
    let mut block: Option<(usize, usize, usize, usize)> = None;
    let mut depth = 0;
    let finish = |block: Option<(usize, usize, usize, usize)>, out: &mut Vec<Statement>| {
        if let Some((first, last, from, to)) = block {
            out.push(Statement { first, last, text: text[from..to].trim().to_string() });
        }
    };
    let mut at = 0;
    for (n, line) in text.split_inclusive('\n').enumerate() {
        let range = at..at + line.len();
        at += line.len();
        if line.trim().is_empty() {
            if depth <= 0 {
                finish(block.take(), &mut out);
                depth = 0;
            }
            continue;
        }
        let has_code = range.clone().any(|p| mask[p] && !b[p].is_ascii_whitespace());
        match block.as_mut() {
            None if !has_code => continue,
            None => block = Some((n, n, range.start, range.end)),
            Some(open) => {
                open.1 = n;
                open.3 = range.end;
            }
        }
        depth += depth_change(b, &mask, range.start, range.end);
    }
    finish(block, &mut out);
    out
}

/// A mongosh script that runs `code` and prints its last statement's value as relaxed
/// Extended JSON on one line: a cursor's first `limit` documents, `null` when the last
/// statement is a declaration or loop. The code runs as mongosh's own top level, so its
/// calls are awaited as they are when typed into mongosh.
pub fn mongo_script(code: &str, limit: usize) -> String {
    const RESULT: &str = "__codeos_result";
    let code = code.trim().trim_end_matches(';').trim_end();
    let b = code.as_bytes();
    let mask = code_mask(b);
    // Where the last top-level statement starts: after the last `;` outside brackets, or
    // a line break where a new statement begins (not a `.chain()` or an operator's operand).
    let mut depth = 0;
    let mut last = 0;
    for p in 0..b.len() {
        if !mask[p] {
            continue;
        }
        match b[p] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b';' if depth == 0 => last = p + 1,
            b'\n' if depth == 0 => {
                let before = (0..p).rev().find(|&q| mask[q] && !b[q].is_ascii_whitespace()).map(|q| b[q]);
                let after = (p..b.len()).find(|&q| mask[q] && !b[q].is_ascii_whitespace()).map(|q| b[q]);
                let continues = before.is_some_and(|c| b".,(=+-*/%&|?:<>!".contains(&c)) || after.is_some_and(|c| b".)]},?:+-*/%&|=<>".contains(&c));
                if !continues {
                    last = p + 1;
                }
            }
            _ => {}
        }
    }
    let (head, tail) = code.split_at(last);
    let tail = tail.trim();
    let word = tail.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
    let declares = ["const", "let", "var", "function", "class", "if", "for", "while", "do", "try", "switch", "return", "async", "import", "export"].contains(&word);
    let capture = if tail.is_empty() || declares { format!("{tail}\nlet {RESULT} = null;") } else { format!("let {RESULT} = (\n{tail}\n);") };
    format!(
        "{head}\n{capture}\n\
         if ({RESULT} && typeof {RESULT}.toArray === 'function') {{ if (typeof {RESULT}.limit === 'function') {RESULT} = {RESULT}.limit({limit}); {RESULT} = {RESULT}.toArray(); }}\n\
         print(EJSON.stringify({RESULT} === undefined ? null : {RESULT}, {{ relaxed: true }}));\n"
    )
}

/// A value of relaxed Extended JSON as a table cell: an ObjectId's hex, a date's time, a
/// number's digits, strings as they are, other documents and arrays as compact JSON.
fn mongo_cell(v: &serde_json::Value) -> String {
    use serde_json::Value;
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Object(o) if o.len() == 1 => {
            let (k, inner) = o.iter().next().expect("one entry");
            match (k.as_str(), inner) {
                ("$oid" | "$numberLong" | "$numberDecimal" | "$numberDouble" | "$symbol", Value::String(s)) => s.clone(),
                ("$date", Value::String(s)) => s.clone(),
                ("$date", Value::Object(d)) => d.get("$numberLong").map(mongo_cell).unwrap_or_else(|| inner.to_string()),
                _ => v.to_string(),
            }
        }
        other => other.to_string(),
    }
}

fn csv_field(s: &str) -> String {
    let s = s.replace(['\n', '\r'], " ");
    if s.contains([',', '"']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s }
}

/// mongosh's output (from `mongo_script`) as CSV: documents as rows with a column per field
/// (in the order fields first appear), a single document as one row, any other value as a
/// `result` column. Lines mongosh prints before the result (warnings, `print` calls) are
/// skipped.
pub fn mongo_csv(output: &str) -> Result<String, String> {
    use serde_json::Value;
    let line = output.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
    let value: Value = serde_json::from_str(line).map_err(|e| format!("mongosh printed what CodeOS can't read ({e}): {}", line.chars().take(200).collect::<String>()))?;
    let rows: Vec<Value> = match value {
        Value::Null => return Ok(String::new()),
        Value::Array(list) => list,
        v @ Value::Object(_) => vec![v],
        v => return Ok(format!("result\n{}\n", csv_field(&mongo_cell(&v)))),
    };
    if rows.is_empty() {
        return Ok(String::new());
    }
    if !rows.iter().all(Value::is_object) {
        let body: Vec<String> = rows.iter().map(|v| csv_field(&mongo_cell(v))).collect();
        return Ok(format!("value\n{}\n", body.join("\n")));
    }
    let mut columns: Vec<String> = Vec::new();
    for r in &rows {
        for k in r.as_object().into_iter().flat_map(|o| o.keys()) {
            if !columns.contains(k) {
                columns.push(k.clone());
            }
        }
    }
    let mut out = columns.iter().map(|c| csv_field(c)).collect::<Vec<_>>().join(",");
    out.push('\n');
    for r in &rows {
        let cells: Vec<String> = columns.iter().map(|c| r.get(c).map(mongo_cell).map(|s| csv_field(&s)).unwrap_or_default()).collect();
        out.push_str(&cells.join(","));
        out.push('\n');
    }
    Ok(out)
}

/// The parts of a mysql:// URL: host, port, user, password, database.
fn mysql_parts(url: &str) -> (String, String, String, String, String) {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let (auth, hostpart) = rest.rsplit_once('@').unwrap_or(("", rest));
    let (user, pass) = auth.split_once(':').unwrap_or((auth, ""));
    let (hostport, db) = hostpart.split_once('/').unwrap_or((hostpart, ""));
    let db = db.split('?').next().unwrap_or("");
    let (host, port) = hostport.split_once(':').unwrap_or((hostport, "3306"));
    let decode = |s: &str| s.replace("%40", "@").replace("%3A", ":").replace("%2F", "/");
    (decode(host), port.to_string(), decode(user), decode(pass), decode(db))
}

/// A sqlite URL's file, relative to `root`.
fn sqlite_path(url: &str, root: &Path) -> PathBuf {
    let rest = ["sqlite3://", "sqlite://", "sqlite3:", "sqlite:", "file:"].iter().find_map(|p| url.strip_prefix(p)).unwrap_or(url);
    let rest = rest.split('?').next().unwrap_or(rest);
    let path = Path::new(rest);
    if path.is_absolute() { path.to_path_buf() } else { root.join(path) }
}

/// How many documents a cursor's result shows, as a table's rows do.
const MONGO_LIMIT: usize = 100;

/// The client command that runs `query` on a connection (on its stdin, or for mongosh in
/// the command), the query's stdin, and the separator of its output. mongosh's output is
/// turned into CSV by `mongo_csv`.
pub fn command(conn: &Conn, root: &Path, query: &str) -> Result<(Command, String, u8), String> {
    if conn.kind() == Some(Kind::Mongo) {
        let mut c = Command::new("mongosh");
        c.args(["--quiet", "--norc", &conn.url, "--eval"]).arg(mongo_script(query, MONGO_LIMIT));
        return Ok((c, String::new(), b','));
    }
    let (c, sep) = sql_command(conn, root)?;
    Ok((c, query.to_string(), sep))
}

/// The client command for a SQL connection, and the separator of its output.
fn sql_command(conn: &Conn, root: &Path) -> Result<(Command, u8), String> {
    match conn.kind() {
        Some(Kind::Postgres) => {
            let mut c = Command::new("psql");
            c.args(["-X", "--csv", "-v", "ON_ERROR_STOP=1", "-d", &conn.url, "-f", "-"]).env("PGCONNECT_TIMEOUT", "10");
            Ok((c, b','))
        }
        Some(Kind::Mysql) => {
            let (host, port, user, pass, db) = mysql_parts(&conn.url);
            let mut c = Command::new("mysql");
            c.args(["--batch", "--host", &host, "--port", &port, "--connect-timeout", "10"]);
            if !user.is_empty() {
                c.args(["--user", &user]);
            }
            if !db.is_empty() {
                c.args(["--database", &db]);
            }
            // The password through the environment, not the command line ps shows.
            if !pass.is_empty() {
                c.env("MYSQL_PWD", pass);
            }
            Ok((c, b'\t'))
        }
        Some(Kind::Sqlite) => {
            let mut c = Command::new("sqlite3");
            c.args(["-csv", "-header", "-bail"]).arg(sqlite_path(&conn.url, root));
            Ok((c, b','))
        }
        Some(Kind::Mongo) => unreachable!("mongosh is built by command"),
        None => Err(format!("{}: {}", conn.name, NOT_A_URL)),
    }
}

const NOT_A_URL: &str = "not a postgres://, mysql://, mongodb:// or sqlite: URL";

/// Runs a client with `input` on stdin; its output, or the error it printed.
pub fn run(mut cmd: Command, input: &str, timeout: Duration) -> Result<String, String> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("{program} is not installed (or not on PATH)"),
        _ => format!("Can't start {program}: {e}"),
    })?;
    if let Some(mut stdin) = child.stdin.take() {
        let input = input.to_string();
        std::thread::spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
    }
    let read = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut s = String::new();
            if let Some(mut r) = r {
                let _ = r.read_to_string(&mut s);
            }
            s
        })
    };
    let out = read(child.stdout.take().map(|r| Box::new(r) as Box<dyn Read + Send>));
    let err = read(child.stderr.take().map(|r| Box::new(r) as Box<dyn Read + Send>));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{program} took longer than {} s and was stopped", timeout.as_secs()));
            }
        }
    };
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    if status.success() { Ok(out) } else { Err(if err.trim().is_empty() { format!("{program} failed ({status})") } else { err.trim().to_string() }) }
}

/// An identifier quoted for the database.
fn ident(kind: Kind, name: &str) -> String {
    match kind {
        Kind::Mysql => format!("`{}`", name.replace('`', "``")),
        Kind::Mongo => serde_json::Value::from(name).to_string(),
        _ => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// The query that lists a database's tables: schema, name, type.
pub fn tables_query(kind: Kind) -> &'static str {
    match kind {
        Kind::Postgres => {
            "select table_schema, table_name, table_type from information_schema.tables where table_schema not in ('pg_catalog', 'information_schema') order by 1, 2;"
        }
        Kind::Mysql => "select table_schema, table_name, table_type from information_schema.tables where table_schema = database() order by 2;",
        Kind::Sqlite => "select 'main', name, type from sqlite_master where type in ('table', 'view') and name not like 'sqlite_%' order by name;",
        Kind::Mongo => "db.getCollectionInfos({}, { nameOnly: true }).map(c => ({ schema: db.getName(), name: c.name, type: c.type })).sort((a, b) => a.name.localeCompare(b.name))",
    }
}

/// The first 100 rows of a table.
pub fn rows_query(kind: Kind, schema: &str, table: &str) -> String {
    if kind == Kind::Mongo {
        return format!("db.getCollection({}).find()", ident(kind, table));
    }
    let name = if kind == Kind::Sqlite || schema.is_empty() { ident(kind, table) } else { format!("{}.{}", ident(kind, schema), ident(kind, table)) };
    format!("select * from {name} limit 100;")
}

/// A table's columns (type, null, default) then its indexes, as rows of kind, name, detail.
/// A collection has no columns: its fields are those of its first 100 documents, with the
/// types seen.
pub fn columns_query(kind: Kind, schema: &str, table: &str) -> String {
    let (s, t) = (literal(schema), literal(table));
    match kind {
        Kind::Mongo => format!(
            "const c = db.getCollection({}); const seen = {{}};\n\
             c.find().limit(100).toArray().forEach(d => Object.keys(d).forEach(k => {{ const v = d[k]; \
             const t = v === null ? 'null' : Array.isArray(v) ? 'array' : v instanceof Date ? 'date' : (v && v._bsontype) ? v._bsontype : typeof v; \
             (seen[k] = seen[k] || []).includes(t) || seen[k].push(t); }}));\n\
             Object.keys(seen).map(k => ({{ kind: 'field', name: k, detail: seen[k].join(' | ') }}))\
             .concat(c.getIndexes().map(i => ({{ kind: 'index', name: i.name, detail: JSON.stringify(i.key) + (i.unique ? ' unique' : '') }})))",
            ident(kind, table)
        ),
        Kind::Postgres => format!(
            "select kind, name, detail from (\
             select 1 as k, ordinal_position as o, 'column' as kind, column_name::text as name, \
             data_type || case when is_nullable = 'NO' then ' not null' else '' end || coalesce(' default ' || column_default, '') as detail \
             from information_schema.columns where table_schema = {s} and table_name = {t} \
             union all select 2, 0, 'index', indexname::text, indexdef from pg_indexes where schemaname = {s} and tablename = {t}\
             ) x order by k, o, name;"
        ),
        Kind::Mysql => format!(
            "select kind, name, detail from (\
             select 1 as k, ordinal_position as o, 'column' as kind, column_name as name, \
             concat(column_type, if(is_nullable = 'NO', ' not null', ''), coalesce(concat(' default ', column_default), '')) as detail \
             from information_schema.columns where table_schema = database() and table_name = {t} \
             union all select 2, 0, 'index', index_name, concat(if(non_unique = 0, 'unique ', ''), '(', group_concat(column_name order by seq_in_index), ')') \
             from information_schema.statistics where table_schema = database() and table_name = {t} group by index_name, non_unique\
             ) x order by k, o, name;"
        ),
        Kind::Sqlite => format!(
            "select 'column' as kind, name, type || case when \"notnull\" then ' not null' else '' end || coalesce(' default ' || dflt_value, '') as detail \
             from pragma_table_info({t}) \
             union all select 'index', name, coalesce(sql, 'automatic') from sqlite_master where type = 'index' and tbl_name = {t};"
        ),
    }
}

/// Whether a tab is a query's result with rows, which shows as a table.
pub fn is_result_table(e: &crate::editor::Editor) -> bool {
    e.file.path.is_none() && e.file.title.as_deref().is_some_and(|t| t.starts_with(RESULT)) && e.file.language.and_then(crate::csv::separator).is_some()
}

// ---- in the editor -----------------------------------------------------------------------

/// The statement a query came from, for its lens: the file, its revision and the line.
type Lens = Option<(PathBuf, u64, usize)>;

/// The last result of a statement, for its lens.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Running,
    Rows(usize),
    Failed,
}

enum Job {
    /// A query whose result opens beside the file; the statement's lens, when it has one.
    Query { label: String, lens: Lens },
    /// The tables of a connection, for Browse.
    Tables { conn: String },
}

struct Pending {
    rx: Receiver<Result<String, String>>,
    job: Job,
    sep: u8,
    started: Instant,
}

#[derive(Default)]
pub struct State {
    /// The connection .sql files run against, by name.
    pub chosen: Option<String>,
    /// The last result of each statement: by file, its revision and the statement's line.
    pub outcomes: std::collections::HashMap<(PathBuf, usize), (u64, Outcome)>,
    /// A statement waiting for a connection to be chosen.
    waiting: Option<(String, Lens)>,
    pending: Vec<Pending>,
    /// Counts results, so each result tab has its own title.
    runs: usize,
}

impl App {
    fn db_conn(&self, name: &str) -> Option<Conn> {
        connections(&self.root).into_iter().find(|c| c.name == name)
    }

    /// The connections the current file runs on: MongoDB ones for a playground, the SQL
    /// ones for a .sql file, all of them elsewhere.
    fn connections_here(&self) -> Vec<Conn> {
        let language = self.current().and_then(|e| e.file.language);
        connections(&self.root)
            .into_iter()
            .filter(|c| match language {
                Some(Language::MongoDb) => c.kind() == Some(Kind::Mongo),
                Some(Language::Sql) => c.kind() != Some(Kind::Mongo),
                _ => true,
            })
            .collect()
    }

    /// Space t, or ▶ Run, in a .sql file or a MongoDB playground: the selection, else the
    /// statement (a playground's block) at the cursor.
    pub fn run_statement(&mut self) {
        let Some(e) = self.current() else { return };
        let mongo = match e.file.language {
            Some(Language::Sql) => false,
            Some(Language::MongoDb) => true,
            _ => {
                self.message = Some("Database: Run Statement works in a .sql or .mongodb.js file".into());
                return;
            }
        };
        let (sql, lens) = match e.selected_text().filter(|t| !t.trim().is_empty()) {
            Some(text) => (text, None),
            None => {
                let text = e.file.text.to_string();
                let list = if mongo { mongo_blocks(&text) } else { statements(&text) };
                let Some(s) = statement_at(&list, e.line_of(e.cursor)) else {
                    self.message = Some(if mongo { "No MongoDB code in this file" } else { "No SQL statement in this file" }.into());
                    return;
                };
                let lens = e.file.path.clone().map(|p| (p, e.file.revision(), s.first));
                (s.text.clone(), lens)
            }
        };
        let conns = self.connections_here();
        let chosen = self.db.chosen.clone().filter(|c| conns.iter().any(|x| &x.name == c));
        match (chosen, conns.len()) {
            (Some(name), _) => self.start_query(&name, sql, lens),
            (None, 0) if mongo => self.message = Some("No MongoDB: add [db.<name>] url = \"mongodb://...\" to config.toml, or MONGODB_URI to .env".into()),
            (None, 0) => self.message = Some("No database: add [db.<name>] url = \"postgres://...\" to config.toml, or DATABASE_URL to .env".into()),
            (None, 1) => {
                let name = conns[0].name.clone();
                self.start_query(&name, sql, lens);
            }
            (None, _) => {
                self.db.waiting = Some((sql, lens));
                self.pick_connection(crate::toolbox::Picker::DbConnection);
            }
        }
    }

    /// Database: Choose Connection (and Browse's first step): the connections to pick from.
    pub fn pick_connection(&mut self, picker: crate::toolbox::Picker) {
        let conns = if picker == crate::toolbox::Picker::DbConnection { self.connections_here() } else { connections(&self.root) };
        if conns.is_empty() {
            self.message = Some("No database: add [db.<name>] url = \"postgres://...\" to config.toml, or DATABASE_URL to .env".into());
            return;
        }
        let items = conns
            .iter()
            .map(|c| {
                let current = if self.db.chosen.as_ref() == Some(&c.name) { "current · " } else { "" };
                crate::palette::Item { label: c.name.clone(), detail: format!("{current}{}", c.shown()), target: crate::palette::Target::Tool(c.name.clone()) }
            })
            .collect();
        self.open_tool_picker(picker, items);
    }

    /// A connection chosen for .sql files; a statement that waited for it runs.
    pub fn choose_connection(&mut self, name: String) {
        self.message = Some(format!("Database: {name}"));
        self.db.chosen = Some(name.clone());
        if let Some((sql, lens)) = self.db.waiting.take() {
            self.start_query(&name, sql, lens);
        }
    }

    fn start_query(&mut self, conn: &str, sql: String, lens: Lens) {
        let first = sql.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("--")).unwrap_or("").to_string();
        let label = format!("{conn}: {}", first.chars().take(60).collect::<String>());
        if let Some((path, rev, line)) = &lens {
            self.db.outcomes.insert((path.clone(), *line), (*rev, Outcome::Running));
        }
        self.db_job(conn, sql, Job::Query { label, lens });
    }

    fn db_job(&mut self, conn: &str, sql: String, job: Job) {
        let Some(c) = self.db_conn(conn) else {
            self.message = Some(format!("No connection named {conn}"));
            return;
        };
        let (cmd, input, sep) = match command(&c, &self.root, &sql) {
            Ok(x) => x,
            Err(e) => {
                self.message = Some(e);
                return;
            }
        };
        self.message = Some(format!("Running on {conn} …"));
        let mongo = c.kind() == Some(Kind::Mongo);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let result = run(cmd, &input, TIMEOUT);
            let _ = tx.send(if mongo { result.and_then(|out| mongo_csv(&out)) } else { result });
        });
        self.db.pending.push(Pending { rx, job, sep, started: Instant::now() });
    }

    /// Results that arrived; returns whether any did.
    pub fn db_poll(&mut self) -> bool {
        let mut done = Vec::new();
        self.db.pending.retain_mut(|p| match p.rx.try_recv() {
            Ok(result) => {
                done.push((std::mem::replace(&mut p.job, Job::Tables { conn: String::new() }), p.sep, p.started.elapsed(), result));
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
        });
        let any = !done.is_empty();
        for (job, sep, took, result) in done {
            match job {
                Job::Query { label, lens } => self.show_result(&label, lens, sep, took, result),
                Job::Tables { conn } => self.show_tables(&conn, sep, result),
            }
        }
        any
    }

    fn show_result(&mut self, label: &str, lens: Lens, sep: u8, took: Duration, result: Result<String, String>) {
        self.db.runs += 1;
        let ms = took.as_millis();
        let (file, outcome) = match result {
            Ok(text) if text.trim().is_empty() => {
                self.message = Some(format!("{label}: done in {ms} ms, no rows"));
                (crate::file::File::view(format!("{RESULT}{} · done · {ms} ms", self.db.runs), ropey::Rope::from_str("(no rows)\n"), None), Outcome::Rows(0))
            }
            Ok(text) => {
                let rows = crate::csv::parse(&text, sep).rows.len().saturating_sub(1);
                let what = if rows == 1 { "1 row".to_string() } else { format!("{rows} rows") };
                self.message = Some(format!("{label}: {what} in {ms} ms"));
                let language = if sep == b'\t' { Language::Tsv } else { Language::Csv };
                (crate::file::File::view(format!("{RESULT}{} · {what} · {ms} ms", self.db.runs), ropey::Rope::from_str(&text), Some(language)), Outcome::Rows(rows))
            }
            Err(e) => {
                self.message = Some(format!("{label}: {}", e.lines().next().unwrap_or("")));
                (crate::file::File::view(format!("{RESULT}{} · error", self.db.runs), ropey::Rope::from_str(&format!("{e}\n")), None), Outcome::Failed)
            }
        };
        if let Some((path, rev, line)) = lens {
            self.db.outcomes.insert((path, line), (rev, outcome));
        }
        self.show_beside(file, RESULT);
    }

    /// Database: Browse: the connections, then the chosen one's tables.
    pub fn browse_database(&mut self) {
        self.pick_connection(crate::toolbox::Picker::DbBrowse);
    }

    /// Lists a connection's tables (when they arrive, in `show_tables`).
    pub fn browse_tables(&mut self, conn: String) {
        let Some(kind) = self.db_conn(&conn).and_then(|c| c.kind()) else {
            self.message = Some(format!("{conn}: {NOT_A_URL}"));
            return;
        };
        self.db_job(&conn.clone(), tables_query(kind).to_string(), Job::Tables { conn });
    }

    fn show_tables(&mut self, conn: &str, sep: u8, result: Result<String, String>) {
        let text = match result {
            Ok(t) => t,
            Err(e) => {
                self.message = Some(format!("{conn}: {}", e.lines().next().unwrap_or("")));
                return;
            }
        };
        let table = crate::csv::parse(&text, sep);
        let items: Vec<crate::palette::Item> = table
            .rows
            .iter()
            .skip(1)
            .filter(|r| r.len() >= 2)
            .map(|r| {
                let (schema, name) = (r[0].as_str(), r[1].as_str());
                let label = if schema.is_empty() || schema == "main" { name.to_string() } else { format!("{schema}.{name}") };
                let kind = r.get(2).map(|k| k.to_lowercase().replace("base ", "")).unwrap_or_default();
                crate::palette::Item { label, detail: kind, target: crate::palette::Target::Tool(format!("{conn}\t{schema}\t{name}")) }
            })
            .collect();
        let (tables, rows, columns) = match self.db_conn(conn).and_then(|c| c.kind()) {
            Some(Kind::Mongo) => ("collections", "documents", "fields"),
            _ => ("tables", "rows", "columns"),
        };
        if items.is_empty() {
            self.message = Some(format!("{conn} has no {tables}"));
            return;
        }
        self.message = Some(format!("{conn}: {} {tables} · Enter: first 100 {rows} · d (or Tab): {columns} and indexes", items.len()));
        self.open_tool_picker(crate::toolbox::Picker::DbTables, items);
    }

    /// Enter on a table (its first 100 rows) or `d` (its columns and indexes).
    pub fn open_table(&mut self, value: &str, columns: bool) {
        let mut parts = value.splitn(3, '\t');
        let (Some(conn), Some(schema), Some(table)) = (parts.next(), parts.next(), parts.next()) else { return };
        let Some(kind) = self.db_conn(conn).and_then(|c| c.kind()) else { return };
        let (rows, cols) = if kind == Kind::Mongo { ("documents of", "fields of") } else { ("rows of", "columns of") };
        let (sql, what) = if columns { (columns_query(kind, schema, table), cols) } else { (rows_query(kind, schema, table), rows) };
        let label = format!("{conn}: {what} {table}");
        self.db_job(conn, sql, Job::Query { label, lens: None });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_split_outside_quotes_and_comments() {
        let src = "-- tasks\nselect 'a;b', \"c;d\" from t;\n\n/* x; y */\ninsert into t values ($$x;y$$, $tag$ ; $tag$);\nupdate t set n = 'it''s;'\n  where id = 1;\nselect 1";
        let list = statements(src);
        let firsts: Vec<(usize, usize)> = list.iter().map(|s| (s.first, s.last)).collect();
        assert_eq!(firsts, [(1, 1), (4, 4), (5, 6), (7, 7)]);
        assert_eq!(list[0].text, "select 'a;b', \"c;d\" from t;");
        assert_eq!(list[2].text, "update t set n = 'it''s;'\n  where id = 1;");
        assert_eq!(list[3].text, "select 1");
        // The cursor on a blank line or a comment after a statement belongs to it.
        assert_eq!(statement_at(&list, 2).unwrap().first, 1);
        assert_eq!(statement_at(&list, 0).unwrap().first, 1);
        assert_eq!(statement_at(&list, 6).unwrap().first, 5);
        assert!(statements("-- only a comment\n").is_empty());
    }

    #[test]
    fn connections_and_their_commands() {
        let pg = Conn { name: "pg".into(), url: "postgres://me:secret@localhost:5433/app?sslmode=disable".into() };
        assert_eq!(pg.kind(), Some(Kind::Postgres));
        assert_eq!(pg.shown(), "postgres://me:***@localhost:5433/app?sslmode=disable");
        let (cmd, input, sep) = command(&pg, Path::new("/p"), "select 1;").unwrap();
        assert_eq!(input, "select 1;");
        assert_eq!(sep, b',');
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["-X", "--csv", "-v", "ON_ERROR_STOP=1", "-d", &pg.url, "-f", "-"]);

        let my = Conn { name: "my".into(), url: "mysql://root:p%40ss@db:3307/shop".into() };
        let (cmd, _, sep) = command(&my, Path::new("/p"), "").unwrap();
        assert_eq!(sep, b'\t');
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["--batch", "--host", "db", "--port", "3307", "--connect-timeout", "10", "--user", "root", "--database", "shop"]);
        assert!(cmd.get_envs().any(|(k, v)| k == "MYSQL_PWD" && v.is_some_and(|v| v == "p@ss")));
        assert!(!args.iter().any(|a| a.contains("p@ss")));

        let lite = Conn { name: "l".into(), url: "sqlite:data/app.db".into() };
        let (cmd, _, _) = command(&lite, Path::new("/p"), "").unwrap();
        assert_eq!(cmd.get_args().last().unwrap(), "/p/data/app.db");
        assert_eq!(sqlite_path("sqlite:///tmp/x.db", Path::new("/p")), PathBuf::from("/tmp/x.db"));
        assert!(command(&Conn { name: "x".into(), url: "redis://x".into() }, Path::new("/"), "").is_err());

        let mongo = Conn { name: "m".into(), url: "mongodb+srv://me:pw@cluster0.example.net/shop".into() };
        assert_eq!(mongo.kind(), Some(Kind::Mongo));
        assert_eq!(mongo.shown(), "mongodb+srv://me:***@cluster0.example.net/shop");
        let (cmd, input, sep) = command(&mongo, Path::new("/p"), "db.orders.find()").unwrap();
        assert_eq!((cmd.get_program().to_str(), input.as_str(), sep), (Some("mongosh"), "", b','));
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args[..4], ["--quiet", "--norc", &mongo.url, "--eval"]);
        assert!(args[4].contains("db.orders.find()"));

        assert_eq!(dotenv_value("A=1\nexport DATABASE_URL=\"postgres://u@h/d\"\n", "DATABASE_URL"), Some("postgres://u@h/d".into()));
        assert_eq!(dotenv_value("DATABASE_URLS=x\n", "DATABASE_URL"), None);
        assert_eq!(dotenv_value("MONGODB_URI='mongodb://localhost/app'\n", "MONGODB_URI"), Some("mongodb://localhost/app".into()));
    }

    #[test]
    fn identifiers_and_values_are_quoted() {
        assert_eq!(rows_query(Kind::Postgres, "public", "my \"t\""), "select * from \"public\".\"my \"\"t\"\"\" limit 100;");
        assert_eq!(rows_query(Kind::Mysql, "shop", "a`b"), "select * from `shop`.`a``b` limit 100;");
        assert_eq!(rows_query(Kind::Sqlite, "main", "t"), "select * from \"t\" limit 100;");
        assert!(columns_query(Kind::Postgres, "public", "o'k").contains("table_name = 'o''k'"));
    }

    #[test]
    fn sqlite_results_parse_as_a_table() {
        if Command::new("sqlite3").arg("-version").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("codeos-db-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = Conn { name: "t".into(), url: format!("sqlite:{}", dir.join("t.db").display()) };
        let (cmd, input, sep) = command(&conn, &dir, "create table t (id integer primary key, name text not null);\ninsert into t (name) values ('a, b'), ('c');\nselect * from t;").unwrap();
        let out = run(cmd, &input, TIMEOUT).unwrap();
        let table = crate::csv::parse(&out, sep);
        assert_eq!(table.rows, [vec!["id", "name"], vec!["1", "a, b"], vec!["2", "c"]]);

        let (cmd, input, _) = command(&conn, &dir, tables_query(Kind::Sqlite)).unwrap();
        let out = run(cmd, &input, TIMEOUT).unwrap();
        assert_eq!(crate::csv::parse(&out, sep).rows[1], ["main", "t", "table"]);
        let (cmd, input, _) = command(&conn, &dir, &columns_query(Kind::Sqlite, "main", "t")).unwrap();
        let out = run(cmd, &input, TIMEOUT).unwrap();
        let rows = crate::csv::parse(&out, sep).rows;
        assert_eq!(rows[2], ["column", "name", "TEXT not null"]);

        let (cmd, input, _) = command(&conn, &dir, "select * from nope;").unwrap();
        let err = run(cmd, &input, TIMEOUT).unwrap_err();
        assert!(err.contains("no such table"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_playground_splits_into_blocks_at_blank_lines() {
        let src = "// orders\n\ndb.orders.find({ status: 'paid' })\n  .sort({ total: -1 })\n\nconst o = db.orders.findOne({\n\n  customer: 'a;\\n\\nb' })\ndb.orders.find({ total: { $lt: o.total } })\n\n/* only a comment */\n";
        let list = mongo_blocks(src);
        let lines: Vec<(usize, usize)> = list.iter().map(|s| (s.first, s.last)).collect();
        // The blank line inside findOne({ ... }) does not end its block.
        assert_eq!(lines, [(2, 3), (5, 8)]);
        assert_eq!(list[0].text, "db.orders.find({ status: 'paid' })\n  .sort({ total: -1 })");
        assert_eq!(statement_at(&list, 9).unwrap().first, 5);
    }

    #[test]
    fn a_playground_block_prints_its_last_statement() {
        // The last statement, after a line break that starts a new one, is the result.
        let s = mongo_script("const o = db.orders.findOne()\ndb.orders.find({ total: o.total });", 100);
        assert!(s.starts_with("const o = db.orders.findOne()\n\nlet __codeos_result = (\ndb.orders.find({ total: o.total })\n);"), "{s}");
        assert!(s.contains("__codeos_result.limit(100)"));
        // A chain over lines is one statement; a declaration last prints null.
        let s = mongo_script("db.orders\n  .find()\n  .sort({ a: 1 })", 100);
        assert!(s.starts_with("\nlet __codeos_result = (\ndb.orders\n  .find()\n  .sort({ a: 1 })\n);"), "{s}");
        let s = mongo_script("const n = db.orders.countDocuments()", 100);
        assert!(s.starts_with("\nconst n = db.orders.countDocuments()\nlet __codeos_result = null;"), "{s}");
        // A `;` in a string or comment is not the end of a statement.
        let s = mongo_script("db.a.find({ s: 'x;y' }) // a; b", 100);
        assert!(s.starts_with("\nlet __codeos_result = (\ndb.a.find({ s: 'x;y' }) // a; b\n);"), "{s}");
    }

    #[test]
    fn mongosh_output_becomes_a_table() {
        let out = "some warning\n[{\"_id\":{\"$oid\":\"6b12\"},\"customer\":\"Andi, Jr\",\"total\":125000,\"items\":[{\"sku\":\"teh\"}],\"created\":{\"$date\":\"2026-12-01T09:00:00Z\"}},{\"_id\":{\"$oid\":\"6b13\"},\"customer\":\"Budi\",\"address\":{\"city\":\"Jakarta\"}}]\n";
        let table = crate::csv::parse(&mongo_csv(out).unwrap(), b',').rows;
        assert_eq!(table[0], ["_id", "customer", "total", "items", "created", "address"]);
        assert_eq!(table[1], ["6b12", "Andi, Jr", "125000", "[{\"sku\":\"teh\"}]", "2026-12-01T09:00:00Z", ""]);
        assert_eq!(table[2], ["6b13", "Budi", "", "", "", "{\"city\":\"Jakarta\"}"]);
        assert_eq!(mongo_csv("3\n").unwrap(), "result\n3\n");
        assert_eq!(mongo_csv("[]\n").unwrap(), "");
        assert_eq!(mongo_csv("null\n").unwrap(), "");
        let one = crate::csv::parse(&mongo_csv("{\"acknowledged\":true,\"matchedCount\":1}").unwrap(), b',').rows;
        assert_eq!(one, [vec!["acknowledged", "matchedCount"], vec!["true", "1"]]);
        assert!(mongo_csv("Error: boom").is_err());
    }

    #[test]
    fn a_slow_client_is_stopped() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 5"]);
        let err = run(cmd, "", Duration::from_millis(200)).unwrap_err();
        assert!(err.contains("was stopped"), "{err}");
    }
}
