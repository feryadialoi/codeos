//! What a change is made of: which files only say something (docs, comments), which are inputs
//! (tests), which are code to run, and which functions in them are different. Decided from the
//! syntax tree, not from the diff, so moving a line or rewrapping a comment is no change.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use tree_sitter::Node;

use super::trees::git;
use crate::syntax::{self, Language};

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Docs,
    Tests,
    /// Code whose syntax tree is the same: comments, docstrings, spacing.
    Same,
    Code(Language),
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

#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub path: String,
    pub kind: Kind,
    pub functions: Vec<Function>,
    /// Declarations outside functions (Go constants, variables, types) changed or removed.
    pub declarations: Vec<String>,
    /// Whether anything outside functions is different.
    pub outside: bool,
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
    matches!(ext, "md" | "rst" | "adoc" | "markdown")
        || ["AUTHORS", "CONTRIBUTORS", "CHANGELOG", "CHANGES", "README"].iter().any(|p| upper.starts_with(p) && matches!(ext, "" | "txt"))
        || (!name.starts_with("requirements") && matches!(ext, "txt" | "png" | "svg" | "gif" | "jpg" | "jpeg" | "webp" | "css" | "html") && path.split('/').any(|d| matches!(d, "docs" | "doc")))
}

/// A test, or what tests read. Code in a folder of tests is one only at the top of the project:
/// deeper down it can be a testing library that the project gives its users.
pub fn is_test(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let mut folders = path.split('/').rev().skip(1);
    match name.rsplit_once('.').map_or("", |(_, e)| e) {
        "go" => name.ends_with("_test.go") || folders.any(|d| d == "testdata"),
        "py" => name.ends_with("_test.py") || name.starts_with("test_") || name == "conftest.py" || path.starts_with("tests/") || path.starts_with("test/"),
        _ if Language::detect_builtin(Path::new(path)).is_some_and(|l| matches!(l, Language::Rust | Language::JavaScript | Language::TypeScript | Language::Tsx | Language::Java | Language::C | Language::Cpp)) || name.ends_with(".pyi") => false,
        _ => folders.any(|d| matches!(d, "tests" | "test" | "testdata" | "test_data")),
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
        let mut c = Change { path: path.to_string(), kind: Kind::Docs, functions: Vec::new(), declarations: Vec::new(), outside: false, old_lines: Vec::new(), new_lines: Vec::new(), is_new: false };
        c.kind = match kind {
            Some(k) => k,
            None => {
                let (old, new_text) = (show(base), show(new));
                c.is_new = old.is_none();
                sort(&mut c, old.as_deref(), new_text.as_deref())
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

/// The kind of a file by its two versions; fills in the functions of `c`.
fn sort(c: &mut Change, old: Option<&str>, new: Option<&str>) -> Kind {
    let language = Language::detect_builtin(Path::new(&c.path));
    if old == new {
        return Kind::Other("its mode or type changed".into());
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
    c.outside = a.rest != b.rest;
    Kind::Code(language)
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
    let mut w = Walk { language, text, functions: BTreeMap::new(), declarations: BTreeMap::new(), scope: Vec::new() };
    let mut h = DefaultHasher::new();
    w.node(tree.root_node(), 0, &mut h);
    Some(Parts { functions: w.functions, declarations: w.declarations, rest: h.finish() })
}

struct Walk<'a> {
    language: Language,
    text: &'a str,
    functions: BTreeMap<String, Part>,
    declarations: BTreeMap<String, u64>,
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
        let mut c = Change { path: path.into(), kind: Kind::Docs, functions: Vec::new(), declarations: Vec::new(), outside: false, old_lines: Vec::new(), new_lines: Vec::new(), is_new: false };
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
    fn a_shipped_testing_library_and_code_owners_are_neither_tests_nor_docs() {
        for p in ["a_test.go", "pkg/testdata/a.go", "tests/helpers.py", "pkg/tests/test_a.py", "tests/data/a.json"] {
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
    fn hunk_lines_of_both_sides() {
        assert_eq!(hunks("@@ -3 +3,2 @@ def f\n-a\n+b\n+c\n@@ -9,2 +10,0 @@\n"), (vec![(3, 3), (9, 10)], vec![(3, 4)]));
    }
}
