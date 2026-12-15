//! Structural find: search code by its syntax tree with the tree-sitter grammars CodeOS ships,
//! with no language server (specs/structural-find.md).
//!
//! `codeos find <path>... <pattern>`: a pattern is code with metavariables (`$X` one node,
//! `$$$` any run of nodes, the same `$X` twice must match equal text); one that starts with `(`
//! is a tree-sitter query. `codeos syntax <file>:<line>:<col>`: the nodes around a position.

use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{Value, json};
use tree_sitter::{Node, Query, QueryCursor, StreamingIterator, Tree};

use crate::syntax::{self, Language};

const USAGE: &str = "\
Usage:
  codeos find [<path>...] <pattern> [--lang <lang>] [--json]
      Find code by its syntax tree. A pattern is code with metavariables: $X matches one node,
      $$$ any run of nodes, the same $X twice must match equal text. Whitespace and comments
      never matter. A pattern that starts with ( is a tree-sitter query with @captures.
      $ codeos find src '$A.unwrap()' --lang rust
      $ codeos find . 'if err != nil { return $ERR }' --lang go
      $ codeos find src '(call_expression function: (identifier) @f)' --lang rust
  codeos syntax <file>:<line>:<column> [--json]
      The syntax nodes around a position, innermost first.";

/// One metavariable of a pattern.
#[derive(Debug)]
struct Var {
    name: String,
    /// `$$$`: a run of nodes.
    variadic: bool,
}

/// A code pattern parsed with a language's grammar.
pub struct Pattern {
    tree: Tree,
    /// The wrapped pattern text the tree was parsed from.
    src: String,
    start: usize,
    end: usize,
    vars: Vec<Var>,
}

/// What the pattern is wrapped in to parse, for code that is not valid at the top of a file
/// (an expression, a statement).
fn wrappers(language: Language) -> &'static [(&'static str, &'static str)] {
    match language {
        Language::Rust => &[("", ""), ("fn __w() {\n", "\n}"), ("impl __W {\n", "\n}")],
        Language::Go => &[
            ("", ""),
            ("package __w\n", ""),
            ("package __w\nfunc __w() {\n", "\n}"),
            ("package __w\nfunc __w() {\n_ = ", "\n}"),
        ],
        Language::JavaScript | Language::TypeScript | Language::Tsx => &[("", ""), ("class __W {\n", "\n}")],
        Language::Java => &[
            ("", ""),
            ("class __W {\n", "\n}"),
            ("class __W { void __w() {\n", "\n}}"),
            ("class __W { void __w() { Object __x = ", "; }}"),
        ],
        _ => &[("", "")],
    }
}

const PLACEHOLDER: &str = "__csmv";

/// The pattern text with each metavariable replaced by an identifier every grammar accepts.
fn substitute(text: &str) -> (String, Vec<Var>) {
    let chars: Vec<char> = text.chars().collect();
    let name_at = |from: usize| -> (String, usize) {
        let mut j = from;
        if j < chars.len() && (chars[j].is_ascii_uppercase() || chars[j] == '_') {
            j += 1;
            while j < chars.len() && (chars[j].is_ascii_uppercase() || chars[j].is_ascii_digit() || chars[j] == '_') {
                j += 1;
            }
        }
        (chars[from..j].iter().collect(), j)
    };
    let (mut out, mut vars) = (String::new(), Vec::new());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' {
            let variadic = chars[i..].starts_with(&['$', '$', '$']);
            let from = if variadic { i + 3 } else { i + 1 };
            let (name, to) = name_at(from);
            if variadic || !name.is_empty() {
                out.push_str(&format!("{PLACEHOLDER}{}__", vars.len()));
                vars.push(Var { name: if name.is_empty() { "_".into() } else { name }, variadic });
                i = to;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    (out, vars)
}

impl Pattern {
    /// Parses `text` as one syntax node of `language`.
    pub fn new(language: Language, text: &str) -> Result<Pattern, String> {
        let (body, vars) = substitute(text.trim());
        if body.trim().is_empty() {
            return Err("the pattern is empty".into());
        }
        if var_index(&body).is_some() {
            return Err("the pattern is only a metavariable, which matches every node".into());
        }
        let mut more_than_one = false;
        for (prefix, suffix) in wrappers(language) {
            let src = format!("{prefix}{body}{suffix}");
            let Some(tree) = syntax::parse(language, src.as_bytes()) else {
                return Err(format!("{} has no grammar here", language.name()));
            };
            if tree.root_node().has_error() {
                continue;
            }
            let (start, end) = (prefix.len(), prefix.len() + body.len());
            match tree.root_node().descendant_for_byte_range(start, end) {
                Some(n) if n.start_byte() == start && n.end_byte() == end && !(n.parent().is_none() && n.named_child_count() > 1) => return Ok(Pattern { tree, src, start, end, vars }),
                _ => more_than_one = true,
            }
        }
        Err(if more_than_one {
            format!("the pattern must be one {} syntax node, not several statements or items", language.name())
        } else {
            format!("the pattern does not parse as {} code", language.name())
        })
    }

    fn node(&self) -> Node<'_> {
        self.tree.root_node().descendant_for_byte_range(self.start, self.end).expect("the pattern node was found when it was parsed")
    }

    /// The metavariable a pattern node stands for: a node whose text is exactly its placeholder.
    fn var_of(&self, node: Node) -> Option<&Var> {
        if node.byte_range().len() > 24 {
            return None;
        }
        let var = self.vars.get(var_index(node.utf8_text(self.src.as_bytes()).ok()?)?)?;
        // `$X` is the innermost node with its text: not a wrapper around it, such as Go's
        // expression_list in `return $X`, which would also take `return a, b`.
        let wrapper = node.child_count() == 1 && node.child(0).is_some_and(|c| c.byte_range() == node.byte_range());
        if wrapper && !var.variadic { None } else { Some(var) }
    }
}

/// The number in a placeholder `__csmv<n>__` that is the whole text.
fn var_index(text: &str) -> Option<usize> {
    text.strip_prefix(PLACEHOLDER)?.strip_suffix("__")?.parse().ok()
}

fn is_comment(node: Node) -> bool {
    node.kind().contains("comment")
}

fn is_comma(node: &Node) -> bool {
    node.kind() == ","
}

/// The children of a node, comments left out.
fn children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).filter(|c| !is_comment(*c)).collect()
}

/// What each metavariable matched: its name and the byte range in the file.
type Binds = Vec<(String, (usize, usize))>;

struct Matcher<'a> {
    pattern: &'a Pattern,
    target: &'a str,
    root: Node<'a>,
}

impl Matcher<'_> {
    /// The text of the tokens in a byte range, comments and whitespace left out: what two
    /// matches of one metavariable are compared by.
    fn tokens(&self, range: (usize, usize)) -> Vec<&str> {
        fn leaves<'s>(node: Node, range: (usize, usize), src: &'s str, out: &mut Vec<&'s str>) {
            if is_comment(node) {
                return;
            }
            if node.child_count() == 0 {
                if node.start_byte() >= range.0 && node.end_byte() <= range.1 && node.end_byte() > node.start_byte() {
                    out.push(&src[node.byte_range()]);
                }
                return;
            }
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if child.end_byte() > range.0 && child.start_byte() < range.1 {
                    leaves(child, range, src, out);
                }
            }
        }
        let mut out = Vec::new();
        if range.1 > range.0 {
            leaves(self.root, range, self.target, &mut out);
        }
        out
    }

    fn bind(&self, var: &Var, range: (usize, usize), binds: &mut Binds) -> bool {
        if var.name == "_" {
            return true;
        }
        match binds.iter().find(|(n, _)| *n == var.name) {
            Some((_, earlier)) => self.tokens(*earlier) == self.tokens(range),
            None => {
                binds.push((var.name.clone(), range));
                true
            }
        }
    }

    fn node(&self, p: Node, t: Node, binds: &mut Binds) -> bool {
        if let Some(var) = self.pattern.var_of(p) {
            return t.is_named() && !is_comment(t) && self.bind(var, (t.start_byte(), t.end_byte()), binds);
        }
        if p.kind_id() != t.kind_id() {
            return false;
        }
        if p.child_count() == 0 {
            return t.child_count() == 0 && p.utf8_text(self.pattern.src.as_bytes()).ok() == t.utf8_text(self.target.as_bytes()).ok();
        }
        self.list(&children(p), &children(t), binds)
    }

    /// Whether the pattern's children match the target's children, in order. A `$$$` takes any
    /// run, also none, and then the comma beside it may go too: `f($A, $$$)` finds `f(x)`.
    fn list(&self, pc: &[Node], tc: &[Node], binds: &mut Binds) -> bool {
        let mark = binds.len();
        let Some(p) = pc.first() else { return tc.is_empty() };
        let variadic = |n: Option<&Node>| n.and_then(|n| self.pattern.var_of(*n)).filter(|v| v.variadic);
        if let Some(var) = variadic(Some(p)) {
            for take in 0..=tc.len() {
                let range = if take == 0 { (0, 0) } else { (tc[0].start_byte(), tc[take - 1].end_byte()) };
                if self.bind(var, range, binds) {
                    if self.list(&pc[1..], &tc[take..], binds) {
                        return true;
                    }
                    if take == 0 && pc.get(1).is_some_and(is_comma) && self.list(&pc[2..], tc, binds) {
                        return true;
                    }
                }
                binds.truncate(mark);
            }
            return false;
        }
        if is_comma(p)
            && let Some(var) = variadic(pc.get(1))
        {
            if self.bind(var, (0, 0), binds) && self.list(&pc[2..], tc, binds) {
                return true;
            }
            binds.truncate(mark);
        }
        let Some(t) = tc.first() else { return false };
        if self.node(*p, *t, binds) && self.list(&pc[1..], &tc[1..], binds) {
            return true;
        }
        binds.truncate(mark);
        false
    }
}

/// One thing a match captured: a metavariable or a query capture.
#[derive(Clone, Debug, PartialEq)]
pub struct Capture {
    pub name: String,
    pub kind: String,
    pub line: usize,
    pub column: usize,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub path: PathBuf,
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
    /// The first line of the match, trimmed.
    pub text: String,
    /// What matched, all of it.
    pub matched: String,
    pub captures: Vec<Capture>,
}

/// Line and column (from 1, in characters) of a byte in `src`.
fn line_col(src: &str, byte: usize) -> (usize, usize) {
    let before = &src[..byte];
    let line = before.matches('\n').count() + 1;
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    (line, before[start..].chars().count() + 1)
}

fn line_text(src: &str, byte: usize) -> String {
    let start = src[..byte].rfind('\n').map_or(0, |i| i + 1);
    let end = src[byte..].find('\n').map_or(src.len(), |i| byte + i);
    src[start..end].trim().to_string()
}

fn capture_of(src: &str, name: &str, node: Option<Node>, range: (usize, usize)) -> Capture {
    let (line, column) = line_col(src, range.0);
    Capture { name: name.to_string(), kind: node.map(|n| n.kind().to_string()).unwrap_or_default(), line, column, text: src[range.0..range.1].to_string() }
}

fn make_match(path: &Path, src: &str, node: Node, captures: Vec<Capture>) -> Match {
    let (line, column) = line_col(src, node.start_byte());
    let (end_line, end_column) = line_col(src, node.end_byte());
    Match {
        path: path.to_path_buf(),
        line,
        column,
        end_line,
        end_column,
        text: line_text(src, node.start_byte()),
        matched: src[node.byte_range()].to_string(),
        captures,
    }
}

/// Calls `f` with every node of the tree, parents first.
fn each_node<'t>(tree: &'t Tree, mut f: impl FnMut(Node<'t>)) {
    let mut cursor = tree.walk();
    loop {
        f(cursor.node());
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

/// Every place in `src` (parsed as `tree`) where the pattern matches.
pub fn pattern_matches(pattern: &Pattern, path: &Path, tree: &Tree, src: &str) -> Vec<Match> {
    let root = pattern.node();
    let matcher = Matcher { pattern, target: src, root: tree.root_node() };
    let mut out = Vec::new();
    each_node(tree, |t| {
        if t.kind_id() != root.kind_id() {
            return;
        }
        let mut binds = Binds::new();
        if !matcher.node(root, t, &mut binds) {
            return;
        }
        let mut names: Vec<&str> = Vec::new();
        for v in pattern.vars.iter().filter(|v| v.name != "_") {
            if !names.contains(&v.name.as_str()) {
                names.push(&v.name);
            }
        }
        let captures = names
            .iter()
            .filter_map(|n| binds.iter().find(|(b, _)| b == n))
            .map(|(name, range)| capture_of(src, name, None, *range))
            .collect();
        out.push(make_match(path, src, t, captures));
    });
    out
}

/// Every match of a tree-sitter query, each at its earliest capture.
pub fn query_matches(query: &Query, path: &Path, tree: &Tree, src: &str) -> Vec<Match> {
    let names = query.capture_names();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, tree.root_node(), src.as_bytes());
    let mut out = Vec::new();
    while let Some(m) = matches.next() {
        let Some(first) = m.captures().iter().min_by_key(|c| (c.node.start_byte(), std::cmp::Reverse(c.node.end_byte()))) else { continue };
        let captures = m
            .captures()
            .iter()
            .map(|c| capture_of(src, names[c.index as usize], Some(c.node), (c.node.start_byte(), c.node.end_byte())))
            .collect();
        out.push(make_match(path, src, first.node, captures));
    }
    out
}

/// The language a name stands for: `rust`, `go`, `ts`, `tsx`, `js`, `python`, an extension ...
pub fn language_named(name: &str) -> Option<Language> {
    let lower = name.trim_start_matches('.').to_ascii_lowercase();
    let ext = match lower.as_str() {
        "rust" => "rs",
        "golang" => "go",
        "python" => "py",
        "javascript" | "jsx" => "js",
        "typescript" => "ts",
        "shell" | "bash" => "sh",
        "c++" => "cpp",
        "markdown" => "md",
        other => other,
    };
    Language::detect_builtin(Path::new(&format!("x.{ext}"))).filter(|l| syntax::grammar(*l).is_some())
}

/// What `find` searches for.
pub struct Request {
    pub paths: Vec<PathBuf>,
    pub pattern: String,
    pub lang: Option<String>,
}

pub struct Report {
    pub pattern: String,
    pub language: Language,
    pub matches: Vec<Match>,
    pub files_searched: usize,
    pub files_matched: usize,
    pub millis: u128,
}

/// The files under the paths: a folder is walked the way Go to File does (.gitignore
/// honored), a file stands for itself.
fn files_under(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut files: Vec<PathBuf> = Vec::new();
    for path in paths {
        if path.is_dir() {
            for item in crate::palette::project_files(path) {
                if let crate::palette::Target::File(p) = item.target {
                    files.push(p);
                }
            }
        } else if path.is_file() {
            files.push(path.clone());
        } else {
            return Err(format!("{}: no such file or folder", path.display()));
        }
    }
    let shown = |p: &PathBuf| p.strip_prefix("./").unwrap_or(p).to_path_buf();
    let mut files: Vec<PathBuf> = files.iter().map(shown).collect();
    files.sort();
    files.dedup();
    Ok(files)
}

/// The language of the pattern: `--lang`, else the language of the files named, else the only
/// one with a grammar among the files found.
fn pattern_language(lang: Option<&str>, paths: &[PathBuf], files: &[PathBuf]) -> Result<Language, String> {
    if let Some(name) = lang {
        return language_named(name).ok_or_else(|| format!("--lang {name}: no grammar for it; try rust, go, python, ts, tsx, js, java, json, sh, c, cpp, toml, yaml, html, css, md, sql"));
    }
    let mut found: Vec<Language> = Vec::new();
    let named_files: Vec<&PathBuf> = paths.iter().filter(|p| p.is_file()).collect();
    let from: Vec<&PathBuf> = if named_files.is_empty() { files.iter().collect() } else { named_files };
    for file in from {
        if let Some(l) = Language::detect_builtin(file).filter(|l| syntax::grammar(*l).is_some())
            && !found.contains(&l)
        {
            found.push(l);
        }
    }
    match found.as_slice() {
        [one] => Ok(*one),
        [] => Err("no file with a grammar there".into()),
        many => {
            let mut names: Vec<&str> = many.iter().map(|l| l.name()).collect();
            names.sort();
            Err(format!("the pattern's language is unclear: found {} files; pass --lang <rust|go|ts|...>", names.join(", ")))
        }
    }
}

/// Searches the paths for the pattern.
pub fn find(req: &Request) -> Result<Report, String> {
    let started = Instant::now();
    let paths = if req.paths.is_empty() { vec![PathBuf::from(".")] } else { req.paths.clone() };
    let files = files_under(&paths)?;
    let language = pattern_language(req.lang.as_deref(), &paths, &files)?;
    let is_query = req.pattern.trim_start().starts_with('(');
    let grammar = syntax::grammar(language).ok_or("no grammar")?;
    let query = if is_query {
        let q = Query::new(&grammar, &req.pattern).map_err(|e| format!("the query does not parse: {e}"))?;
        if q.capture_names().is_empty() {
            return Err("the query has no @capture, so it names no place: add one, as in (call_expression) @call".into());
        }
        Some(q)
    } else {
        None
    };
    let pattern = if is_query { None } else { Some(Pattern::new(language, &req.pattern)?) };
    let files: Vec<PathBuf> = files.into_iter().filter(|f| Language::detect_builtin(f) == Some(language)).collect();
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get()).min(8);
    let mut matches: Vec<Match> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|w| {
                let (files, query, pattern) = (&files, &query, &pattern);
                s.spawn(move || {
                    let mut out = Vec::new();
                    for path in files.iter().skip(w).step_by(workers) {
                        let Ok(src) = std::fs::read_to_string(path) else { continue };
                        let Some(tree) = syntax::parse(language, src.as_bytes()) else { continue };
                        match (pattern, query) {
                            (Some(p), _) => out.extend(pattern_matches(p, path, &tree, &src)),
                            (_, Some(q)) => out.extend(query_matches(q, path, &tree, &src)),
                            _ => {}
                        }
                    }
                    out
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    matches.sort_by(|a, b| (&a.path, a.line, a.column).cmp(&(&b.path, b.line, b.column)));
    let mut matched_files: Vec<&PathBuf> = matches.iter().map(|m| &m.path).collect();
    matched_files.dedup();
    Ok(Report {
        pattern: req.pattern.clone(),
        language,
        files_matched: matched_files.len(),
        files_searched: files.len(),
        matches,
        millis: started.elapsed().as_millis(),
    })
}

fn first_line(text: &str) -> String {
    let mut lines = text.lines();
    let first = lines.next().unwrap_or("").trim().to_string();
    if lines.next().is_some() { format!("{first} ...") } else { first }
}

/// The report as text: a line for each match, its captures under it, and a count.
pub fn text(report: &Report) -> String {
    let mut out = String::new();
    for m in &report.matches {
        out.push_str(&format!("{}:{}:{}  {}\n", m.path.display(), m.line, m.column, m.text));
        let shows = m.captures.len() > 1 || m.captures.iter().any(|c| c.kind.is_empty());
        if shows {
            for c in &m.captures {
                if c.kind.is_empty() {
                    out.push_str(&format!("    ${} = {}\n", c.name, first_line(&c.text)));
                } else {
                    out.push_str(&format!("    @{}  {}  {}:{}  {}\n", c.name, c.kind, c.line, c.column, first_line(&c.text)));
                }
            }
        }
    }
    let n = report.matches.len();
    out.push_str(&format!(
        "{} {} in {} of {} {} files ({} ms)\n",
        if n == 0 { "no".to_string() } else { n.to_string() },
        if n == 1 { "match" } else { "matches" },
        report.files_matched,
        report.files_searched,
        report.language.name(),
        report.millis
    ));
    out
}

pub fn to_json(report: &Report) -> Value {
    let captures = |m: &Match| -> Value {
        if m.captures.iter().any(|c| c.kind.is_empty()) {
            Value::Object(m.captures.iter().map(|c| (c.name.clone(), json!(c.text))).collect())
        } else {
            json!(m.captures.iter().map(|c| json!({ "name": c.name, "kind": c.kind, "line": c.line, "column": c.column, "text": c.text })).collect::<Vec<_>>())
        }
    };
    json!({
        "pattern": report.pattern,
        "language": report.language.name(),
        "matches": report.matches.iter().map(|m| json!({
            "path": m.path.to_string_lossy(),
            "line": m.line,
            "column": m.column,
            "end_line": m.end_line,
            "end_column": m.end_column,
            "text": m.text,
            "matched": m.matched,
            "captures": captures(m),
        })).collect::<Vec<_>>(),
        "matches_found": report.matches.len(),
        "files_matched": report.files_matched,
        "files_searched": report.files_searched,
        "elapsed_ms": report.millis as u64,
    })
}

/// `codeos find ...`; the exit code: 0 found, 1 nothing found, 2 a bad call.
pub fn find_cli(args: &[String]) -> i32 {
    let (mut positional, mut lang, mut json_out) = (Vec::new(), None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => json_out = true,
            "--lang" => match it.next() {
                Some(l) => lang = Some(l.clone()),
                None => {
                    eprintln!("codeos find: --lang needs a language\n\n{USAGE}");
                    return 2;
                }
            },
            "-h" | "--help" => {
                println!("{USAGE}");
                return 0;
            }
            _ => positional.push(a.clone()),
        }
    }
    let Some(pattern) = positional.pop() else {
        eprintln!("codeos find: give a pattern\n\n{USAGE}");
        return 2;
    };
    let req = Request { paths: positional.iter().map(PathBuf::from).collect(), pattern, lang };
    match find(&req) {
        Ok(report) => {
            if json_out {
                println!("{}", serde_json::to_string_pretty(&to_json(&report)).unwrap_or_default());
            } else {
                print!("{}", text(&report));
            }
            if report.matches.is_empty() { 1 } else { 0 }
        }
        Err(e) => {
            eprintln!("codeos find: {e}");
            2
        }
    }
}

/// One node around a position.
#[derive(Debug, PartialEq)]
pub struct NodeInfo {
    pub kind: String,
    pub named: bool,
    pub line: usize,
    pub end_line: usize,
    pub column: usize,
    pub end_column: usize,
    /// The first line of the node's text, trimmed.
    pub text: String,
}

/// The syntax nodes around a position (lines and columns from 1, columns in characters),
/// innermost first.
pub fn syntax_at(file: &Path, line: usize, column: usize) -> Result<Vec<NodeInfo>, String> {
    let language = Language::detect_builtin(file).ok_or_else(|| format!("{}: unknown language", file.display()))?;
    let src = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let tree = syntax::parse(language, src.as_bytes()).ok_or_else(|| format!("{}: no grammar for {}", file.display(), language.name()))?;
    let row = src.split('\n').nth(line.saturating_sub(1)).ok_or_else(|| format!("{}: no line {line}", file.display()))?;
    let line_start: usize = src.split('\n').take(line - 1).map(|l| l.len() + 1).sum();
    let in_line: usize = row.chars().take(column.saturating_sub(1)).map(char::len_utf8).sum();
    let byte = line_start + in_line;
    let mut node = tree.root_node().descendant_for_byte_range(byte, byte);
    let mut chain = Vec::new();
    while let Some(n) = node {
        let (l, c) = line_col(&src, n.start_byte());
        let (el, ec) = line_col(&src, n.end_byte());
        chain.push(NodeInfo {
            kind: n.kind().to_string(),
            named: n.is_named(),
            line: l,
            end_line: el,
            column: c,
            end_column: ec,
            text: first_line(&src[n.byte_range()]),
        });
        node = n.parent();
    }
    Ok(chain)
}

pub fn syntax_text(chain: &[NodeInfo]) -> String {
    let width = chain.iter().map(|n| n.kind.chars().count()).max().unwrap_or(0);
    let mut out = String::new();
    for n in chain {
        let lines = if n.line == n.end_line { n.line.to_string() } else { format!("{}-{}", n.line, n.end_line) };
        out.push_str(&format!("{:<width$}  {lines:<9}  {}\n", n.kind, n.text));
    }
    out
}

pub fn syntax_json(chain: &[NodeInfo]) -> Value {
    json!(chain.iter().map(|n| json!({
        "kind": n.kind,
        "named": n.named,
        "line": n.line,
        "column": n.column,
        "end_line": n.end_line,
        "end_column": n.end_column,
        "text": n.text,
    })).collect::<Vec<_>>())
}

/// `file:line:column` (the file may hold colons) as its parts.
fn position(arg: &str) -> Option<(PathBuf, usize, usize)> {
    let mut parts = arg.rsplitn(3, ':');
    let column = parts.next()?.parse().ok()?;
    let line = parts.next()?.parse().ok()?;
    Some((PathBuf::from(parts.next()?), line, column))
}

/// `codeos syntax ...`; the exit code.
pub fn syntax_cli(args: &[String]) -> i32 {
    let json_out = args.iter().any(|a| a == "--json");
    let Some((file, line, column)) = args.iter().find(|a| !a.starts_with("--")).and_then(|a| position(a)) else {
        eprintln!("codeos syntax: give <file>:<line>:<column>\n\n{USAGE}");
        return 2;
    };
    match syntax_at(&file, line, column) {
        Ok(chain) => {
            if json_out {
                println!("{}", serde_json::to_string_pretty(&syntax_json(&chain)).unwrap_or_default());
            } else {
                print!("{}", syntax_text(&chain));
            }
            0
        }
        Err(e) => {
            eprintln!("codeos syntax: {e}");
            1
        }
    }
}

/// The MCP tool `find`: the arguments as a request.
pub fn request_from(args: &Value) -> Result<Request, String> {
    let pattern = args["pattern"].as_str().filter(|p| !p.trim().is_empty()).ok_or("pattern is required")?.to_string();
    let paths: Vec<PathBuf> = args["paths"].as_array().into_iter().flatten().filter_map(|p| p.as_str()).map(PathBuf::from).collect();
    Ok(Request { paths, pattern, lang: args["lang"].as_str().filter(|l| !l.is_empty()).map(String::from) })
}

/// The MCP tool `syntax`: the answer as text.
pub fn syntax_tool(args: &Value) -> Result<String, String> {
    let file = args["file"].as_str().filter(|f| !f.is_empty()).ok_or("file is required")?;
    let n = |k: &str| args[k].as_u64().filter(|n| *n >= 1).map(|n| n as usize).ok_or_else(|| format!("{k} is required, from 1"));
    syntax_at(Path::new(file), n("line")?, n("column")?).map(|c| syntax_text(&c))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The matches of `pattern` in `src`, each as `line:matched` plus its captures.
    fn found(language: Language, pattern: &str, src: &str) -> Vec<String> {
        let p = Pattern::new(language, pattern).unwrap_or_else(|e| panic!("{pattern}: {e}"));
        let tree = syntax::parse(language, src.as_bytes()).unwrap();
        pattern_matches(&p, Path::new("t"), &tree, src)
            .iter()
            .map(|m| {
                let caps: Vec<String> = m.captures.iter().map(|c| format!("{}={}", c.name, c.text)).collect();
                format!("{}:{} [{}]", m.line, m.matched.replace('\n', " "), caps.join(" "))
            })
            .collect()
    }

    const RUST: &str = "fn main() {\n    a.unwrap();\n    let x = b.c().unwrap();\n    let y = d.unwrap_or(1);\n    e.unwrap()\n}\n";

    #[test]
    fn a_metavariable_matches_one_node() {
        // spec: structural-find.AC-001
        let got = found(Language::Rust, "$A.unwrap()", RUST);
        assert_eq!(got, ["2:a.unwrap() [A=a]", "3:b.c().unwrap() [A=b.c()]", "5:e.unwrap() [A=e]"]);
    }

    #[test]
    fn the_same_metavariable_twice_matches_equal_text() {
        // spec: structural-find.AC-002
        let src = "fn f() {\n    x == x;\n    x == y;\n    f(1) == f( 1 );\n}\n";
        assert_eq!(found(Language::Rust, "$A == $A", src), ["2:x == x [A=x]", "4:f(1) == f( 1 ) [A=f(1)]"]);
        assert_eq!(found(Language::Rust, "$_ == $_", src).len(), 3);
    }

    #[test]
    fn three_dollars_match_a_run_of_nodes_also_none() {
        // spec: structural-find.AC-003
        let src = "fn f() {\n    foo();\n    foo(1);\n    foo(1, bar(2), 3);\n}\n";
        let all = found(Language::Rust, "foo($$$)", src);
        assert_eq!(all.len(), 3, "{all:?}");
        let rest = found(Language::Rust, "foo($A, $$$)", src);
        assert_eq!(rest, ["3:foo(1) [A=1]", "4:foo(1, bar(2), 3) [A=1]"]);
        let last = found(Language::Rust, "foo($$$, $B)", src);
        assert_eq!(last, ["3:foo(1) [B=1]", "4:foo(1, bar(2), 3) [B=3]"]);
        let named = found(Language::Rust, "foo($$$ARGS)", "fn f() { foo(1, 2); }");
        assert_eq!(named, ["1:foo(1, 2) [ARGS=1, 2]"]);
    }

    #[test]
    fn whitespace_and_comments_never_matter() {
        // spec: structural-find.AC-004
        let src = "package p\n\nfunc f() error {\n\tif err != nil { return err }\n\tif err != nil {\n\t\treturn err\n\t}\n\tif   err != nil {\n\t\t// give up\n\t\treturn err // here\n\t}\n\tif err != nil {\n\t\treturn nil\n\t}\n\treturn nil\n}\n";
        let got = found(Language::Go, "if err != nil { return $ERR }", src);
        assert_eq!(got.len(), 4, "{got:?}");
        assert!(got.iter().filter(|g| g.ends_with("[ERR=err]")).count() == 3);
        assert!(got[3].ends_with("[ERR=nil]"));
    }

    #[test]
    fn one_metavariable_is_one_value_and_three_dollars_are_several() {
        let src = "package p\n\nfunc f() (int, error) {\n\treturn 1, err\n}\n\nfunc g() error {\n\treturn err\n}\n";
        assert_eq!(found(Language::Go, "return $E", src), ["8:return err [E=err]"]);
        assert_eq!(found(Language::Go, "return $$$E", src), ["4:return 1, err [E=1, err]", "8:return err [E=err]"]);
        assert_eq!(found(Language::Go, "return $A, $B", src), ["4:return 1, err [A=1 B=err]"]);
    }

    #[test]
    fn typescript_patterns_and_a_query() {
        let src = "console.log('a', 1);\nconsole.error('b');\nfunction f() { console.log(); }\n";
        assert_eq!(found(Language::TypeScript, "console.log($$$ARGS)", src).len(), 2);
        assert_eq!(found(Language::TypeScript, "console.$M($A)", src).len(), 1);
    }

    #[test]
    fn queries_report_each_match_at_its_earliest_capture() {
        // spec: structural-find.AC-005
        let src = "fn f() {\n    a.unwrap();\n    b.expect(\"x\");\n}\n";
        let tree = syntax::parse(Language::Rust, src.as_bytes()).unwrap();
        let grammar = syntax::grammar(Language::Rust).unwrap();
        let q = Query::new(&grammar, "(call_expression function: (field_expression field: (field_identifier) @m) (#eq? @m \"unwrap\")) @call").unwrap();
        let got = query_matches(&q, Path::new("t"), &tree, src);
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].line, got[0].column), (2, 5));
        assert_eq!(got[0].matched, "a.unwrap()");
        assert_eq!(got[0].captures.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["call", "m"]);
    }

    #[test]
    fn bad_patterns_are_refused() {
        // spec: structural-find.AC-010
        for (pattern, why) in [("$X", "only a metavariable"), ("foo(", "does not parse"), ("a(); b();", "one Rust syntax node")] {
            let e = Pattern::new(Language::Rust, pattern).err().unwrap_or_else(|| panic!("{pattern} was accepted"));
            assert!(e.contains(why), "{pattern}: {e}");
        }
    }

    #[test]
    fn language_names_and_extensions_both_work() {
        assert_eq!(language_named("rust"), Some(Language::Rust));
        assert_eq!(language_named("ts"), Some(Language::TypeScript));
        assert_eq!(language_named(".go"), Some(Language::Go));
        assert_eq!(language_named("tsx"), Some(Language::Tsx));
        assert_eq!(language_named("nonsense"), None);
    }

    #[test]
    fn syntax_chain_runs_from_the_innermost_node_out() {
        // spec: structural-find.AC-011
        let dir = std::env::temp_dir().join(format!("codeos-syntax-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.rs");
        std::fs::write(&file, "fn main() {\n    total(1, 2);\n}\n").unwrap();
        let chain = syntax_at(&file, 2, 6).unwrap();
        let kinds: Vec<&str> = chain.iter().map(|n| n.kind.as_str()).collect();
        assert_eq!(kinds, ["identifier", "call_expression", "expression_statement", "block", "function_item", "source_file"]);
        assert_eq!((chain[0].line, chain[0].end_line, chain[0].text.as_str()), (2, 2, "total"));
        assert_eq!((chain[3].line, chain[3].end_line, chain[3].text.as_str()), (1, 3, "{ ..."));
        assert!(syntax_text(&chain).starts_with("identifier "));
        assert_eq!(syntax_json(&chain)[1]["kind"], "call_expression");
        std::fs::remove_dir_all(&dir).ok();
    }
}
