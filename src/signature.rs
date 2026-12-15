//! `codeos edit add-param` and `remove-param` (specs/change-signature.md): add or remove a
//! function's parameter and update every call.
//!
//! The call sites are the language server's references to the function. The declaration's
//! parameter list and each call's argument list are read from the tree-sitter syntax tree with
//! the list code of `structural.rs` (which also reads the tokens of a Rust macro), so the edits
//! are byte ranges of the text, applied to each file once. If one reference is not a call that
//! can be changed, nothing is written and the places are listed.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::PathBuf;

use ropey::Rope;
use serde_json::json;
use tree_sitter::{Node, Tree};

use crate::cli::{Sessions, full_path};
use crate::lsp::{self, Pending};
use crate::query::{self, Output};
use crate::structural::{List, indent_at, list_in};
use crate::symedit::{diagnostics_text, find_param, resolve, signature_start, symbols_of, write_atomic};
use crate::syntax::{self, Language};

/// What to do to the signature.
pub enum Change<'a> {
    /// Insert the parameter `text` at `at` and the expression `value` as the argument there.
    Add { text: &'a str, at: usize, value: &'a str },
    /// Remove the parameter named `name`.
    Remove { name: &'a str },
}

/// A byte range of a file's text that becomes `text`.
#[derive(Clone, Debug, PartialEq)]
pub struct Replace {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// `src` with every edit applied. Edits are made last to first, and one that lies inside
/// another (`f(f(1, 2), 3)` removing the first argument of both) moves the outer end by what
/// the inner one changed.
pub fn apply_edits(src: &str, edits: &[Replace]) -> String {
    let mut pending = edits.to_vec();
    pending.sort_by(|a, b| (b.start, b.end).cmp(&(a.start, a.end)));
    pending.dedup();
    let mut out = src.to_string();
    for i in 0..pending.len() {
        let e = pending[i].clone();
        out.replace_range(e.start..e.end, &e.text);
        let delta = e.text.len() as isize - (e.end - e.start) as isize;
        for p in &mut pending[i + 1..] {
            if p.end >= e.end && p.end > e.start {
                p.end = (p.end as isize + delta) as usize;
            }
        }
    }
    out
}

// ---- the declaration -----------------------------------------------------------------------

/// One parameter of a declaration.
struct Param {
    /// The whole item of the list.
    item: Range<usize>,
    /// Its index among the list's items.
    part: usize,
    /// Its name; for a Go group like `a, b int` the name of this member.
    name: Range<usize>,
    /// The names of the group this one is in, when the item names several parameters.
    group: Vec<Range<usize>>,
    /// Where it is in that group.
    pos: usize,
    receiver: bool,
}

/// A function's parameter list.
pub struct Signature<'t> {
    list: List<'t>,
    params: Vec<Param>,
}

impl Signature<'_> {
    fn receiver(&self) -> bool {
        self.params.first().is_some_and(|p| p.receiver)
    }

    /// How many parameters there are, the receiver (`self`, `cls`) not counted.
    pub fn count(&self) -> usize {
        self.params.len() - usize::from(self.receiver())
    }
}

const DECLARATIONS: [&str; 9] = [
    "function_item",
    "function_signature_item",
    "function_declaration",
    "method_declaration",
    "method_elem",
    "method_definition",
    "function_definition",
    "constructor_declaration",
    "abstract_method_signature",
];

/// The parameter list of the function whose name starts at byte `name_at`.
pub fn signature_at<'t>(language: Language, tree: &'t Tree, src: &str, name_at: usize) -> Result<Signature<'t>, String> {
    let mut node = tree.root_node().descendant_for_byte_range(name_at, (name_at + 1).min(src.len())).ok_or("no code at the function's name")?;
    let list = loop {
        let named_here = node.child_by_field_name("name").is_some_and(|n| n.start_byte() <= name_at && name_at < n.end_byte());
        if named_here && let Some(params) = node.child_by_field_name("parameters") {
            break list_in(language, params).ok_or("the function's parameters are not a list this edit can read")?;
        }
        node = node.parent().ok_or("the name is not a function's name in the syntax tree")?;
    };
    let python_method = language == Language::Python && std::iter::successors(Some(node), |n| n.parent()).any(|n| n.kind() == "class_definition");
    let mut params = Vec::new();
    let mut cursor = list.node.walk();
    let items: Vec<Node> = list.node.named_children(&mut cursor).filter(|c| !c.kind().contains("comment")).collect();
    for (part, item) in items.iter().enumerate() {
        let receiver = match language {
            Language::Rust => item.kind() == "self_parameter",
            Language::Python => python_method && part == 0 && matches!(&src[item.byte_range()], "self" | "cls"),
            _ => false,
        };
        // Go: `a, b int` is one item naming two parameters.
        let mut c = item.walk();
        let names: Vec<Range<usize>> = if language == Language::Go { item.children_by_field_name("name", &mut c).map(|n| n.byte_range()).collect() } else { Vec::new() };
        if names.len() > 1 {
            for (pos, n) in names.iter().enumerate() {
                params.push(Param { item: item.byte_range(), part, name: n.clone(), group: names.clone(), pos, receiver: false });
            }
        } else {
            params.push(Param { item: item.byte_range(), part, name: item.byte_range(), group: Vec::new(), pos: 0, receiver });
        }
    }
    if params.iter().skip(1).any(|p| p.receiver) {
        return Err("the receiver is not the first parameter".into());
    }
    Ok(Signature { list, params })
}

/// Where and what to insert so `text` becomes item `at` of `list` (`at` equal to the item count
/// appends). A list written one item per line gets a line of its own with its neighbors' indent.
fn insert_item(list: &List, src: &str, at: usize, text: &str) -> Replace {
    let n = list.items.len();
    let at_line_start = |i: usize| src[..list.items[i].range.start].rsplit('\n').next().is_some_and(|l| l.trim().is_empty());
    let (pos, new) = if n == 0 {
        (list.open.end, text.to_string())
    } else if list.multiline(src) && at_line_start(at.min(n - 1)) {
        let indent = indent_at(src, list.items[at.min(n - 1)].range.start);
        if at < n {
            (list.items[at].range.start, format!("{text},\n{indent}"))
        } else {
            let last = list.items[n - 1].range.end;
            match src[last..list.close.start].find(',') {
                Some(c) => (last + c + 1, format!("\n{indent}{text},")),
                None => (last, format!(",\n{indent}{text}")),
            }
        }
    } else if at < n {
        (list.items[at].range.start, format!("{text}, "))
    } else {
        (list.items[n - 1].range.end, format!(", {text}"))
    };
    Replace { start: pos, end: pos, text: new }
}

/// The bytes that go when item `part` of `list` is removed, with its separator.
fn remove_item(list: &List, part: usize) -> Result<Replace, String> {
    if list.has_comment {
        return Err("the list has a comment inside".into());
    }
    let items = &list.items;
    let (start, end) = match items.len() {
        0 => return Err("the list is empty".into()),
        1 => (list.open.end, list.close.start),
        n if part + 1 < n => (items[part].range.start, items[part + 1].range.start),
        _ => (items[part - 1].range.end, items[part].range.end),
    };
    Ok(Replace { start, end, text: String::new() })
}

impl Signature<'_> {
    /// The edit that declares `text` as parameter `at`.
    pub fn add(&self, src: &str, at: usize, text: &str) -> Result<Replace, String> {
        if at > self.count() {
            return Err(format!("the function has {} parameters, so --at {at} is past the end", self.count()));
        }
        let k = at + usize::from(self.receiver());
        let part = match self.params.get(k) {
            Some(p) if p.pos > 0 => return Err("the index is inside a group of parameters that share a type (a, b int)".into()),
            Some(p) => p.part,
            None => self.list.items.len(),
        };
        Ok(insert_item(&self.list, src, part, text))
    }

    /// The index (receiver not counted) of the parameter whose name or item holds byte `at`.
    pub fn index_of(&self, at: usize) -> Option<usize> {
        let k = self.params.iter().position(|p| p.name.start <= at && at < p.name.end).or_else(|| self.params.iter().position(|p| p.item.start <= at && at < p.item.end))?;
        if self.params[k].receiver { None } else { Some(k - usize::from(self.receiver())) }
    }

    /// The edit that removes parameter `index`.
    pub fn remove(&self, index: usize) -> Result<Replace, String> {
        let p = &self.params[index + usize::from(self.receiver())];
        if p.group.len() < 2 {
            return remove_item(&self.list, p.part);
        }
        let g = &p.group;
        Ok(if p.pos + 1 < g.len() {
            Replace { start: g[p.pos].start, end: g[p.pos + 1].start, text: String::new() }
        } else {
            Replace { start: g[p.pos - 1].end, end: g[p.pos].end, text: String::new() }
        })
    }
}

// ---- a call --------------------------------------------------------------------------------

/// What a reference is.
pub enum Site<'t> {
    /// A call: its argument list, and whether it is written `x.f(a)` (the receiver is not an
    /// argument).
    Call { args: List<'t>, method: bool },
    /// A `use` or `import` line: nothing to change.
    Import,
}

const IMPORTS: [&str; 6] = ["use_declaration", "import_spec", "import_declaration", "import_statement", "import_from_statement", "import_clause"];

/// The reference whose name starts at byte `at`: a call, an import, or why it is neither.
pub fn site_at<'t>(language: Language, tree: &'t Tree, src: &str, at: usize) -> Result<Site<'t>, &'static str> {
    let leaf = tree.root_node().descendant_for_byte_range(at, (at + 1).min(src.len())).ok_or("no code here")?;
    if std::iter::successors(Some(leaf), |n| n.parent()).any(|n| IMPORTS.contains(&n.kind())) {
        return Ok(Site::Import);
    }
    let same = |a: Option<Node>, b: Node| a.is_some_and(|a| a.id() == b.id());
    let parent = leaf.parent().ok_or("no code here")?;
    if DECLARATIONS.contains(&parent.kind()) && same(parent.child_by_field_name("name"), leaf) {
        return Err("another declaration of the same name");
    }
    // Inside a Rust macro the parser sees tokens: `name` then a `( ... )` tree.
    if parent.kind() == "token_tree" {
        let next = leaf.next_sibling().filter(|n| n.kind() == "token_tree" && src[n.byte_range()].starts_with('('));
        let args = next.and_then(|n| list_in(language, n)).ok_or("a macro argument that is not a call")?;
        let method = leaf.prev_sibling().is_some_and(|p| p.kind() == ".");
        return Ok(Site::Call { args, method });
    }
    // Java names the method in the call itself.
    if parent.kind() == "method_invocation" && same(parent.child_by_field_name("name"), leaf) {
        let args = parent.child_by_field_name("arguments").and_then(|n| list_in(language, n)).ok_or("a call whose arguments cannot be read")?;
        return Ok(Site::Call { args, method: parent.child_by_field_name("object").is_some() });
    }
    // Climb through `x.f`, `Type::f`, `f::<T>` to the callee, then to its call.
    let (mut callee, mut method) = (leaf, false);
    loop {
        let Some(p) = callee.parent() else { return Err("not a call") };
        let last = |field: &str| same(p.child_by_field_name(field), callee);
        match p.kind() {
            "field_expression" | "selector_expression" | "member_expression" | "attribute" if last("field") || last("property") || last("attribute") => method = true,
            "scoped_identifier" if last("name") => {}
            "generic_function" if last("function") => {}
            "call_expression" | "call" if last("function") => {
                let args = p.child_by_field_name("arguments").and_then(|n| list_in(language, n)).ok_or("a call whose arguments cannot be read")?;
                return Ok(Site::Call { args, method });
            }
            _ => return Err("not a call (the function is used as a value)"),
        }
        callee = p;
    }
}

/// The edit one call needs, `index` being the parameter's index with the receiver not counted.
fn call_edit(args: &List, src: &str, method: bool, receiver: bool, change: &Change, index: usize) -> Result<Replace, String> {
    let at = index + usize::from(receiver && !method);
    let n = args.items.len();
    match change {
        Change::Add { value, .. } if at <= n => Ok(insert_item(args, src, at, value)),
        Change::Add { .. } => Err(format!("the call has {n} arguments, none at index {at}")),
        Change::Remove { .. } if at < n => remove_item(args, at),
        Change::Remove { .. } => Err(format!("the call has {n} arguments, none at index {at}")),
    }
}

// ---- the command ---------------------------------------------------------------------------

/// One file being changed.
struct Work {
    shown: String,
    src: String,
    edits: Vec<Replace>,
}

/// `edit add-param <file> <symbol> <param-text> --at N --value EXPR` and
/// `edit remove-param <file> <symbol> <param-name>`.
pub fn from_args(sessions: &mut Sessions, a: &query::Args) -> Result<Output, String> {
    match a.positional.as_slice() {
        [op, file, symbol, text] if op == "add-param" => {
            let at = a.at.ok_or("add-param needs --at <index>")?;
            let value = a.value.as_deref().filter(|v| !v.trim().is_empty()).ok_or("add-param needs --value <expression>")?;
            query(sessions, file, symbol, Change::Add { text, at, value })
        }
        [op, file, symbol, name] if op == "remove-param" => query(sessions, file, symbol, Change::Remove { name }),
        _ => Err(format!("give add-param <file> <symbol> <param-text> --at <index> --value <expression>, or remove-param <file> <symbol> <param-name>\n\n{}", crate::symedit::USAGE)),
    }
}

/// Edits the declaration of `symbol` in `file` and every call of it.
fn query(sessions: &mut Sessions, file: &str, symbol: &str, change: Change) -> Result<Output, String> {
    let path = full_path(file)?;
    let (rope, syms) = symbols_of(sessions, &path)?;
    let (shown, utf8) = {
        let s = sessions.for_path(&path)?;
        (s.shows(&path), s.utf8())
    };
    let sym = resolve(&syms, symbol, &shown)?;
    let language = Language::detect(&path).ok_or_else(|| format!("{shown}: no syntax for this file"))?;
    let end = lsp::from_position(&rope, &sym.end_pos, utf8);
    let base = signature_start(&rope, sym, end);
    let src = rope.to_string();
    let tree = syntax::parse(language, src.as_bytes()).ok_or_else(|| format!("{shown}: cannot parse the file"))?;
    let name_byte = rope.char_to_byte(base);
    let sig = signature_at(language, &tree, &src, name_byte).map_err(|e| format!("{shown}: {} {e}", sym.full()))?;

    // The parameter and its declaration edit.
    let (index, declaration) = match &change {
        Change::Add { text, at, .. } => {
            if text.trim().is_empty() {
                return Err("the parameter text is empty".into());
            }
            (*at, sig.add(&src, *at, text).map_err(|e| format!("{shown}: {e}"))?)
        }
        Change::Remove { name } => {
            let signature: String = rope.slice(base..end.max(base)).chars().collect();
            let off = find_param(&signature, name).ok_or_else(|| format!("{shown}: {} has no parameter {name:?}", sym.full()))?;
            let index = sig.index_of(rope.char_to_byte(base + off)).ok_or_else(|| format!("{shown}: {name:?} is the receiver, which has no argument to remove"))?;
            (index, sig.remove(index).map_err(|e| format!("{shown}: {e}"))?)
        }
    };
    let receiver = sig.receiver();
    let at_name = format!("{}:{}", shown, rope.char_to_line(base) + 1);

    let mut work: BTreeMap<PathBuf, Work> = BTreeMap::new();
    work.insert(path.clone(), Work { shown: shown.clone(), src: src.clone(), edits: vec![declaration] });

    // Every reference, one call each.
    let uri = lsp::path_to_uri(&path);
    let found = {
        let session = sessions.for_path(&path)?;
        session.ask(
            "textDocument/references",
            |u| json!({ "textDocument": { "uri": uri }, "position": lsp::to_position(&rope, base, u), "context": { "includeDeclaration": false } }),
            || Pending::References,
        )?
    };
    let mut refs = lsp::locations(&found);
    let mut seen = Vec::new();
    let mut refused: Vec<String> = Vec::new();
    refs.sort_by(|a, b| (a.0.clone(), a.1["line"].as_u64(), a.1["character"].as_u64()).cmp(&(b.0.clone(), b.1["line"].as_u64(), b.1["character"].as_u64())));
    for (p, position) in refs {
        let session = sessions.for_path(&path)?;
        let text: Rope = session.doc(&p)?;
        let char_at = lsp::from_position(&text, &position, session.utf8());
        let line = text.char_to_line(char_at);
        let place = format!("{}:{}:{}", session.shows(&p), line + 1, char_at - text.line_to_char(line) + 1);
        if seen.contains(&(p.clone(), char_at)) {
            continue;
        }
        seen.push((p.clone(), char_at));
        let file_src = text.to_string();
        let byte = text.char_to_byte(char_at);
        let lang = Language::detect(&p).ok_or_else(|| format!("{place}  no syntax for this file"))?;
        let Some(tree) = syntax::parse(lang, file_src.as_bytes()) else {
            refused.push(format!("  {place}  the file cannot be parsed"));
            continue;
        };
        let entry = work.entry(p.clone()).or_insert_with(|| Work { shown: session.shows(&p), src: file_src.clone(), edits: Vec::new() });
        match site_at(lang, &tree, &file_src, byte) {
            Ok(Site::Import) => {}
            Ok(Site::Call { args, method }) => match call_edit(&args, &file_src, method, receiver, &change, index) {
                Ok(e) => entry.edits.push(e),
                Err(why) => refused.push(format!("  {place}  {why}")),
            },
            Err(why) => refused.push(format!("  {place}  {why}")),
        }
    }
    if !refused.is_empty() {
        return Err(format!("{} places cannot be changed, so nothing was written:\n{}", refused.len(), refused.join("\n")));
    }

    // Write each file once, then read what the server says.
    let mut changed: Vec<(String, usize)> = Vec::new();
    let mut paths = Vec::new();
    for (p, w) in &work {
        if w.edits.is_empty() {
            continue;
        }
        write_atomic(p, &apply_edits(&w.src, &w.edits))?;
        changed.push((w.shown.clone(), w.edits.len()));
        paths.push(p.display().to_string());
    }
    let total: usize = changed.iter().map(|c| c.1).sum();
    let what = match &change {
        Change::Add { text, at, value } => format!("added parameter `{text}` at {at} to {} with the argument `{value}`", sym.full()),
        Change::Remove { name } => format!("removed parameter {name} (index {index}) from {}", sym.full()),
    };
    let mut out = format!("{at_name}  {what}: {total} edits in {} files\n", changed.len());
    for (f, n) in &changed {
        out.push_str(&format!("  {f}  {n}\n"));
    }
    let diag = query::diagnostics(sessions, &paths)?;
    out.push_str(&diagnostics_text(&diag));
    Ok(Output {
        text: out,
        json: json!({
            "op": if matches!(change, Change::Add { .. }) { "added parameter" } else { "removed parameter" },
            "symbol": sym.full(), "path": shown, "index": index, "edits": total,
            "files": changed.iter().map(|(f, n)| json!({ "path": f, "edits": n })).collect::<Vec<_>>(),
            "errors": diag.json["errors"], "warnings": diag.json["warnings"], "diagnostics": diag.json["diagnostics"],
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(language: Language, src: &str) -> Tree {
        syntax::parse(language, src.as_bytes()).unwrap()
    }

    /// The declaration's edit for `change` on the function named `name` in `src`.
    fn declare(language: Language, src: &str, name: &str, change: &Change) -> Result<(Replace, Signature<'static>), String> {
        let tree: &'static Tree = Box::leak(Box::new(parsed(language, src)));
        let at = src.find(&format!("{name}(")).or_else(|| src.find(&format!("{name}<"))).unwrap();
        let sig = signature_at(language, tree, src, at)?;
        let edit = match change {
            Change::Add { text, at, .. } => sig.add(src, *at, text)?,
            Change::Remove { name: param } => {
                let open = at + src[at..].find('(').unwrap();
                let byte = open + src[open..].find(param).unwrap();
                sig.remove(sig.index_of(byte).ok_or("the receiver")?)?
            }
        };
        Ok((edit, sig))
    }

    /// The call whose callee name starts at the first `needle` in `src`: its arguments' texts and
    /// whether it is written `x.f(a)`.
    fn call(language: Language, src: &str, needle: &str) -> Result<(Vec<String>, bool), String> {
        let tree = parsed(language, src);
        match site_at(language, &tree, src, src.find(needle).unwrap()) {
            Ok(Site::Call { args, method }) => Ok((args.items.iter().map(|i| src[i.range.clone()].to_string()).collect(), method)),
            Ok(Site::Import) => Err("import".into()),
            Err(why) => Err(why.into()),
        }
    }

    fn add_at(src: &str, args: &List, at: usize, value: &str) -> String {
        apply_edits(src, &[insert_item(args, src, at, value)])
    }

    #[test]
    fn edits_inside_edits_move_the_outer_end() {
        let src = "f(f(1, 2), 3)";
        let rm = |a, b| Replace { start: a, end: b, text: String::new() };
        // Remove the first argument of the outer call and of the inner one.
        assert_eq!(apply_edits(src, &[rm(2, 11), rm(4, 7)]), "f(3)");
        let add = |at, t: &str| Replace { start: at, end: at, text: t.into() };
        assert_eq!(apply_edits(src, &[add(2, "0, "), add(4, "9, "), add(9, ", 8")]), "f(0, f(9, 1, 2), 8, 3)");
    }

    #[test]
    fn a_rust_declaration_takes_a_parameter_after_self() {
        // spec: change-signature.AC-011
        let src = "impl S {\n    fn area(&self, w: u32) -> u32 { w }\n}\n";
        let (edit, sig) = declare(Language::Rust, src, "area", &Change::Add { text: "h: u32", at: 1, value: "" }).unwrap();
        assert_eq!(apply_edits(src, &[edit]), "impl S {\n    fn area(&self, w: u32, h: u32) -> u32 { w }\n}\n");
        assert_eq!((sig.count(), sig.receiver()), (1, true));
        let (edit, _) = declare(Language::Rust, src, "area", &Change::Add { text: "h: u32", at: 0, value: "" }).unwrap();
        assert_eq!(apply_edits(src, &[edit]), "impl S {\n    fn area(&self, h: u32, w: u32) -> u32 { w }\n}\n");
        let (edit, _) = declare(Language::Rust, src, "area", &Change::Remove { name: "w" }).unwrap();
        assert_eq!(apply_edits(src, &[edit]), "impl S {\n    fn area(&self) -> u32 { w }\n}\n");
        assert!(declare(Language::Rust, src, "area", &Change::Add { text: "h: u32", at: 2, value: "" }).is_err());
    }

    #[test]
    fn grouped_go_parameters_lose_only_the_name() {
        // spec: change-signature.AC-006
        let src = "package p\n\nfunc Pair(a, b int) {}\n";
        let (edit, _) = declare(Language::Go, src, "Pair", &Change::Remove { name: "b" }).unwrap();
        assert_eq!(apply_edits(src, &[edit]), "package p\n\nfunc Pair(a int) {}\n");
        let (edit, _) = declare(Language::Go, src, "Pair", &Change::Remove { name: "a" }).unwrap();
        assert_eq!(apply_edits(src, &[edit]), "package p\n\nfunc Pair(b int) {}\n");
        let (edit, _) = declare(Language::Go, src, "Pair", &Change::Add { text: "c string", at: 0, value: "" }).unwrap();
        assert_eq!(apply_edits(src, &[edit]), "package p\n\nfunc Pair(c string, a, b int) {}\n");
        let (edit, _) = declare(Language::Go, src, "Pair", &Change::Add { text: "c string", at: 2, value: "" }).unwrap();
        assert_eq!(apply_edits(src, &[edit]), "package p\n\nfunc Pair(a, b int, c string) {}\n");
        assert!(declare(Language::Go, src, "Pair", &Change::Add { text: "c string", at: 1, value: "" }).err().unwrap().contains("share a type"));
    }

    #[test]
    fn a_call_is_found_in_each_language() {
        // spec: change-signature.AC-011
        let rust = "fn main() {\n    s.area(2, g(3));\n    Shape::area(&s, 3);\n    area::<u8>(1);\n}\n";
        assert_eq!(call(Language::Rust, rust, "area(2").unwrap(), (vec!["2".into(), "g(3)".into()], true));
        assert_eq!(call(Language::Rust, rust, "area(&s").unwrap(), (vec!["&s".into(), "3".into()], false));
        assert_eq!(call(Language::Rust, rust, "area::<").unwrap(), (vec!["1".into()], false));
        let go = "package p\n\nfunc g() {\n\tc.Add(1, x)\n\tpkg.Sum(a, b)\n}\n";
        assert_eq!(call(Language::Go, go, "Add(").unwrap(), (vec!["1".into(), "x".into()], true));
        assert_eq!(call(Language::Go, go, "Sum(").unwrap().0, ["a", "b"]);
        let java = "class A { void m() { this.run(1, 2); run(3); } }\n";
        assert_eq!(call(Language::Java, java, "run(1").unwrap(), (vec!["1".into(), "2".into()], true));
        assert_eq!(call(Language::Java, java, "run(3").unwrap(), (vec!["3".into()], false));
        let ts = "const a = obj.run(1, 2);\nrun(3);\n";
        assert_eq!(call(Language::TypeScript, ts, "run(1").unwrap(), (vec!["1".into(), "2".into()], true));
        assert_eq!(call(Language::JavaScript, ts, "run(3").unwrap(), (vec!["3".into()], false));
        let py = "x = obj.run(1, k=2)\nrun(3)\n";
        assert_eq!(call(Language::Python, py, "run(1").unwrap(), (vec!["1".into(), "k=2".into()], true));
        assert_eq!(call(Language::Python, py, "run(3").unwrap(), (vec!["3".into()], false));
        // Declarations in the other languages.
        let (edit, _) = declare(Language::Java, "class A { int run(String name, int n) { return n; } }", "run", &Change::Remove { name: "name" }).unwrap();
        assert_eq!(apply_edits("class A { int run(String name, int n) { return n; } }", &[edit]), "class A { int run(int n) { return n; } }");
        let src = "function run(a: number, b = 2) {}\n";
        let (edit, _) = declare(Language::TypeScript, src, "run", &Change::Add { text: "c?: string", at: 2, value: "" }).unwrap();
        assert_eq!(apply_edits(src, &[edit]), "function run(a: number, b = 2, c?: string) {}\n");
        let src = "class A:\n    def run(self, a, b=1):\n        pass\n";
        let (edit, sig) = declare(Language::Python, src, "run", &Change::Add { text: "c=3", at: 0, value: "" }).unwrap();
        assert_eq!(apply_edits(src, &[edit]), "class A:\n    def run(self, c=3, a, b=1):\n        pass\n");
        assert_eq!((sig.count(), sig.receiver()), (2, true));
    }

    #[test]
    fn calls_inside_a_rust_macro_are_found() {
        // spec: change-signature.AC-009
        let src = "fn main() {\n    println!(\"{}\", total(1, 2));\n    let v = vec![x.total(3)];\n}\n";
        let (items, method) = call(Language::Rust, src, "total(1").unwrap();
        assert_eq!((items, method), (vec!["1".into(), "2".into()], false));
        assert_eq!(call(Language::Rust, src, "total(3").unwrap(), (vec!["3".into()], true));
        let tree = parsed(Language::Rust, src);
        let Ok(Site::Call { args, .. }) = site_at(Language::Rust, &tree, src, src.find("total(1").unwrap()) else { panic!() };
        assert_eq!(add_at(src, &args, 2, "9"), src.replace("total(1, 2)", "total(1, 2, 9)"));
        assert_eq!(apply_edits(src, &[remove_item(&args, 1).unwrap()]), src.replace("total(1, 2)", "total(1)"));
    }

    #[test]
    fn arguments_one_per_line_keep_their_layout() {
        // spec: change-signature.AC-010
        let src = "fn main() {\n    run(\n        1,\n        2,\n    );\n}\n";
        let tree = parsed(Language::Rust, src);
        let Ok(Site::Call { args, .. }) = site_at(Language::Rust, &tree, src, src.find("run").unwrap()) else { panic!() };
        let added = add_at(src, &args, 2, "3");
        assert_eq!(added, "fn main() {\n    run(\n        1,\n        2,\n        3,\n    );\n}\n");
        let tree = parsed(Language::Rust, &added);
        let Ok(Site::Call { args, .. }) = site_at(Language::Rust, &tree, &added, added.find("run").unwrap()) else { panic!() };
        assert_eq!(apply_edits(&added, &[remove_item(&args, 2).unwrap()]), src);
        assert_eq!(add_at(&added, &args, 0, "0").lines().nth(2), Some("        0,"));
        // Without a trailing comma the last line gets one.
        let src = "fn main() {\n    run(\n        1,\n        2\n    );\n}\n";
        let tree = parsed(Language::Rust, src);
        let Ok(Site::Call { args, .. }) = site_at(Language::Rust, &tree, src, src.find("run").unwrap()) else { panic!() };
        assert_eq!(add_at(src, &args, 2, "3"), "fn main() {\n    run(\n        1,\n        2,\n        3\n    );\n}\n");
    }

    #[test]
    fn a_use_that_is_not_a_call_is_named() {
        // spec: change-signature.AC-007
        let src = "use crate::area;\nfn main() {\n    apply(area);\n    let f = area;\n}\nimpl T for S {\n    fn area(&self) {}\n}\n";
        assert_eq!(call(Language::Rust, src, "area;").unwrap_err(), "import");
        assert!(call(Language::Rust, src, "area);").unwrap_err().contains("used as a value"));
        assert!(call(Language::Rust, src, "area;\n}").unwrap_err().contains("used as a value"));
        assert!(call(Language::Rust, src, "area(&self").unwrap_err().contains("another declaration"));
        let go = "package p\n\nimport \"x/area\"\n\nfunc f() { g(area) }\n";
        assert_eq!(call(Language::Go, go, "area\"").unwrap_err(), "import");
        assert!(call(Language::Go, go, "area)").is_err());
    }

    #[test]
    fn a_call_with_too_few_arguments_is_refused() {
        // spec: change-signature.AC-008
        let src = "fn main() { run(1); }\n";
        let tree = parsed(Language::Rust, src);
        let Ok(Site::Call { args, method }) = site_at(Language::Rust, &tree, src, src.find("run").unwrap()) else { panic!() };
        let add = Change::Add { text: "n: u8", at: 3, value: "0" };
        assert!(call_edit(&args, src, method, false, &add, 3).unwrap_err().contains("1 arguments"));
        assert!(call_edit(&args, src, method, false, &Change::Remove { name: "n" }, 1).is_err());
        assert!(call_edit(&args, src, method, false, &add, 1).is_ok());
    }
}
