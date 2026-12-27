//! What a change is made of: which files only say something (docs, comments), which are inputs
//! (tests), which are code to run, and which functions in them are different. Decided from the
//! syntax tree, not from the diff, so moving a line or rewrapping a comment is no change.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use tree_sitter::Node;

use super::trees::git;
use crate::syntax::{self, Language};

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Kind {
    #[default]
    Docs,
    Tests,
    /// Code whose syntax tree is the same: comments, docstrings, spacing.
    Same,
    Code(Language),
    /// A file where only the project's version number is another, and how it changed.
    Version(String),
    /// Something the gate can't run, and why that stops the merge.
    Other(String),
}

impl Kind {
    pub fn word(&self) -> &'static str {
        match self {
            Kind::Docs => "docs",
            Kind::Tests => "tests",
            Kind::Same => "same code",
            Kind::Code(_) => "code",
            Kind::Version(_) => "version",
            Kind::Other(_) => "other",
        }
    }
}

/// A function of a file, with where it is in the old and the new version (lines from 1).
#[derive(Debug, Clone, PartialEq)]
pub struct Function {
    pub name: String,
    pub old: Option<(usize, usize)>,
    pub new: Option<(usize, usize)>,
    pub changed: bool,
}

/// Line ranges, from 1, both ends in.
pub type Lines = Vec<(usize, usize)>;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Change {
    pub path: String,
    pub kind: Kind,
    pub functions: Vec<Function>,
    /// Declarations outside functions (Go constants, variables, types) changed or removed.
    pub declarations: Vec<String>,
    /// Those that are new and that other packages can use.
    pub new_declarations: Vec<String>,
    /// Python names that users see and whose type hints are others than before.
    pub hints: Vec<String>,
    /// Whether anything outside functions is different.
    pub outside: bool,
    /// Python names set outside functions in another way than before (`LIMIT`, `A.B.WORDS`).
    pub assigned: Vec<String>,
    /// Other Python code outside functions that is different, as text.
    pub loose: Vec<String>,
    /// The changed line ranges, in the old and in the new file.
    pub old_lines: Lines,
    pub new_lines: Lines,
    pub is_new: bool,
}

fn is_terms(upper: &str) -> bool {
    ["LICENSE", "LICENCE", "COPYING", "NOTICE", "CODEOWNERS"].iter().any(|p| upper.starts_with(p))
}

/// A file that only tells people something.
fn is_docs(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let upper = name.to_uppercase();
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    // Whose terms the code is under and who must review it are for a person.
    if is_terms(&upper) {
        return false;
    }
    // Read by editors and by git when it shows a history, and by nothing else.
    matches!(ext, "md" | "rst" | "adoc" | "markdown")
        || matches!(name, ".editorconfig" | ".mailmap" | ".git-blame-ignore-revs")
        || ["AUTHORS", "CONTRIBUTORS", "CHANGELOG", "CHANGES", "README", "HISTORY", "NEWS", "TODO"].iter().any(|p| upper.starts_with(p) && matches!(ext, "" | "txt"))
        || (!name.starts_with("requirements") && matches!(ext, "txt" | "png" | "svg" | "gif" | "jpg" | "jpeg" | "webp" | "css" | "html") && path.split('/').any(|d| matches!(d, "docs" | "doc")))
}

/// A test, or what tests read. Code in a folder of tests is one only at the top of the project:
/// deeper down it can be a testing library that the project gives its users.
pub fn is_test(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let mut folders = path.split('/').rev().skip(1);
    // A folder of data by its name, whatever is in it: no program or user imports from there.
    if path.split('/').rev().skip(1).any(|d| matches!(d, "testdata" | "test-data" | "test_data")) {
        return true;
    }
    match name.rsplit_once('.').map_or("", |(_, e)| e) {
        "go" => name.ends_with("_test.go"),
        "py" => name.ends_with("_test.py") || name.starts_with("test_") || name == "conftest.py" || path.starts_with("tests/") || path.starts_with("test/"),
        _ if Language::detect_builtin(Path::new(path)).is_some_and(|l| matches!(l, Language::Rust | Language::JavaScript | Language::TypeScript | Language::Tsx | Language::Java | Language::C | Language::Cpp)) || name.ends_with(".pyi") => false,
        _ => folders.any(|d| matches!(d, "tests" | "test")),
    }
}

/// The functions of a file and their lines, from 1; none when it does not parse.
pub fn function_lines(path: &str, text: &str) -> Vec<(String, (usize, usize))> {
    let Some(p) = Language::detect_builtin(Path::new(path)).and_then(|l| parts(l, text)) else { return Vec::new() };
    p.functions.into_iter().map(|(n, f)| (n, f.lines)).collect()
}

/// The changed files between two trees.
pub fn changes(top: &Path, base: &str, new: &str) -> Result<Vec<Change>, String> {
    let list = git(top, &["diff", "--name-only", "--no-renames", "-z", base, new])?;
    let mut out = Vec::new();
    for path in list.split('\0').filter(|p| !p.is_empty()) {
        let show = |tree: &str| git(top, &["show", &format!("{tree}:{path}")]).ok();
        let kind = if is_docs(path) {
            Some(Kind::Docs)
        } else if is_test(path) {
            Some(Kind::Tests)
        } else {
            None
        };
        let mut c = Change { path: path.to_string(), ..Change::default() };
        c.kind = match kind {
            Some(k) => k,
            None => {
                let (old, new_text) = (show(base), show(new));
                c.is_new = old.is_none();
                if path.rsplit('/').next() == Some(".gitignore") && ignores_the_same(top, new, path, old.as_deref(), new_text.as_deref()) {
                    Kind::Docs
                } else {
                    sort(&mut c, old.as_deref(), new_text.as_deref())
                }
            }
        };
        if matches!(c.kind, Kind::Code(_)) {
            let diff = git(top, &["diff", "-U0", "--no-color", "--no-ext-diff", "--no-renames", base, new, "--", path])?;
            (c.old_lines, c.new_lines) = hunks(&diff);
        }
        out.push(c);
    }
    Ok(out)
}

/// Whether the files that git has in a tree are ignored by the new `.gitignore` as they were by
/// the old one. Some build tools leave ignored files out of a package; without that the file
/// only says what people do not commit.
fn ignores_the_same(top: &Path, tree: &str, path: &str, old: Option<&str>, new: Option<&str>) -> bool {
    let Ok(list) = git(top, &["ls-tree", "-r", "-z", "--name-only", tree]) else { return false };
    let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
    let below: Vec<&str> = list.split('\0').filter_map(|f| if dir.is_empty() { Some(f) } else { f.strip_prefix(dir)?.strip_prefix('/') }).filter(|f| !f.is_empty()).collect();
    match (ignored(old.unwrap_or(""), &below), ignored(new.unwrap_or(""), &below)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

fn ignored<'a>(text: &str, files: &[&'a str]) -> Option<Vec<&'a str>> {
    let mut b = ignore::gitignore::GitignoreBuilder::new("/");
    for l in text.lines() {
        b.add_line(None, l).ok()?;
    }
    let g = b.build().ok()?;
    Some(files.iter().copied().filter(|f| g.matched_path_or_any_parents(Path::new("/").join(f), false).is_ignore()).collect())
}

/// How the project's version number changed, when that is all that is different in a file that
/// holds it.
fn version_only(path: &str, old: &str, new: &str) -> Option<String> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let whole = matches!(name.to_uppercase().as_str(), "VERSION" | "VERSION.TXT");
    if !whole && !matches!(name, ".bumpversion.cfg" | ".bumpversion.toml" | "pyproject.toml" | "setup.cfg") {
        return None;
    }
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let mut changed = a.iter().zip(&b).filter(|(x, y)| x != y);
    let (x, y) = changed.next()?;
    if a.len() != b.len() || changed.next().is_some() {
        return None;
    }
    // A dependency can have a line that looks the same, under another heading.
    let at = a.iter().zip(&b).position(|(x, y)| x != y)?;
    let heading = a[..at].iter().rev().map(|l| l.trim()).find(|l| l.starts_with('[')).unwrap_or("");
    if !whole && !["[project]", "[metadata]", "[tool.poetry]", "[bumpversion]", "[tool.bumpversion]", "[tool.commitizen]"].contains(&heading) {
        return None;
    }
    let value = |l: &str| -> Option<String> {
        let v = match l.split_once('=') {
            Some((key, v)) if !whole && matches!(key.trim(), "version" | "current_version") => v,
            None if whole => l,
            _ => return None,
        };
        let v = v.trim().trim_matches(['"', '\'']);
        let parts = v.trim_start_matches('v');
        (parts.starts_with(|c: char| c.is_ascii_digit()) && parts.contains('.') && parts.chars().all(|c| c.is_ascii_alphanumeric() || ".+-_".contains(c))).then(|| v.to_string())
    };
    Some(format!("{path}: the version was {}, now {}", value(x)?, value(y)?))
}

/// The kind of a file by its two versions; fills in the functions of `c`.
fn sort(c: &mut Change, old: Option<&str>, new: Option<&str>) -> Kind {
    let language = Language::detect_builtin(Path::new(&c.path));
    if old == new {
        return Kind::Other("its mode or type changed".into());
    }
    if let Some(v) = old.zip(new).and_then(|(a, b)| version_only(&c.path, a, b)) {
        return Kind::Version(v);
    }
    let Some(language) = language.filter(|l| matches!(l, Language::Go | Language::Python | Language::Rust | Language::JavaScript | Language::TypeScript | Language::Tsx | Language::Java | Language::C | Language::Cpp)) else {
        return Kind::Other(other(&c.path).into());
    };
    let (a, b) = (parts(language, old.unwrap_or("")), parts(language, new.unwrap_or("")));
    let (Some(a), Some(b)) = (a, b) else { return Kind::Other("it does not parse".into()) };
    if old.is_some() && new.is_some() && a.same(&b) {
        return Kind::Same;
    }
    if !matches!(language, Language::Go | Language::Python) {
        return Kind::Other(format!("{} code is not compared yet", language.name()));
    }
    if language == Language::Python && c.path.rsplit('/').next() == Some("setup.py") {
        return Kind::Other(other("setup.py").into());
    }
    let mut names: Vec<&String> = a.functions.keys().chain(b.functions.keys()).collect();
    names.sort();
    names.dedup();
    c.functions = names
        .into_iter()
        .map(|n| {
            let (x, y) = (a.functions.get(n), b.functions.get(n));
            Function { name: n.clone(), old: x.map(|f| f.lines), new: y.map(|f| f.lines), changed: x.map(|f| f.shape) != y.map(|f| f.shape) }
        })
        .collect();
    c.declarations = a.declarations.iter().filter(|(n, shape)| b.declarations.get(*n) != Some(shape)).map(|(n, _)| n.clone()).collect();
    // For its own package only, a name is seen through the functions that use it. Without any
    // function beside it, or without a name, it may be there for what it does when it is made.
    c.new_declarations = b.declarations.keys().filter(|n| language == Language::Go && !a.declarations.contains_key(*n) && (n.starts_with(char::is_uppercase) || b.functions.is_empty() || n.starts_with('_') && b.acts.contains(*n))).cloned().collect();
    c.outside = a.rest != b.rest;
    if language == Language::Python {
        let (x, y) = (hints(old.unwrap_or("")), hints(new.unwrap_or("")));
        c.hints = x.iter().filter(|(n, h)| y.get(*n).is_some_and(|i| i != *h)).map(|(n, _)| n.clone()).collect();
    }
    if language == Language::Python && c.outside {
        let (x, y) = (outside(old.unwrap_or("")), outside(new.unwrap_or("")));
        c.assigned = x.names.iter().filter(|(n, v)| y.names.get(*n).is_some_and(|w| w != *v)).map(|(n, _)| n.clone()).collect();
        c.loose = x.loose.iter().filter(|t| !y.loose.contains(t)).chain(y.loose.iter().filter(|t| !x.loose.contains(t))).cloned().collect();
        // Of a file that is there in both versions, the order of these matters too.
        if c.loose.is_empty() && x.loose != y.loose {
            c.loose = y.loose.into_iter().take(1).collect();
        }
    }
    Kind::Code(language)
}

/// Whether a dotted Python name is one that users may use.
pub fn is_public(name: &str) -> bool {
    !name.split('.').any(|p| p.starts_with('_') && !(p.starts_with("__") && p.ends_with("__")))
}

/// The type hints of the public functions, attributes and names of a Python file: a type checker
/// of whoever uses the project reads them.
fn hints(text: &str) -> BTreeMap<String, String> {
    fn walk(n: Node, text: &str, scope: &str, out: &mut BTreeMap<String, String>) {
        let slice = |n: Node| text[n.byte_range()].split_whitespace().collect::<String>();
        let mut put = |name: Option<Node>, hint: String| {
            let mut name = format!("{scope}{}", name.map(slice).unwrap_or_default());
            while out.contains_key(&name) {
                name.push('\'');
            }
            if is_public(&name) {
                out.insert(name, hint);
            }
        };
        match n.kind() {
            "function_definition" => {
                let mut of = Vec::new();
                if let Some(p) = n.child_by_field_name("parameters") {
                    let mut c = p.walk();
                    of.extend(p.named_children(&mut c).filter_map(|x| Some(format!("{}:{}", x.child_by_field_name("name").or_else(|| x.named_child(0)).map(slice)?, slice(x.child_by_field_name("type")?)))));
                }
                of.extend(n.child_by_field_name("return_type").map(|t| format!("->{}", slice(t))));
                put(n.child_by_field_name("name"), of.join(","));
                return;
            }
            "assignment" => {
                if let Some(t) = n.child_by_field_name("type") {
                    put(n.child_by_field_name("left"), slice(t));
                }
                return;
            }
            _ => {}
        }
        let inner = if n.kind() == "class_definition" { format!("{scope}{}.", n.child_by_field_name("name").map(slice).unwrap_or_default()) } else { scope.to_string() };
        let mut c = n.walk();
        for x in n.named_children(&mut c) {
            walk(x, text, &inner, out);
        }
    }
    let mut out = BTreeMap::new();
    if let Some(tree) = syntax::parse(Language::Python, text.as_bytes()) {
        walk(tree.root_node(), text, "", &mut out);
    }
    out
}

/// The Python code outside functions: what each name is set to, and the rest.
#[derive(Default)]
struct Outside {
    names: BTreeMap<String, Vec<String>>,
    loose: Vec<String>,
    /// Classes that nothing makes or decorates that could read their type hints: without a
    /// decorator and a base from elsewhere.
    plain: BTreeSet<String>,
}

fn outside(text: &str) -> Outside {
    let mut out = Outside::default();
    if let Some(tree) = syntax::parse(Language::Python, text.as_bytes()) {
        statements(tree.root_node(), text, "", &mut out);
    }
    out
}

fn statements(body: Node, text: &str, scope: &str, out: &mut Outside) {
    let slice = |n: Node| text[n.byte_range()].split_whitespace().collect::<Vec<_>>().join(" ");
    let mut cursor = body.walk();
    for n in body.named_children(&mut cursor) {
        let d = n.child_by_field_name("definition").unwrap_or(n);
        match d.kind() {
            "comment" | "function_definition" | "pass_statement" | "future_import_statement" => {}
            "class_definition" => {
                let name = format!("{scope}{}", d.child_by_field_name("name").map(slice).unwrap_or_default());
                let bases = d.child_by_field_name("superclasses").map(slice).unwrap_or_default();
                if d == n && bases.trim_matches(['(', ')']).split(',').map(str::trim).all(|b| b.is_empty() || b == "object" || out.plain.contains(b)) {
                    out.plain.insert(name.clone());
                } else {
                    out.plain.remove(&name);
                }
                if d != n {
                    let mut c = n.walk();
                    out.loose.extend(n.children(&mut c).filter(|x| x.kind() == "decorator").map(|x| format!("{} class {name}", slice(x))));
                }
                if let Some(s) = d.child_by_field_name("superclasses") {
                    // A metaclass or an argument for it is not seen in the bases.
                    let all = slice(s);
                    if all.contains('=') { out.loose.push(format!("class {name}{all}")) } else { out.names.entry(name.clone()).or_default().push(all) }
                }
                if let Some(b) = d.child_by_field_name("body") {
                    statements(b, text, &format!("{name}."), out);
                }
            }
            "import_statement" | "import_from_statement" => {
                let from = d.child_by_field_name("module_name").map(slice).unwrap_or_default();
                let mut c = d.walk();
                let mut any = false;
                for x in d.children_by_field_name("name", &mut c) {
                    any = true;
                    let (what, name) = (x.child_by_field_name("name").map(slice).unwrap_or_else(|| slice(x)), x.child_by_field_name("alias").map(slice).unwrap_or_else(|| slice(x)));
                    out.names.entry(format!("import {scope}{name}")).or_default().push(format!("{from} {what}"));
                }
                if !any {
                    out.loose.push(slice(d));
                }
            }
            "expression_statement" if d.named_child(0).is_some_and(|x| x.kind() == "string") => {}
            "expression_statement" if d.named_child_count() == 1 && d.named_child(0).is_some_and(|x| x.kind() == "assignment") => {
                let a = d.named_child(0).unwrap_or(d);
                let (left, right) = (a.child_by_field_name("left"), a.child_by_field_name("right"));
                let unread = scope.is_empty() || out.plain.contains(scope.trim_end_matches('.'));
                match (left, right) {
                    // Only a hint, which sets nothing.
                    (Some(l), None) if l.kind() == "identifier" && unread => {}
                    // A type hint in a class can be read by what decorates or makes the class, and
                    // the inside of a lambda is not in its value.
                    (Some(l), Some(r)) if l.kind() == "identifier" && (a.child_by_field_name("type").is_none() || unread) && !text[r.byte_range()].contains("lambda") && r.kind() != "assignment" => {
                        out.names.entry(format!("{scope}{}", slice(l))).or_default().push(slice(r));
                    }
                    _ => out.loose.push(format!("{scope}{}", slice(d))),
                }
            }
            _ => {
                let t = slice(d);
                // Only a type checker enters this.
                if !t.starts_with("if TYPE_CHECKING:") && !t.starts_with("if typing.TYPE_CHECKING:") {
                    out.loose.push(format!("{scope}{t}"));
                }
            }
        }
    }
}

fn other(path: &str) -> &'static str {
    let name = path.rsplit('/').next().unwrap_or(path);
    if is_terms(&name.to_uppercase()) {
        "it changes the terms of the code or who must review it"
    } else if path.starts_with(".github/") || matches!(name, ".travis.yml" | "appveyor.yml" | "azure-pipelines.yml" | ".gitlab-ci.yml") {
        "it changes what CI runs, which running the code can't show"
    } else if matches!(name, "go.mod" | "go.sum" | "pyproject.toml" | "setup.py" | "setup.cfg" | "package.json" | "Cargo.toml" | "Cargo.lock" | "uv.lock" | "poetry.lock" | "tox.ini") || name.starts_with("requirements") {
        "it changes dependencies or packaging, which running the code here can't show"
    } else {
        "it is not code the gate can run"
    }
}

/// One function: its lines and a number that changes when its code does.
struct Part {
    lines: (usize, usize),
    shape: u64,
}

struct Parts {
    functions: BTreeMap<String, Part>,
    declarations: BTreeMap<String, u64>,
    /// Those that call something when the program starts.
    acts: BTreeSet<String>,
    /// Everything outside functions.
    rest: u64,
}

impl Parts {
    fn same(&self, other: &Parts) -> bool {
        self.rest == other.rest && self.functions.len() == other.functions.len() && self.functions.iter().zip(&other.functions).all(|((n, a), (m, b))| n == m && a.shape == b.shape)
    }
}

fn parts(language: Language, text: &str) -> Option<Parts> {
    let tree = syntax::parse(language, text.as_bytes())?;
    if tree.root_node().has_error() {
        return None;
    }
    let mut w = Walk { language, text, functions: BTreeMap::new(), declarations: BTreeMap::new(), acts: BTreeSet::new(), scope: Vec::new() };
    let mut h = DefaultHasher::new();
    w.node(tree.root_node(), 0, &mut h);
    Some(Parts { functions: w.functions, declarations: w.declarations, acts: w.acts, rest: h.finish() })
}

struct Walk<'a> {
    language: Language,
    text: &'a str,
    functions: BTreeMap<String, Part>,
    declarations: BTreeMap<String, u64>,
    acts: BTreeSet<String>,
    /// Names of the classes and functions around.
    scope: Vec<String>,
}

impl Walk<'_> {
    fn slice(&self, n: Node) -> &str {
        &self.text[n.byte_range()]
    }

    fn field(&self, n: Node, name: &str) -> String {
        n.child_by_field_name(name).map(|c| self.slice(c).to_string()).unwrap_or_default()
    }

    fn node(&mut self, n: Node, depth: usize, h: &mut DefaultHasher) {
        if self.is_silent(n) {
            return;
        }
        match (self.language, n.kind()) {
            (Language::Python, "decorated_definition") if n.child_by_field_name("definition").is_some_and(|d| d.kind() == "function_definition") => {
                let d = n.child_by_field_name("definition").unwrap_or(n);
                let mut name = self.field(d, "name");
                let mut cursor = n.walk();
                for deco in n.children(&mut cursor).filter(|c| c.kind() == "decorator") {
                    let t = self.slice(deco).trim();
                    for kind in ["setter", "deleter"] {
                        if t.ends_with(&format!(".{kind}")) {
                            name = format!("{name}.{kind}");
                        }
                    }
                }
                self.function(n, name, h);
            }
            (Language::Python, "function_definition") => self.function(n, self.field(n, "name"), h),
            (Language::Python, "class_definition") => {
                self.scope.push(self.field(n, "name"));
                self.children(n, depth, h);
                self.scope.pop();
            }
            (Language::Go, "function_declaration") => self.function(n, self.field(n, "name"), h),
            (Language::Go, "method_declaration") => {
                let receiver = self.field(n, "receiver");
                let of = receiver.trim_matches(['(', ')']).split('[').next().unwrap_or("").rsplit([' ', '*']).next().unwrap_or("").to_string();
                self.function(n, format!("{of}.{}", self.field(n, "name")), h);
            }
            (Language::Go, "const_spec" | "var_spec" | "type_spec" | "type_alias") if self.scope.is_empty() => {
                let mut own = DefaultHasher::new();
                // A constant counted by iota depends on where it stands in its group.
                if n.kind() == "const_spec" && n.parent().is_some_and(|p| self.slice(p).contains("iota")) {
                    let mut before = 0;
                    let mut p = n.prev_named_sibling();
                    while let Some(x) = p {
                        before += usize::from(x.kind() == "const_spec");
                        p = x.prev_named_sibling();
                    }
                    before.hash(&mut own);
                }
                self.children(n, depth, &mut own);
                let shape = own.finish();
                let mut cursor = n.walk();
                let names: Vec<String> = n.children_by_field_name("name", &mut cursor).map(|c| self.slice(c).to_string()).filter(|s| s != ",").collect();
                for name in names {
                    let mut key = name.clone();
                    // `var _ Interface = ...` may stand there many times.
                    while self.declarations.contains_key(&key) {
                        key.push('\'');
                    }
                    if n.kind() == "var_spec" && self.slice(n).contains('(') {
                        self.acts.insert(key.clone());
                    }
                    self.declarations.insert(key, shape);
                }
                shape.hash(h);
            }
            _ => self.children(n, depth, h),
        }
    }

    fn function(&mut self, n: Node, name: String, h: &mut DefaultHasher) {
        self.scope.push(name.clone());
        let mut key = self.scope.join(".");
        while self.functions.contains_key(&key) {
            // Defined twice (an `if` with two versions, @overload): each is its own.
            key.push('\'');
        }
        let lines = (n.start_position().row + 1, n.end_position().row + 1);
        self.functions.insert(key.clone(), Part { lines, shape: 0 });
        let mut own = DefaultHasher::new();
        match n.child_by_field_name("definition") {
            Some(d) if n.kind() == "decorated_definition" => {
                let mut cursor = n.walk();
                let decorators: Vec<Node> = n.children(&mut cursor).filter(|c| c.kind() == "decorator").collect();
                for c in decorators {
                    self.node(c, 1, &mut own);
                }
                self.children(d, 0, &mut own);
            }
            _ => self.children(n, 0, &mut own),
        }
        self.scope.pop();
        if let Some(p) = self.functions.get_mut(&key) {
            p.shape = own.finish();
        }
        // The code around sees that it is defined here, not what is in it.
        ("function", name).hash(h);
    }

    fn children(&mut self, n: Node, depth: usize, h: &mut DefaultHasher) {
        let kind = n.kind();
        let whole = n.child_count() == 0 || (kind.contains("string") && kind != "string_list") || kind == "rune_literal";
        if whole {
            let t = self.slice(n);
            if !t.trim().is_empty() {
                (n.kind_id(), depth, t).hash(h);
            }
            return;
        }
        (n.kind_id(), depth).hash(h);
        let mut cursor = n.walk();
        let list: Vec<Node> = n.children(&mut cursor).collect();
        for c in list {
            self.node(c, depth + 1, h);
        }
    }

    /// Comments and docstrings, except the comments a compiler reads.
    fn is_silent(&self, n: Node) -> bool {
        let kind = n.kind();
        if kind == "comment" || kind == "line_comment" || kind == "block_comment" {
            let t = self.slice(n);
            return !(self.language == Language::Go && (t.starts_with("//go:") || t.starts_with("//export ") || t.starts_with("// +build") || t.starts_with("//line ") || t.contains("#cgo") || t.contains("#include")));
        }
        self.language == Language::Python && kind == "expression_statement" && n.named_child_count() == 1 && n.named_child(0).is_some_and(|c| c.kind() == "string" && !self.slice(c).starts_with(['f', 'F']))
    }
}

/// The changed line ranges of a `-U0` diff of one file: in the old version, in the new one.
fn hunks(diff: &str) -> (Lines, Lines) {
    let range = |s: &str| -> Option<(usize, usize)> {
        let (start, count) = s.split_once(',').map_or((s, "1"), |(a, b)| (a, b));
        let (start, count): (usize, usize) = (start.parse().ok()?, count.parse().ok()?);
        (count > 0).then(|| (start, start + count - 1))
    };
    let (mut old, mut new) = (Vec::new(), Vec::new());
    for h in diff.lines().filter_map(|l| l.strip_prefix("@@ -")) {
        let mut it = h.split(' ');
        old.extend(it.next().and_then(range));
        new.extend(it.next().and_then(|s| range(s.trim_start_matches('+'))));
    }
    (old, new)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(path: &str, old: &str, new: &str) -> Change {
        let mut c = Change { path: path.into(), ..Change::default() };
        c.kind = sort(&mut c, Some(old), Some(new));
        c
    }

    fn changed(c: &Change) -> Vec<&str> {
        c.functions.iter().filter(|f| f.changed).map(|f| f.name.as_str()).collect()
    }

    #[test]
    fn comments_docstrings_and_spacing_are_the_same_code() {
        assert_eq!(sorted("a.py", "def f(a):\n    return a\n", "# why\ndef f(a):\n    \"\"\"Doc.\"\"\"\n\n    return a  # yes\n").kind, Kind::Same);
        assert_eq!(sorted("a.go", "package a\n\nfunc F() int { return 1 }\n", "package a\n\n// F is one.\nfunc F() int {\n\treturn 1\n}\n").kind, Kind::Same);
    }

    #[test]
    fn a_moved_line_a_changed_string_and_a_directive_are_code() {
        // Same tokens, other block.
        assert_eq!(changed(&sorted("a.py", "def f(a):\n    if a:\n        b()\n    c()\n", "def f(a):\n    if a:\n        b()\n        c()\n")), ["f"]);
        assert_eq!(changed(&sorted("a.py", "def f():\n    return 'a b'\n", "def f():\n    return 'a  b'\n")), ["f"]);
        assert_ne!(sorted("a.go", "package a\n\nfunc F() {}\n", "package a\n\n//go:noinline\nfunc F() {}\n").kind, Kind::Same);
    }

    #[test]
    fn functions_are_named_as_the_probes_name_them() {
        let c = sorted("a.py", "class A:\n    @property\n    def x(self):\n        return 1\n    @x.setter\n    def x(self, v):\n        pass\n", "class A:\n    @property\n    def x(self):\n        return 2\n    @x.setter\n    def x(self, v):\n        self.v = v\n");
        assert_eq!(changed(&c), ["A.x", "A.x.setter"]);
        let c = sorted("a.go", "package a\n\nfunc (s *Set[T]) Add(v T) {}\n", "package a\n\nfunc (s *Set[T]) Add(v T) { s.n++ }\n");
        assert_eq!(changed(&c), ["Set.Add"]);
        assert!(!c.outside && c.declarations.is_empty());
    }

    #[test]
    fn a_go_constant_is_a_changed_declaration_and_a_new_one_is_not() {
        let c = sorted("a.go", "package a\n\nconst A = 1\n", "package a\n\nconst A = 2\n\nconst B = 1\n");
        assert_eq!(c.declarations, ["A"]);
        let c = sorted("a.go", "package a\n\nconst (\n\tA = iota\n\tB\n)\n", "package a\n\nconst (\n\tZ = iota\n\tA\n\tB\n)\n");
        assert_eq!(c.declarations, ["A", "B"]);
    }

    #[test]
    fn files_that_cannot_be_run_say_why() {
        assert!(matches!(sorted("go.mod", "module a\n", "module b\n").kind, Kind::Other(w) if w.contains("dependencies")));
        assert!(matches!(sorted("a.rs", "fn a() {}", "fn a() { b() }").kind, Kind::Other(w) if w.contains("not compared")));
        assert_eq!(sorted("a.rs", "fn a() {}", "// a\nfn a() {}").kind, Kind::Same);
    }

    #[test]
    fn a_version_line_and_an_ignore_list_are_told_from_what_matters() {
        let of = |old: &str, new: &str| version_only("pyproject.toml", old, new);
        assert!(of("[project]\nname = \"a\"\nversion = \"1.0\"\n", "[project]\nname = \"a\"\nversion = \"1.1\"\n").is_some());
        assert_eq!(of("[project]\nname = \"a\"\nversion = \"1.0\"\n", "[project]\nname = \"b\"\nversion = \"1.1\"\n"), None);
        // A dependency has a line that looks the same.
        assert_eq!(of("[tool.poetry.dependencies.b]\nversion = \"1.0\"\n", "[tool.poetry.dependencies.b]\nversion = \"1.1\"\n"), None);
        assert_eq!(version_only("other.toml", "[project]\nversion = \"1.0\"\n", "[project]\nversion = \"1.1\"\n"), None);
        let files = ["a.py", "build/b.py"];
        assert_eq!(ignored("*.pyc\n", &files), ignored("*.pyc\n.venv/\n", &files));
        assert_ne!(ignored("*.pyc\n", &files), ignored("*.pyc\nbuild/\n", &files));
    }

    #[test]
    fn public_hints_are_said_and_private_ones_are_not() {
        let of = |old: &str, new: &str| sorted("a.py", old, new).hints;
        assert_eq!(of("def f(a: int):\n    return a\n", "def f(a: str) -> str:\n    return a\n"), ["f"]);
        assert_eq!(of("class A:\n    def g(self, a):\n        return a\n", "class A:\n    def g(self, a: int):\n        return a\n"), ["A.g"]);
        assert!(of("def _f(a: int):\n    return a\n", "def _f(a: str):\n    return a\n").is_empty());
        assert!(of("def f(a):\n    b = a\n    return b\n", "def f(a):\n    b: int = a\n    return b\n").is_empty());
        // Nothing reads a hint alone in a plain class; a decorator or a base may.
        let loose = |head: &str| !sorted("a.py", &format!("{head}\n    x = 1\n"), &format!("{head}\n    _k: int\n    x = 1\n")).loose.is_empty();
        assert!(!loose("class A:") && loose("@d\nclass A:") && loose("class A(B):"));
    }

    #[test]
    fn a_shipped_testing_library_and_code_owners_are_neither_tests_nor_docs() {
        for p in ["a_test.go", "pkg/testdata/a.go", "tests/helpers.py", "pkg/tests/test_a.py", "tests/data/a.json", "a/test-data/x.pyi"] {
            assert!(is_test(p), "{p}");
        }
        for p in ["pkg/testing/util.py", "pkg/test/client.py", "test/server.go", "pkg/tests/base.py", "pkg/test/a.pyi"] {
            assert!(!is_test(p), "{p}");
        }
        for p in ["LICENSE.md", ".github/CODEOWNERS", "docs/requirements.txt", "changes.py"] {
            assert!(!is_docs(p), "{p}");
        }
        assert!(is_docs("README.md") && is_docs("CHANGES") && is_docs("docs/a.txt"));
    }

    #[test]
    fn python_code_outside_functions_is_named_or_loose() {
        let old = "import a\nfrom b import c\nX = 1\nY = 2\n\nclass A(B):\n    class T:\n        WORDS = {1: 2}\n    f: int = 1\n\nif X:\n    Y = 3\n";
        let of = |new: &str| {
            let c = sorted("a.py", old, new);
            (c.assigned.join(","), c.loose.join(","))
        };
        let is = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(of(&old.replace("{1: 2}", "{1: 2, 3: 4}")), is("A.T.WORDS", ""));
        assert_eq!(of(&old.replace("from b", "from d")), is("import c", ""));
        assert_eq!(of(&old.replace("A(B)", "A(C)")), is("A", ""));
        assert_eq!(of(&old.replace("import a\n", "import a\nimport z\n")), is("", ""));
        assert_eq!(of(&old.replace("f: int", "f: str")), is("", "A.f: int = 1,A.f: str = 1"));
        assert_eq!(of(&old.replace("    Y = 3", "    Y = 4")), is("", "if X: Y = 3,if X: Y = 4"));
        assert_eq!(of(&old.replace("Y = 2", "Y = lambda: 2")), is("", "Y = lambda: 2"));
    }

    #[test]
    fn hunk_lines_of_both_sides() {
        assert_eq!(hunks("@@ -3 +3,2 @@ def f\n-a\n+b\n+c\n@@ -9,2 +10,0 @@\n"), (vec![(3, 3), (9, 10)], vec![(3, 4)]));
    }
}
