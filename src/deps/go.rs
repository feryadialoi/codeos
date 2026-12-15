//! Go imports: the import paths of a file, read with tree-sitter. A path inside the module
//! named in the nearest go.mod is the package in that folder, and means every `.go` file of it
//! (tests excluded: they are not part of what an importer sees); any other path is a package
//! outside the project (the standard library included).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::Import;
use crate::syntax::Language;

/// The import paths in a Go source.
pub fn import_paths(text: &str) -> Vec<String> {
    let Some(tree) = crate::syntax::parse(Language::Go, text.as_bytes()) else { return Vec::new() };
    let mut out = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if node.kind() == "import_spec" {
            if let Some(path) = node.child_by_field_name("path").and_then(|p| p.utf8_text(text.as_bytes()).ok()) {
                out.push(path.trim_matches(|c| c == '"' || c == '`').to_string());
            }
        } else if matches!(node.kind(), "source_file" | "import_declaration" | "import_spec_list") {
            let mut cursor = node.walk();
            let children: Vec<_> = node.children(&mut cursor).collect();
            stack.extend(children.into_iter().rev());
        }
    }
    out
}

/// The module a folder belongs to: its go.mod folder and the module path.
#[derive(Default)]
pub struct Modules {
    by_dir: HashMap<PathBuf, Option<(PathBuf, String)>>,
    packages: HashMap<PathBuf, Vec<PathBuf>>,
}

impl Modules {
    fn module_of(&mut self, dir: &Path) -> Option<(PathBuf, String)> {
        if let Some(found) = self.by_dir.get(dir) {
            return found.clone();
        }
        let found = match std::fs::read_to_string(dir.join("go.mod")) {
            Ok(text) => text
                .lines()
                .find_map(|l| l.trim().strip_prefix("module"))
                .map(|m| m.trim().trim_matches('"').to_string())
                .filter(|m| !m.is_empty())
                .map(|m| (dir.to_path_buf(), m)),
            Err(_) => dir.parent().and_then(|p| self.module_of(p)),
        };
        self.by_dir.insert(dir.to_path_buf(), found.clone());
        found
    }

    /// The non-test `.go` files in `dir`, sorted.
    fn package(&mut self, dir: &Path) -> Vec<PathBuf> {
        self.packages
            .entry(dir.to_path_buf())
            .or_insert_with(|| {
                let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "go") && !p.to_string_lossy().ends_with("_test.go"))
                    .collect();
                files.sort();
                files
            })
            .clone()
    }

    pub fn imports(&mut self, path: &Path, text: &str) -> Vec<Import> {
        let module = path.parent().and_then(|d| self.module_of(d));
        let mut out = Vec::new();
        for spec in import_paths(text) {
            let inside = module.as_ref().and_then(|(root, name)| {
                let rest = spec.strip_prefix(name.as_str())?;
                (rest.is_empty() || rest.starts_with('/')).then(|| root.join(rest.trim_start_matches('/')))
            });
            match inside {
                Some(dir) => {
                    let files = self.package(&dir);
                    // A folder with no Go files (generated code, not built yet) names nothing.
                    out.extend(files.into_iter().map(Import::File));
                }
                None => out.push(Import::External(spec)),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_forms() {
        let text = "package a\n\nimport \"fmt\"\nimport x \"github.com/x/y\"\nimport (\n\t\"os\"\n\t_ \"embed\"\n\t. \"strings\"\n)\n\nfunc f() { _ = \"import \\\"no\\\"\" }\n";
        assert_eq!(import_paths(text), ["fmt", "github.com/x/y", "os", "embed", "strings"]);
    }
}
