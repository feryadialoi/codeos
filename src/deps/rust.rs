//! Rust imports, read with tree-sitter and resolved the way rustc finds modules. A crate's
//! module tree is built from its root files (lib.rs, main.rs, bin, tests, examples, benches)
//! by following `mod name;` declarations to `name.rs` or `name/mod.rs` (or a `#[path]`). A
//! `use` path starting with `crate`, `self`, `super`, the crate's own name or a child module
//! of the current module is walked down that tree to the file of the deepest module in it, so
//! a path to a type or function lands in the file of the module that holds it. A first part
//! naming a Cargo.toml dependency, or `std`, `core`, `alloc`, is a package outside the project;
//! any other first part (an enum in scope, say) is no import.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::Import;
use crate::syntax::Language;

/// Crates the compiler ships with: external, though no Cargo.toml names them.
const BUILTIN: [&str; 5] = ["std", "core", "alloc", "proc_macro", "test"];

/// A `mod` item: `mod a;` (a file) or `mod a { ... }` (inline, `body`).
#[derive(Debug)]
struct ModDecl {
    name: String,
    /// The inline modules it is written in.
    inline: Vec<String>,
    body: bool,
    path_attr: Option<String>,
}

/// A `use` path, flattened from `use a::{b, c::d}` into `a::b` and `a::c::d`.
#[derive(Debug, PartialEq)]
struct Use {
    inline: Vec<String>,
    path: Vec<String>,
}

#[derive(Debug, Default)]
struct Info {
    mods: Vec<ModDecl>,
    uses: Vec<Use>,
}

fn split(path: &str) -> Vec<String> {
    path.split("::").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

/// The paths a `use` argument names, each with `prefix` in front.
fn flatten(node: tree_sitter::Node, src: &[u8], prefix: &[String], out: &mut Vec<Vec<String>>) {
    let text = node.utf8_text(src).unwrap_or("");
    let with = |tail: Vec<String>| prefix.iter().cloned().chain(tail).collect::<Vec<_>>();
    match node.kind() {
        "scoped_identifier" | "identifier" | "crate" | "self" | "super" => out.push(with(split(text))),
        "use_as_clause" => {
            if let Some(path) = node.child_by_field_name("path") {
                flatten(path, src, prefix, out);
            }
        }
        "use_wildcard" => out.push(with(split(text.trim_end_matches('*')))),
        "scoped_use_list" => {
            let head = with(node.child_by_field_name("path").map(|p| split(p.utf8_text(src).unwrap_or(""))).unwrap_or_default());
            if let Some(list) = node.child_by_field_name("list") {
                flatten(list, src, &head, out);
            }
        }
        "use_list" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                flatten(child, src, prefix, out);
            }
        }
        _ => {}
    }
}

/// The `#[path = "x.rs"]` on a `mod` item.
fn path_attr(node: tree_sitter::Node, src: &[u8]) -> Option<String> {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r#"path\s*=\s*"([^"]+)""#).unwrap());
    let re = &*RE;
    let mut at = node.prev_sibling();
    while let Some(n) = at {
        match n.kind() {
            "attribute_item" => {
                if let Some(c) = re.captures(n.utf8_text(src).unwrap_or("")) {
                    return Some(c[1].to_string());
                }
            }
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        at = n.prev_sibling();
    }
    None
}

fn collect(node: tree_sitter::Node, src: &[u8], inline: &mut Vec<String>, info: &mut Info) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "mod_item" => {
                let Some(name) = child.child_by_field_name("name").and_then(|n| n.utf8_text(src).ok()) else { continue };
                let body = child.child_by_field_name("body");
                info.mods.push(ModDecl { name: name.to_string(), inline: inline.clone(), body: body.is_some(), path_attr: path_attr(child, src) });
                if let Some(body) = body {
                    inline.push(name.to_string());
                    collect(body, src, inline, info);
                    inline.pop();
                }
            }
            "use_declaration" => {
                let mut paths = Vec::new();
                if let Some(arg) = child.child_by_field_name("argument") {
                    flatten(arg, src, &[], &mut paths);
                }
                info.uses.extend(paths.into_iter().map(|path| Use { inline: inline.clone(), path }));
            }
            // A path written out in code, `crate::calls::query(..)` or `super::Kind`, depends on
            // the module as much as a `use` of it does.
            "scoped_identifier" | "scoped_type_identifier" => {
                let text = child.utf8_text(src).unwrap_or("");
                if ["crate::", "self::", "super::"].iter().any(|p| text.starts_with(p)) {
                    info.uses.push(Use { inline: inline.clone(), path: split(text) });
                } else {
                    collect(child, src, inline, info);
                }
            }
            "extern_crate_declaration" => {
                if let Some(name) = child.child_by_field_name("name").and_then(|n| n.utf8_text(src).ok()) {
                    info.uses.push(Use { inline: inline.clone(), path: vec![name.to_string()] });
                }
            }
            _ => collect(child, src, inline, info),
        }
    }
}

fn parse(text: &str) -> Info {
    let mut info = Info::default();
    if let Some(tree) = crate::syntax::parse(Language::Rust, text.as_bytes()) {
        collect(tree.root_node(), text.as_bytes(), &mut Vec::new(), &mut info);
    }
    info
}

type Infos = HashMap<PathBuf, Rc<Info>>;

fn info_of(infos: &mut Infos, file: &Path) -> Rc<Info> {
    infos.entry(file.to_path_buf()).or_insert_with(|| Rc::new(std::fs::read_to_string(file).map(|t| parse(&t)).unwrap_or_default())).clone()
}

/// The modules of one crate target, from its root file: module path → the file holding it,
/// and the other way round.
#[derive(Debug, Default)]
struct Tree {
    modules: HashMap<Vec<String>, PathBuf>,
    files: HashMap<PathBuf, Vec<String>>,
}

fn build(infos: &mut Infos, root: &Path) -> Tree {
    let mut tree = Tree::default();
    visit(infos, &mut tree, root, Vec::new(), root.parent().map(Path::to_path_buf).unwrap_or_default());
    tree
}

/// Adds `file` as module `modpath`, whose `mod x;` children are looked up under `kids`.
fn visit(infos: &mut Infos, tree: &mut Tree, file: &Path, modpath: Vec<String>, kids: PathBuf) {
    if tree.files.contains_key(file) {
        return;
    }
    tree.files.insert(file.to_path_buf(), modpath.clone());
    tree.modules.entry(modpath.clone()).or_insert_with(|| file.to_path_buf());
    let info = info_of(infos, file);
    for decl in &info.mods {
        let mut mp = modpath.clone();
        mp.extend(decl.inline.iter().cloned());
        mp.push(decl.name.clone());
        if decl.body {
            tree.modules.entry(mp).or_insert_with(|| file.to_path_buf());
            continue;
        }
        let found = match &decl.path_attr {
            Some(p) => {
                let f = super::js::normalize(&file.parent().unwrap_or(Path::new("")).join(p));
                f.is_file().then(|| (f.clone(), f.parent().map(Path::to_path_buf).unwrap_or_default()))
            }
            None => {
                let mut dir = kids.clone();
                dir.extend(&decl.inline);
                let plain = dir.join(format!("{}.rs", decl.name));
                let nested = dir.join(&decl.name).join("mod.rs");
                if plain.is_file() {
                    Some((plain, dir.join(&decl.name)))
                } else {
                    nested.is_file().then(|| (nested, dir.join(&decl.name)))
                }
            }
        };
        if let Some((child, child_kids)) = found {
            visit(infos, tree, &child, mp, child_kids);
        }
    }
}

/// One Cargo package: what its code may call itself and the packages it depends on.
#[derive(Default)]
struct Crate {
    name: String,
    deps: HashSet<String>,
    /// The tree of the library target, if it has one (an index into `trees`).
    lib: Option<usize>,
    trees: Vec<Tree>,
}

fn rs_files(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    out.sort();
    out.into_iter()
        .filter_map(|p| if p.is_file() && p.extension().is_some_and(|e| e == "rs") { Some(p) } else { Some(p.join("main.rs")).filter(|m| m.is_file()) })
        .collect()
}

fn load_crate(infos: &mut Infos, dir: &Path) -> Crate {
    let mut krate = Crate::default();
    let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).ok().and_then(|t| t.parse::<toml::Table>().ok()).unwrap_or_default();
    let ident = |s: &str| s.replace('-', "_");
    let package = manifest.get("package").and_then(|p| p.get("name")).and_then(|n| n.as_str()).unwrap_or("");
    krate.name = ident(manifest.get("lib").and_then(|l| l.get("name")).and_then(|n| n.as_str()).unwrap_or(package));
    let mut tables = vec![manifest.get("dependencies"), manifest.get("dev-dependencies"), manifest.get("build-dependencies")];
    if let Some(targets) = manifest.get("target").and_then(|t| t.as_table()) {
        for t in targets.values() {
            tables.extend([t.get("dependencies"), t.get("dev-dependencies"), t.get("build-dependencies")]);
        }
    }
    for table in tables.into_iter().flatten().filter_map(|t| t.as_table()) {
        krate.deps.extend(table.keys().map(|k| ident(k)));
    }
    let lib = manifest.get("lib").and_then(|l| l.get("path")).and_then(|p| p.as_str()).map(|p| dir.join(p)).unwrap_or_else(|| dir.join("src/lib.rs"));
    let mut roots: Vec<PathBuf> = Vec::new();
    if lib.is_file() {
        krate.lib = Some(0);
        roots.push(lib);
    }
    roots.push(dir.join("src/main.rs"));
    roots.push(dir.join("build.rs"));
    for sub in ["src/bin", "tests", "examples", "benches"] {
        roots.extend(rs_files(&dir.join(sub)));
    }
    for root in roots.into_iter().filter(|r| r.is_file()) {
        let tree = build(infos, &root);
        krate.trees.push(tree);
    }
    krate
}

/// Cargo packages by folder, and every file read so far.
#[derive(Default)]
pub struct Crates {
    crates: HashMap<PathBuf, Crate>,
    infos: Infos,
    dir_of: HashMap<PathBuf, PathBuf>,
}

impl Crates {
    /// The folder of the Cargo.toml above `file`; empty when there is none.
    fn crate_dir(&mut self, file: &Path) -> PathBuf {
        let start = file.parent().unwrap_or(Path::new("")).to_path_buf();
        if let Some(found) = self.dir_of.get(&start) {
            return found.clone();
        }
        let found = start.ancestors().find(|d| d.join("Cargo.toml").is_file()).map(Path::to_path_buf).unwrap_or_default();
        self.dir_of.insert(start, found.clone());
        found
    }

    pub fn imports(&mut self, path: &Path, text: &str) -> Vec<Import> {
        self.infos.entry(path.to_path_buf()).or_insert_with(|| Rc::new(parse(text)));
        let dir = self.crate_dir(path);
        if !self.crates.contains_key(&dir) {
            let krate = load_crate(&mut self.infos, &dir);
            self.crates.insert(dir.clone(), krate);
        }
        let krate = self.crates.get_mut(&dir).unwrap();
        // A file no root reaches (a stray module, a script) is its own root.
        if !krate.trees.iter().any(|t| t.files.contains_key(path)) {
            krate.trees.push(build(&mut self.infos, path));
        }
        let krate = &*krate;
        let info = info_of(&mut self.infos, path);
        let mut out = Vec::new();
        for tree in krate.trees.iter().filter(|t| t.files.contains_key(path)) {
            let here = &tree.files[path];
            for decl in info.mods.iter().filter(|d| !d.body) {
                let mut mp = here.clone();
                mp.extend(decl.inline.iter().cloned());
                mp.push(decl.name.clone());
                if let Some(file) = tree.modules.get(&mp).filter(|f| f.as_path() != path) {
                    out.push(Import::File(file.clone()));
                }
            }
            for u in &info.uses {
                let mut base = here.clone();
                base.extend(u.inline.iter().cloned());
                out.extend(resolve(krate, tree, &base, &u.path));
            }
        }
        out
    }
}

/// What the `use` path `segs`, written in module `base` of `tree`, imports.
fn resolve(krate: &Crate, tree: &Tree, base: &[String], segs: &[String]) -> Option<Import> {
    let first = segs.first()?.as_str();
    let (tree, mut at, rest): (&Tree, Vec<String>, &[String]) = match first {
        "crate" => (tree, Vec::new(), &segs[1..]),
        "self" => (tree, base.to_vec(), &segs[1..]),
        "super" => {
            let mut up = base.to_vec();
            let mut i = 0;
            while segs.get(i).is_some_and(|s| s == "super") {
                up.pop();
                i += 1;
            }
            (tree, up, &segs[i..])
        }
        _ => {
            let mut child = base.to_vec();
            child.push(first.to_string());
            if tree.modules.contains_key(&child) {
                (tree, base.to_vec(), segs)
            } else if first == krate.name && krate.lib.is_some() {
                (&krate.trees[krate.lib?], Vec::new(), &segs[1..])
            } else if krate.deps.contains(first) || BUILTIN.contains(&first) {
                return Some(Import::External(first.to_string()));
            } else {
                return None;
            }
        }
    };
    for seg in rest {
        at.push(seg.clone());
        if !tree.modules.contains_key(&at) {
            at.pop();
            break;
        }
    }
    tree.modules.get(&at).map(|f| Import::File(f.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uses(text: &str) -> Vec<String> {
        parse(text).uses.into_iter().map(|u| u.path.join("::")).collect()
    }

    #[test]
    fn use_trees_are_flattened() {
        let text = "use crate::{a, b::c, d::{self, e as f}};\nuse super::g::*;\nuse std::fmt;\nextern crate serde;\nmod m { use self::h; }\n";
        assert_eq!(uses(text), ["crate::a", "crate::b::c", "crate::d::self", "crate::d::e", "super::g", "std::fmt", "serde", "self::h"]);
        assert_eq!(parse(text).uses.last().unwrap().inline, ["m"]);
    }

    #[test]
    fn mod_declarations_and_path_attributes() {
        let info = parse("mod a;\n#[path = \"x/y.rs\"]\nmod b;\nmod c { mod d; }\n");
        let names: Vec<(&str, bool, Option<&str>, Vec<&str>)> = info.mods.iter().map(|m| (m.name.as_str(), m.body, m.path_attr.as_deref(), m.inline.iter().map(String::as_str).collect())).collect();
        assert_eq!(names, [("a", false, None, vec![]), ("b", false, Some("x/y.rs"), vec![]), ("c", true, None, vec![]), ("d", false, None, vec!["c"])]);
    }
}
