//! The tests related to changed JavaScript/TypeScript source files: the test files that import
//! a changed file, directly or through one other source file. `codeos verify --related` runs
//! them, so the callers of a changed function are tested and not only listed.
//!
//! Imports are read from the text (import/export ... from, import(), require()), and resolved
//! like the bundlers do: relative to the importer, or through tsconfig.json `paths` aliases
//! (`@/*`, `#/*`), trying the TypeScript extensions and index files. A package import is
//! skipped.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const EXTS: [&str; 8] = ["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// What `--related` adds: test files to run, and the source files they reach the change
/// through (the tests ran them, so their callers count as tested).
#[derive(Debug, Default, PartialEq)]
pub struct Related {
    pub tests: Vec<String>,
    pub reached: Vec<String>,
    /// The changed source files at least one of `tests` reaches.
    pub tested: Vec<String>,
}

fn is_js(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTS.contains(&e))
}

/// `@/*` → `./src/*` and the like, from the tsconfig.json at `root` (comments allowed).
fn aliases(root: &Path) -> Vec<(String, Vec<String>)> {
    let Ok(text) = std::fs::read_to_string(root.join("tsconfig.json")) else { return Vec::new() };
    let Some(at) = text.find("\"paths\"") else { return Vec::new() };
    let rest = &text[at..];
    let Some(open) = rest.find('{') else { return Vec::new() };
    let Some(close) = rest[open..].find('}') else { return Vec::new() };
    let body: &str = &rest[open + 1..open + close];
    let base = regex::Regex::new(r#""baseUrl"\s*:\s*"([^"]+)""#).unwrap().captures(&text).map(|c| c[1].to_string()).unwrap_or_else(|| ".".into());
    let entry = regex::Regex::new(r#""([^"]+)"\s*:\s*\[([^\]]*)\]"#).unwrap();
    let item = regex::Regex::new(r#""([^"]+)""#).unwrap();
    entry
        .captures_iter(body)
        .map(|c| {
            let targets = item.captures_iter(&c[2]).map(|t| format!("{}/{}", base.trim_end_matches('/'), t[1].trim_start_matches("./"))).collect();
            (c[1].to_string(), targets)
        })
        .collect()
}

/// The import specifiers in a JS/TS source.
fn specifiers(text: &str) -> Vec<String> {
    let re = regex::Regex::new(r#"(?:\bfrom\s*|\bimport\s*\(?\s*|\brequire\s*\(\s*)["']([^"'\n]+)["']"#).unwrap();
    re.captures_iter(text).map(|c| c[1].to_string()).collect()
}

/// The file `spec` names, imported from `from` in the project at `root`.
fn resolve(root: &Path, from: &Path, spec: &str, aliases: &[(String, Vec<String>)]) -> Option<PathBuf> {
    let bases: Vec<PathBuf> = if spec.starts_with('.') {
        vec![from.parent()?.join(spec)]
    } else {
        aliases
            .iter()
            .filter_map(|(pattern, targets)| match pattern.strip_suffix('*') {
                Some(prefix) => spec.strip_prefix(prefix).map(|rest| targets.iter().map(|t| root.join(t.replace('*', rest))).collect::<Vec<_>>()),
                None => (pattern == spec).then(|| targets.iter().map(|t| root.join(t)).collect()),
            })
            .flatten()
            .collect()
    };
    for base in bases {
        let base = normalize(&base);
        // TypeScript code imports "./x.js" for x.ts.
        let stem = match base.extension().and_then(|e| e.to_str()) {
            Some("js" | "jsx" | "mjs" | "cjs") => Some(base.with_extension("")),
            _ => None,
        };
        let mut tries = vec![base.clone()];
        for s in stem.iter().chain(std::iter::once(&base)) {
            tries.extend(EXTS.iter().map(|e| PathBuf::from(format!("{}.{e}", s.display()))));
        }
        tries.extend(EXTS.iter().map(|e| base.join(format!("index.{e}"))));
        if let Some(found) = tries.into_iter().find(|p| p.is_file()) {
            return Some(found);
        }
    }
    None
}

/// `a/./b/../c` → `a/c`, without touching the disk.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The tests related to `changed` (paths inside `top`): test files (by `is_test`) importing a
/// changed source file, or importing a source file that imports one. Changed files themselves
/// are left out, since they run anyway.
pub fn find(top: &Path, changed: &[String], is_test: impl Fn(&str) -> bool) -> Related {
    let sources: Vec<&String> = changed.iter().filter(|f| is_js(Path::new(f)) && !is_test(f)).collect();
    if sources.is_empty() {
        return Related::default();
    }
    // Who imports what, over the repository's JS/TS files (.gitignore'd ones, such as
    // node_modules, are not walked).
    let mut importers: HashMap<String, Vec<String>> = HashMap::new();
    let mut roots: HashMap<PathBuf, Vec<(String, Vec<String>)>> = HashMap::new();
    for entry in ignore::WalkBuilder::new(top).build().flatten() {
        let path = entry.path();
        if !path.is_file() || !is_js(path) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        let root = crate::cli::project_root(path);
        let alias = roots.entry(root.clone()).or_insert_with(|| aliases(&root)).clone();
        let from = path.strip_prefix(top).unwrap_or(path).to_string_lossy().replace('\\', "/");
        for spec in specifiers(&text) {
            if let Some(to) = resolve(&root, path, &spec, &alias) {
                let to = to.strip_prefix(top).unwrap_or(&to).to_string_lossy().replace('\\', "/");
                let list = importers.entry(to).or_default();
                if !list.contains(&from) {
                    list.push(from.clone());
                }
            }
        }
    }
    let changed_set: HashSet<&String> = changed.iter().collect();
    let mut tests: Vec<String> = Vec::new();
    let mut reached: Vec<String> = Vec::new();
    let mut tested: Vec<String> = Vec::new();
    let add = |t: &String, tests: &mut Vec<String>| {
        if !changed_set.contains(t) && !tests.contains(t) {
            tests.push(t.clone());
        }
    };
    for source in sources {
        let before = tests.len();
        for user in importers.get(source.as_str()).into_iter().flatten() {
            if is_test(user) {
                add(user, &mut tests);
                // A changed test importing it tests it too.
                if changed_set.contains(user) && !tested.contains(source) {
                    tested.push(source.clone());
                }
                continue;
            }
            // One hop: a test of a file that uses the changed one.
            let through: Vec<&String> = importers.get(user.as_str()).into_iter().flatten().filter(|t| is_test(t)).collect();
            for t in &through {
                add(t, &mut tests);
            }
            if !through.is_empty() && !changed_set.contains(user) && !reached.contains(user) {
                reached.push(user.clone());
            }
            if through.iter().any(|t| changed_set.contains(*t)) && !tested.contains(source) {
                tested.push(source.clone());
            }
        }
        if tests.len() > before && !tested.contains(source) {
            tested.push(source.clone());
        }
    }
    tests.sort();
    reached.sort();
    tested.sort();
    Related { tests, reached, tested }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[(&str, &str)]) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("codeos-related-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        for (name, text) in files {
            let p = dir.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        dir
    }

    #[test]
    fn tests_importing_a_changed_file_directly_or_through_one_file() {
        // praja-ai's shape: tsconfig aliases, .js imports of .ts files, tests in tests/.
        let root = project(&[
            ("package.json", "{}"),
            ("tsconfig.json", "{\n  // comment\n  \"compilerOptions\": { \"paths\": { \"#/*\": [\"./src/*\"], \"@/*\": [\"./src/*\"] } }\n}"),
            ("src/subjek/subjek-service.ts", "export function assertSubjeksExist() {}"),
            ("src/cases/case-service.ts", "import { assertSubjeksExist } from \"#/subjek/subjek-service\";\nexport function createCase() {}"),
            ("src/cases/index.ts", "export * from \"./case-service.js\";"),
            ("src/unrelated.ts", "export const x = 1;"),
            ("tests/integration/subjek.test.ts", "import { assertSubjeksExist } from \"@/subjek/subjek-service\";"),
            ("tests/integration/cases.test.ts", "import { createCase } from \"#/cases/case-service\";"),
            ("tests/unit/other.test.ts", "import { x } from \"../../src/unrelated\";"),
            ("tests/e2e/far.spec.ts", "import { createCase } from \"#/cases\";"),
        ]);
        let is_test = |f: &str| f.contains(".test.") || f.contains(".spec.");
        let r = find(&root, &["src/subjek/subjek-service.ts".into()], is_test);
        // far.spec.ts is two files away (index.ts, then case-service.ts): not run.
        assert_eq!(r.tests, ["tests/integration/cases.test.ts", "tests/integration/subjek.test.ts"]);
        assert_eq!(r.reached, ["src/cases/case-service.ts"]);
        assert_eq!(r.tested, ["src/subjek/subjek-service.ts"]);
        // A changed test file runs anyway; a changed test is not a source to follow.
        let r = find(&root, &["src/subjek/subjek-service.ts".into(), "tests/integration/subjek.test.ts".into()], is_test);
        assert_eq!(r.tests, ["tests/integration/cases.test.ts"]);
        assert_eq!(find(&root, &["README.md".into()], is_test), Related::default());
    }

    #[test]
    fn import_forms() {
        let text = "import a from './a';\nimport { b } from \"./b.js\";\nexport * from './c';\nimport './d';\nconst e = await import('./e');\nconst f = require(\"./f\");\nimport type { G } from \"#/g\";";
        assert_eq!(specifiers(text), ["./a", "./b.js", "./c", "./d", "./e", "./f", "#/g"]);
    }
}
