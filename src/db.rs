//! Database client, as vim-dadbod-ui: connections from config.toml (`[db.<name>] url = ...`)
//! and the project's .env (DATABASE_URL); `▶ Run` on each statement of a .sql file and
//! `Space t` run the statement under the cursor (or the selection); Database: Browse lists
//! a connection's tables, Enter shows the first 100 rows and `d` the columns and indexes.
//!
//! Queries go through the databases' own command line clients (`psql -X --csv`,
//! `mysql --batch`, `sqlite3 -csv -header`) on a background thread with a timeout: no
//! driver crates, and the same connection URLs and auth the user already has working. The
//! result opens beside the file in the CSV table view.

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

/// DATABASE_URL from a .env file's text.
pub fn dotenv_url(text: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let l = l.trim();
        let l = l.strip_prefix("export ").unwrap_or(l);
        let v = l.strip_prefix("DATABASE_URL")?.trim_start().strip_prefix('=')?.trim();
        let v = v.trim_matches(|c| c == '"' || c == '\'');
        (!v.is_empty()).then(|| v.to_string())
    })
}

/// The connections: config.toml's, then the project's .env DATABASE_URL.
pub fn connections(root: &Path) -> Vec<Conn> {
    let mut out: Vec<Conn> = crate::toolbox::user_config().dbs.into_iter().map(|(name, url)| Conn { name, url }).collect();
    if let Some(url) = std::fs::read_to_string(root.join(".env")).ok().and_then(|t| dotenv_url(&t))
        && !out.iter().any(|c| c.url == url)
    {
        out.push(Conn { name: ".env".into(), url });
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

/// The client command for a connection, and the separator of its output.
pub fn command(conn: &Conn, root: &Path) -> Result<(Command, u8), String> {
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
        None => Err(format!("{}: not a postgres://, mysql:// or sqlite: URL", conn.name)),
    }
}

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
    }
}

/// The first 100 rows of a table.
pub fn rows_query(kind: Kind, schema: &str, table: &str) -> String {
    let name = if kind == Kind::Sqlite || schema.is_empty() { ident(kind, table) } else { format!("{}.{}", ident(kind, schema), ident(kind, table)) };
    format!("select * from {name} limit 100;")
}

/// A table's columns (type, null, default) then its indexes, as rows of kind, name, detail.
pub fn columns_query(kind: Kind, schema: &str, table: &str) -> String {
    let (s, t) = (literal(schema), literal(table));
    match kind {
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

    /// Space t, or ▶ Run, in a .sql file: the selection, else the statement at the cursor.
    pub fn run_statement(&mut self) {
        let Some(e) = self.current() else { return };
        if e.file.language != Some(Language::Sql) {
            self.message = Some("Database: Run Statement works in a .sql file".into());
            return;
        }
        let (sql, lens) = match e.selected_text().filter(|t| !t.trim().is_empty()) {
            Some(text) => (text, None),
            None => {
                let text = e.file.text.to_string();
                let list = statements(&text);
                let Some(s) = statement_at(&list, e.line_of(e.cursor)) else {
                    self.message = Some("No SQL statement in this file".into());
                    return;
                };
                let lens = e.file.path.clone().map(|p| (p, e.file.revision(), s.first));
                (s.text.clone(), lens)
            }
        };
        let conns = connections(&self.root);
        let chosen = self.db.chosen.clone().filter(|c| conns.iter().any(|x| &x.name == c));
        match (chosen, conns.len()) {
            (Some(name), _) => self.start_query(&name, sql, lens),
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
        let conns = connections(&self.root);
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
        let (cmd, sep) = match command(&c, &self.root) {
            Ok(x) => x,
            Err(e) => {
                self.message = Some(e);
                return;
            }
        };
        self.message = Some(format!("Running on {conn} …"));
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(run(cmd, &sql, TIMEOUT));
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
            self.message = Some(format!("{conn}: not a postgres://, mysql:// or sqlite: URL"));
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
        if items.is_empty() {
            self.message = Some(format!("{conn} has no tables"));
            return;
        }
        self.message = Some(format!("{conn}: {} tables · Enter: first 100 rows · d (or Tab): columns and indexes", items.len()));
        self.open_tool_picker(crate::toolbox::Picker::DbTables, items);
    }

    /// Enter on a table (its first 100 rows) or `d` (its columns and indexes).
    pub fn open_table(&mut self, value: &str, columns: bool) {
        let mut parts = value.splitn(3, '\t');
        let (Some(conn), Some(schema), Some(table)) = (parts.next(), parts.next(), parts.next()) else { return };
        let Some(kind) = self.db_conn(conn).and_then(|c| c.kind()) else { return };
        let (sql, what) = if columns { (columns_query(kind, schema, table), "columns of") } else { (rows_query(kind, schema, table), "rows of") };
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
        let (cmd, sep) = command(&pg, Path::new("/p")).unwrap();
        assert_eq!(sep, b',');
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["-X", "--csv", "-v", "ON_ERROR_STOP=1", "-d", &pg.url, "-f", "-"]);

        let my = Conn { name: "my".into(), url: "mysql://root:p%40ss@db:3307/shop".into() };
        let (cmd, sep) = command(&my, Path::new("/p")).unwrap();
        assert_eq!(sep, b'\t');
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["--batch", "--host", "db", "--port", "3307", "--connect-timeout", "10", "--user", "root", "--database", "shop"]);
        assert!(cmd.get_envs().any(|(k, v)| k == "MYSQL_PWD" && v.is_some_and(|v| v == "p@ss")));
        assert!(!args.iter().any(|a| a.contains("p@ss")));

        let lite = Conn { name: "l".into(), url: "sqlite:data/app.db".into() };
        let (cmd, _) = command(&lite, Path::new("/p")).unwrap();
        assert_eq!(cmd.get_args().last().unwrap(), "/p/data/app.db");
        assert_eq!(sqlite_path("sqlite:///tmp/x.db", Path::new("/p")), PathBuf::from("/tmp/x.db"));
        assert!(command(&Conn { name: "x".into(), url: "redis://x".into() }, Path::new("/")).is_err());

        assert_eq!(dotenv_url("A=1\nexport DATABASE_URL=\"postgres://u@h/d\"\n"), Some("postgres://u@h/d".into()));
        assert_eq!(dotenv_url("DATABASE_URLS=x\n"), None);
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
        let (cmd, sep) = command(&conn, &dir).unwrap();
        let out = run(cmd, "create table t (id integer primary key, name text not null);\ninsert into t (name) values ('a, b'), ('c');\nselect * from t;", TIMEOUT).unwrap();
        let table = crate::csv::parse(&out, sep);
        assert_eq!(table.rows, [vec!["id", "name"], vec!["1", "a, b"], vec!["2", "c"]]);

        let (cmd, _) = command(&conn, &dir).unwrap();
        let out = run(cmd, tables_query(Kind::Sqlite), TIMEOUT).unwrap();
        assert_eq!(crate::csv::parse(&out, sep).rows[1], ["main", "t", "table"]);
        let (cmd, _) = command(&conn, &dir).unwrap();
        let out = run(cmd, &columns_query(Kind::Sqlite, "main", "t"), TIMEOUT).unwrap();
        let rows = crate::csv::parse(&out, sep).rows;
        assert_eq!(rows[2], ["column", "name", "TEXT not null"]);

        let (cmd, _) = command(&conn, &dir).unwrap();
        let err = run(cmd, "select * from nope;", TIMEOUT).unwrap_err();
        assert!(err.contains("no such table"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_slow_client_is_stopped() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 5"]);
        let err = run(cmd, "", Duration::from_millis(200)).unwrap_err();
        assert!(err.contains("was stopped"), "{err}");
    }
}
