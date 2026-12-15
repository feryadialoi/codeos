//! File dependencies for agents (specs/file-deps.md): `codeos deps <file>` and the MCP tool
//! `deps` list the project files a file imports, the packages outside the project it uses,
//! and the project files that import it.
//!
//! It reads source text only (tree-sitter for Rust, Go and Python, the shared resolver in
//! `js` for TypeScript and JavaScript), so no language server or daemon is involved. Each
//! language module turns one file's text into `Import`s; imported by is found by reading every
//! file of the same language under the project and keeping those whose imports include the file.

mod go;
pub mod js;
mod python;
mod rust;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::cli::{full_path, project_root};
use crate::query::Output;

pub const USAGE: &str = "\
Usage: codeos deps <file> [--json]

The project files <file> imports, the packages outside the project it uses, and the project
files that import it. Rust (mod declarations and use paths), Go (imports inside the module in
go.mod; a package's files), TypeScript and JavaScript (relative imports, tsconfig paths) and
Python (relative and package imports). Reads the source only, so it answers at once.
Paths are relative to the project folder.
Exit code 0 when answered, 1 on an error, 2 for bad usage.";

/// What a file imports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Import {
    /// A file of the project (a full path).
    File(PathBuf),
    /// A package outside the project, by name.
    External(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Lang {
    Rust,
    Go,
    Js,
    Python,
}

impl Lang {
    fn of(path: &Path) -> Option<Lang> {
        if js::is_js(path) {
            return Some(Lang::Js);
        }
        match path.extension().and_then(|e| e.to_str())? {
            "rs" => Some(Lang::Rust),
            "go" => Some(Lang::Go),
            "py" => Some(Lang::Python),
            _ => None,
        }
    }
}

/// The answer for one file; paths relative to the project folder, sorted, no repeats.
#[derive(Debug, Default, PartialEq)]
pub struct Deps {
    pub imports: Vec<String>,
    pub external: Vec<String>,
    pub imported_by: Vec<String>,
}

/// Reads imports file by file, keeping what each language needs between files.
struct Reader {
    rust: rust::Crates,
    go: go::Modules,
    python: python::Roots,
    js_roots: std::collections::HashMap<PathBuf, Vec<(String, Vec<String>)>>,
}

impl Reader {
    fn new(top: &Path) -> Reader {
        Reader { rust: rust::Crates::default(), go: go::Modules::default(), python: python::Roots::new(top), js_roots: Default::default() }
    }

    fn imports(&mut self, lang: Lang, path: &Path, text: &str) -> Vec<Import> {
        match lang {
            Lang::Rust => self.rust.imports(path, text),
            Lang::Go => self.go.imports(path, text),
            Lang::Python => self.python.imports(path, text),
            Lang::Js => {
                let root = project_root(path);
                let aliases = self.js_roots.entry(root.clone()).or_insert_with(|| js::aliases(&root));
                js::imports(&root, path, text, aliases)
            }
        }
    }
}

/// The project files of `lang` under `top`, without git-ignored folders.
fn sources(top: &Path, lang: Lang) -> Vec<PathBuf> {
    ignore::WalkBuilder::new(top)
        .require_git(false)
        .filter_entry(|e| !matches!(e.file_name().to_str(), Some("node_modules" | ".git")))
        .build()
        .flatten()
        .map(|e| e.into_path())
        .filter(|p| p.is_file() && Lang::of(p) == Some(lang))
        .collect()
}

/// The dependencies of `path` (a full path) in the project at `top`.
pub fn of(top: &Path, path: &Path) -> Result<Deps, String> {
    let lang = Lang::of(path).ok_or("deps reads Rust, Go, TypeScript, JavaScript and Python files")?;
    let shown = |p: &Path| p.strip_prefix(top).unwrap_or(p).to_string_lossy().replace('\\', "/");
    let mut reader = Reader::new(top);
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut imports = BTreeSet::new();
    let mut external = BTreeSet::new();
    for import in reader.imports(lang, path, &text) {
        match import {
            Import::File(f) if f != path => imports.insert(shown(&f)),
            Import::File(_) => false,
            Import::External(name) => external.insert(name),
        };
    }
    let mut imported_by = BTreeSet::new();
    for other in sources(top, lang) {
        if other == path {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&other) else { continue };
        if reader.imports(lang, &other, &text).iter().any(|i| matches!(i, Import::File(f) if f == path)) {
            imported_by.insert(shown(&other));
        }
    }
    Ok(Deps { imports: imports.into_iter().collect(), external: external.into_iter().collect(), imported_by: imported_by.into_iter().collect() })
}

fn section(title: &str, items: &[String]) -> String {
    if items.is_empty() {
        return format!("{title}: none\n");
    }
    let mut out = format!("{title} ({})\n", items.len());
    for item in items {
        out.push_str(&format!("  {item}\n"));
    }
    out
}

/// The answer to `codeos deps <file>`.
pub fn query(file: &str) -> Result<Output, String> {
    let path = full_path(file)?;
    if !path.is_file() {
        return Err(format!("{file}: not a file"));
    }
    if Lang::of(&path).is_none() {
        return Err(format!("{file}: deps reads Rust, Go, TypeScript, JavaScript and Python files"));
    }
    let top = std::fs::canonicalize(project_root(&path)).map_err(|e| e.to_string())?;
    if !path.starts_with(&top) {
        return Err(format!("{file}: not inside a project (no Cargo.toml, go.mod, package.json, pyproject.toml or .git above it)"));
    }
    let d = of(&top, &path)?;
    let shown = path.strip_prefix(&top).unwrap_or(&path).to_string_lossy().replace('\\', "/");
    let text = format!("{}{}{}", section("imports", &d.imports), section("external", &d.external), section("imported by", &d.imported_by));
    Ok(Output { text, json: json!({ "file": shown, "imports": d.imports, "external": d.external, "imported_by": d.imported_by }) })
}

pub fn cli(args: &[String]) -> i32 {
    let mut as_json = false;
    let mut positional = Vec::new();
    for a in args {
        match a.as_str() {
            "--json" => as_json = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                return 0;
            }
            s if s.starts_with('-') => {
                eprintln!("codeos deps: unknown option {s}\n\n{USAGE}");
                return 2;
            }
            _ => positional.push(a.clone()),
        }
    }
    let [file] = positional.as_slice() else {
        eprintln!("{USAGE}");
        return 2;
    };
    crate::query::print("deps", as_json, query(file))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project in a temporary folder (its full path), from (path, text) pairs.
    fn project(files: &[(&str, &str)]) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("codeos-deps-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        for (name, text) in files {
            let p = dir.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        std::fs::canonicalize(dir).unwrap()
    }

    fn deps(top: &Path, file: &str) -> Deps {
        of(top, &top.join(file)).unwrap()
    }

    #[test]
    // spec: file-deps.AC-001
    // spec: file-deps.AC-002
    // spec: file-deps.AC-006
    fn typescript_imports_resolve_to_files_and_packages() {
        let top = project(&[
            ("package.json", "{}"),
            ("tsconfig.json", "{ \"compilerOptions\": { \"paths\": { \"@/*\": [\"./src/*\"] } } }"),
            ("src/a.ts", "import { b } from \"./b\";\nimport \"./c.js\";\nimport d from \"./dir\";\nimport z from \"@/lib/z\";\nimport f from \"lodash/fp\";\nconst p = require(\"@scope/pkg/deep\");\n"),
            ("src/b.ts", ""),
            ("src/c.ts", ""),
            ("src/dir/index.ts", ""),
            ("src/lib/z.ts", ""),
            ("src/main.ts", "export * from \"./a\";"),
            ("src/lonely.ts", "export const x = 1;"),
        ]);
        let d = deps(&top, "src/a.ts");
        assert_eq!(d.imports, ["src/b.ts", "src/c.ts", "src/dir/index.ts", "src/lib/z.ts"]);
        assert_eq!(d.external, ["@scope/pkg", "lodash"]);
        assert_eq!(d.imported_by, ["src/main.ts"]);
        let json = query(top.join("src/a.ts").to_str().unwrap()).unwrap().json;
        assert_eq!(json["imports"], json!(["src/b.ts", "src/c.ts", "src/dir/index.ts", "src/lib/z.ts"]));
        assert_eq!(json["imported_by"], json!(["src/main.ts"]));
        assert_eq!(json["file"], "src/a.ts");

        let lonely = query(top.join("src/lonely.ts").to_str().unwrap()).unwrap();
        assert_eq!(lonely.text, "imports: none\nexternal: none\nimported by: none\n");
        let text = query(top.join("src/a.ts").to_str().unwrap()).unwrap().text;
        assert!(text.starts_with("imports (4)\n  src/b.ts\n"), "{text}");
        assert!(text.ends_with("imported by (1)\n  src/main.ts\n"), "{text}");
    }

    #[test]
    // spec: file-deps.AC-003
    // spec: file-deps.AC-004
    fn rust_mod_declarations_and_use_paths_resolve_to_files() {
        let top = project(&[
            ("Cargo.toml", "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = \"1\"\n"),
            ("src/main.rs", "mod b;\nmod d;\nmod e;\nmod f;\nmod h;\nuse h::i::Z;\nuse Color::*;\nfn main() {}\n"),
            ("src/b/mod.rs", "mod c;\nuse super::d::Thing;\nuse crate::{e, f::g};\nuse serde::Serialize;\nuse std::fmt;\nfn z() -> crate::h::i::Z { crate::h::i::Z }\n"),
            ("src/b/c.rs", "use super::Thing2;\n"),
            ("src/d.rs", "pub struct Thing;\n"),
            ("src/e.rs", ""),
            ("src/f/mod.rs", "pub mod g;\n"),
            ("src/f/g.rs", ""),
            ("src/h.rs", "pub mod i;\n"),
            ("src/h/i.rs", "pub struct Z;\n"),
        ]);
        let b = deps(&top, "src/b/mod.rs");
        // src/h/i.rs is only named in code, `crate::h::i::Z`, with no `use`.
        assert_eq!(b.imports, ["src/b/c.rs", "src/d.rs", "src/e.rs", "src/f/g.rs", "src/h/i.rs"]);
        assert_eq!(b.external, ["serde", "std"]);
        assert_eq!(b.imported_by, ["src/b/c.rs", "src/main.rs"]);
        let main = deps(&top, "src/main.rs");
        assert_eq!(main.imports, ["src/b/mod.rs", "src/d.rs", "src/e.rs", "src/f/mod.rs", "src/h.rs", "src/h/i.rs"]);
        assert!(main.external.is_empty(), "{:?}", main.external);
        assert_eq!(deps(&top, "src/d.rs").imported_by, ["src/b/mod.rs", "src/main.rs"]);
        assert_eq!(deps(&top, "src/h/i.rs").imported_by, ["src/b/mod.rs", "src/h.rs", "src/main.rs"]);
        assert_eq!(deps(&top, "src/f/g.rs").imported_by, ["src/b/mod.rs", "src/f/mod.rs"]);
        // A module declared `mod x;` in a file that is not mod.rs lives in a folder named for it.
        assert_eq!(deps(&top, "src/h.rs").imports, ["src/h/i.rs"]);
    }

    #[test]
    // spec: file-deps.AC-003
    fn rust_path_attributes_and_stray_files() {
        let top = project(&[
            ("Cargo.toml", "[package]\nname = \"demo-app\"\nversion = \"0.1.0\"\n"),
            ("src/lib.rs", "#[path = \"other/place.rs\"]\nmod moved;\nmod inline { pub mod deep; }\n"),
            ("src/other/place.rs", ""),
            ("src/inline/deep.rs", "use crate::moved::X;\n"),
            ("tests/t.rs", "use demo_app::moved::X;\nuse demo_app::inline::deep::Y;\n"),
        ]);
        assert_eq!(deps(&top, "src/lib.rs").imports, ["src/inline/deep.rs", "src/other/place.rs"]);
        assert_eq!(deps(&top, "src/inline/deep.rs").imports, ["src/other/place.rs"]);
        // An integration test uses the library by its crate name.
        assert_eq!(deps(&top, "tests/t.rs").imports, ["src/inline/deep.rs", "src/other/place.rs"]);
        assert_eq!(deps(&top, "src/other/place.rs").imported_by, ["src/inline/deep.rs", "src/lib.rs", "tests/t.rs"]);
    }

    #[test]
    // spec: file-deps.AC-005
    fn go_imports_inside_the_module_resolve_to_the_package_files() {
        let top = project(&[
            ("go.mod", "module example.com/app\n\ngo 1.22\n"),
            ("a/a.go", "package a\n\nfunc A() {}\n"),
            ("a/extra.go", "package a\n"),
            ("a/a_test.go", "package a\n"),
            ("b/b.go", "package b\n\nimport (\n\t\"fmt\"\n\t\"example.com/app/a\"\n\tx \"github.com/x/y\"\n)\n"),
            ("b/b_test.go", "package b\n\nimport \"example.com/app/a\"\n"),
            ("c/c.go", "package c\n\nimport \"example.com/app/b\"\n"),
        ]);
        let b = deps(&top, "b/b.go");
        assert_eq!(b.imports, ["a/a.go", "a/extra.go"]);
        assert_eq!(b.external, ["fmt", "github.com/x/y"]);
        assert_eq!(b.imported_by, ["c/c.go"]);
        assert_eq!(deps(&top, "a/a.go").imported_by, ["b/b.go", "b/b_test.go"]);
        assert_eq!(deps(&top, "a/extra.go").imported_by, ["b/b.go", "b/b_test.go"]);
        assert!(deps(&top, "a/a.go").imports.is_empty());
    }

    #[test]
    // spec: file-deps.AC-007
    fn python_relative_and_package_imports_resolve_to_files() {
        let top = project(&[
            ("pyproject.toml", "[project]\nname = \"app\"\n"),
            ("app/__init__.py", ""),
            ("app/util.py", ""),
            ("app/models.py", ""),
            ("app/core/__init__.py", ""),
            ("app/core/db.py", "from ..util import helper\nfrom .. import models\n"),
            ("app/main.py", "from .util import f\nfrom . import models\nimport app.core.db\nimport os\nimport requests.adapters\n"),
        ]);
        let main = deps(&top, "app/main.py");
        assert_eq!(main.imports, ["app/core/db.py", "app/models.py", "app/util.py"]);
        assert_eq!(main.external, ["os", "requests"]);
        assert_eq!(deps(&top, "app/util.py").imported_by, ["app/core/db.py", "app/main.py"]);
        assert_eq!(deps(&top, "app/models.py").imported_by, ["app/core/db.py", "app/main.py"]);
        assert_eq!(deps(&top, "app/core/db.py").imports, ["app/models.py", "app/util.py"]);
    }

    #[test]
    // spec: file-deps.AC-008
    fn unsupported_files_fail_and_ignored_folders_are_not_searched() {
        let top = project(&[
            ("package.json", "{}"),
            (".gitignore", "build/\n"),
            ("a.ts", ""),
            ("build/gen.ts", "import \"../a\";"),
            ("node_modules/pkg/x.ts", "import \"../../a\";"),
            ("src/real.ts", "import \"../a\";"),
            ("README.md", "# hi"),
        ]);
        assert_eq!(deps(&top, "a.ts").imported_by, ["src/real.ts"]);
        let err = query(top.join("README.md").to_str().unwrap()).err().unwrap();
        assert!(err.contains("Rust, Go, TypeScript, JavaScript and Python"), "{err}");
        assert!(query(top.join("missing.ts").to_str().unwrap()).is_err());
    }

    #[test]
    // spec: file-deps.AC-011
    fn related_uses_the_shared_resolver() {
        let related = include_str!("related.rs");
        assert!(related.contains("crate::deps::js"));
        assert!(!related.contains("fn resolve(") && !related.contains("fn specifiers(") && !related.contains("fn aliases("));
    }

    #[test]
    // spec: file-deps.AC-012
    fn the_docs_list_the_command_and_the_tool() {
        for (name, text) in [
            ("docs/agents.md", include_str!("../docs/agents.md")),
            ("docs/tutorial/11-ai-agent-cli-and-mcp.md", include_str!("../docs/tutorial/11-ai-agent-cli-and-mcp.md")),
            ("README.md", include_str!("../README.md")),
            ("skills/codeos-code-intel/SKILL.md", include_str!("../skills/codeos-code-intel/SKILL.md")),
        ] {
            assert!(text.contains("codeos deps"), "{name} does not list codeos deps");
        }
        for (name, text) in [("tutorial", include_str!("../docs/tutorial/11-ai-agent-cli-and-mcp.md")), ("skill", include_str!("../skills/codeos-code-intel/SKILL.md")), ("agents", include_str!("../docs/agents.md"))] {
            assert!(text.contains("`deps`"), "{name} does not list the tool deps");
        }
    }
}
