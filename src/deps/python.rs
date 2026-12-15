//! Python imports, read with tree-sitter. A relative import (`from . import x`, `from ..a
//! import b`) starts at the file's package. An absolute one is looked up under the folders
//! Python would find it in: the project folder, its `src` folder, the folder above the file's
//! top package and the file's own folder; `name.py` or `name/__init__.py`. What no project file
//! answers is a package outside the project, named by its first part.

use std::path::{Path, PathBuf};

use super::Import;
use crate::syntax::Language;

/// One import statement.
#[derive(Debug, PartialEq)]
enum Statement {
    /// `import a.b.c`
    Import(Vec<String>),
    /// `from <dots><module> import <names>`; `names` is empty for `*`.
    From { dots: usize, module: Vec<String>, names: Vec<String> },
}

fn dotted(node: tree_sitter::Node, src: &[u8]) -> Vec<String> {
    let text = node.utf8_text(src).unwrap_or("");
    text.split('.').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

/// The name an import clause brings in (`a.b` of `a.b as c`).
fn target(node: tree_sitter::Node, src: &[u8]) -> Vec<String> {
    match node.kind() {
        "aliased_import" => node.child_by_field_name("name").map(|n| dotted(n, src)).unwrap_or_default(),
        _ => dotted(node, src),
    }
}

fn statements(text: &str) -> Vec<Statement> {
    let Some(tree) = crate::syntax::parse(Language::Python, text.as_bytes()) else { return Vec::new() };
    let src = text.as_bytes();
    let mut out = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "import_statement" => {
                let mut cursor = node.walk();
                for name in node.children_by_field_name("name", &mut cursor) {
                    out.push(Statement::Import(target(name, src)));
                }
            }
            "import_from_statement" => {
                let Some(module) = node.child_by_field_name("module_name") else { continue };
                let (dots, parts) = if module.kind() == "relative_import" {
                    let text = module.utf8_text(src).unwrap_or("");
                    let dots = text.chars().take_while(|c| *c == '.').count();
                    (dots, text[dots..].split('.').map(str::to_string).filter(|s| !s.is_empty()).collect())
                } else {
                    (0, dotted(module, src))
                };
                let mut cursor = node.walk();
                let names = node.children_by_field_name("name", &mut cursor).map(|n| target(n, src)).filter_map(|p| p.first().cloned()).collect();
                out.push(Statement::From { dots, module: parts, names });
            }
            _ => {
                let mut cursor = node.walk();
                let children: Vec<_> = node.children(&mut cursor).collect();
                stack.extend(children.into_iter().rev());
            }
        }
    }
    out
}

/// The file of module `parts` under `dir`: `a/b.py` or `a/b/__init__.py`.
fn module_file(dir: &Path, parts: &[String]) -> Option<PathBuf> {
    let mut base = dir.to_path_buf();
    base.extend(parts);
    let file = base.with_extension("py");
    if !parts.is_empty() && file.is_file() {
        return Some(file);
    }
    Some(base.join("__init__.py")).filter(|p| p.is_file())
}

pub struct Roots {
    top: PathBuf,
}

impl Roots {
    pub fn new(top: &Path) -> Roots {
        Roots { top: top.to_path_buf() }
    }

    /// Where an absolute import from `file` is looked up.
    fn search(&self, file: &Path) -> Vec<PathBuf> {
        let mut package = file.parent().map(Path::to_path_buf).unwrap_or_default();
        while package.join("__init__.py").is_file() {
            match package.parent() {
                Some(p) => package = p.to_path_buf(),
                None => break,
            }
        }
        let mut roots = vec![package, self.top.clone(), self.top.join("src"), file.parent().map(Path::to_path_buf).unwrap_or_default()];
        roots.retain(|r| r.is_dir());
        let mut seen = Vec::new();
        roots.retain(|r| {
            let new = !seen.contains(r);
            seen.push(r.clone());
            new
        });
        roots
    }

    pub fn imports(&mut self, path: &Path, text: &str) -> Vec<Import> {
        let search = self.search(path);
        let mut out = Vec::new();
        for statement in statements(text) {
            match statement {
                Statement::Import(parts) => out.extend(absolute(&search, &parts, &[])),
                Statement::From { dots: 0, module, names } => out.extend(absolute(&search, &module, &names)),
                Statement::From { dots, module, names } => {
                    let mut dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
                    for _ in 1..dots {
                        dir = dir.parent().map(Path::to_path_buf).unwrap_or(dir);
                    }
                    out.extend(from_module(&dir, &module, &names).into_iter().map(Import::File));
                }
            }
        }
        out
    }
}

/// `from <module> import <names>` found under `dir`: each name that is a submodule, else the
/// module itself (its `__init__.py` or file).
fn from_module(dir: &Path, module: &[String], names: &[String]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut plain = names.is_empty();
    for name in names {
        let mut parts = module.to_vec();
        parts.push(name.clone());
        match module_file(dir, &parts) {
            Some(f) => out.push(f),
            None => plain = true,
        }
    }
    if plain {
        out.extend(module_file(dir, module));
    }
    out
}

/// An absolute import: the deepest part of `parts` some search folder answers with a file, and
/// the `names` of a `from` import that are submodules; else the package outside the project.
fn absolute(search: &[PathBuf], parts: &[String], names: &[String]) -> Vec<Import> {
    if parts.is_empty() {
        return Vec::new();
    }
    for dir in search {
        for k in (1..=parts.len()).rev() {
            if module_file(dir, &parts[..k]).is_some() {
                let found = if k == parts.len() { from_module(dir, parts, names) } else { module_file(dir, &parts[..k]).into_iter().collect() };
                return found.into_iter().map(Import::File).collect();
            }
        }
    }
    // A folder of that name with no file in it is a project namespace, not a package.
    if search.iter().any(|d| d.join(&parts[0]).is_dir()) {
        return Vec::new();
    }
    vec![Import::External(parts[0].clone())]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statement_forms() {
        let text = "import os, a.b as c\nfrom . import x\nfrom ..p.q import (r, s as t)\nfrom m import *\ndef f():\n    import late\n";
        assert_eq!(
            statements(text),
            [
                Statement::Import(vec!["os".into()]),
                Statement::Import(vec!["a".into(), "b".into()]),
                Statement::From { dots: 1, module: vec![], names: vec!["x".into()] },
                Statement::From { dots: 2, module: vec!["p".into(), "q".into()], names: vec!["r".into(), "s".into()] },
                Statement::From { dots: 0, module: vec!["m".into()], names: vec![] },
                Statement::Import(vec!["late".into()]),
            ]
        );
    }
}
