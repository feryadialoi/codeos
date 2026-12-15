//! TypeScript and JavaScript imports: read from the text (import/export ... from, import(),
//! require()) and resolved like the bundlers do: relative to the importer, or through
//! tsconfig.json `paths` aliases (`@/*`, `#/*`), trying the TypeScript extensions and index
//! files. A package import is not a file. `codeos deps` and `codeos verify --related`
//! (src/related.rs) both resolve through here.

use std::path::{Path, PathBuf};

use super::Import;

pub const EXTS: [&str; 8] = ["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

pub fn is_js(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTS.contains(&e))
}

/// `@/*` → `./src/*` and the like, from the tsconfig.json at `root` (comments allowed).
pub fn aliases(root: &Path) -> Vec<(String, Vec<String>)> {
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
pub fn specifiers(text: &str) -> Vec<String> {
    let re = regex::Regex::new(r#"(?:\bfrom\s*|\bimport\s*\(?\s*|\brequire\s*\(\s*)["']([^"'\n]+)["']"#).unwrap();
    re.captures_iter(text).map(|c| c[1].to_string()).collect()
}

/// The file `spec` names, imported from `from` in the project at `root`.
pub fn resolve(root: &Path, from: &Path, spec: &str, aliases: &[(String, Vec<String>)]) -> Option<PathBuf> {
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
pub fn normalize(path: &Path) -> PathBuf {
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

/// The package a specifier names: `lodash/fp` is `lodash`, `@scope/pkg/deep` is `@scope/pkg`.
fn package(spec: &str) -> String {
    let mut parts = spec.split('/');
    let first = parts.next().unwrap_or(spec);
    match (first.starts_with('@'), parts.next()) {
        (true, Some(second)) => format!("{first}/{second}"),
        _ => first.to_string(),
    }
}

/// What the file at `path` imports: project files, and packages. A specifier an alias covers
/// but that names no file is dropped, and so is one that is no package name (`#/x`, `~/x`).
pub fn imports(root: &Path, path: &Path, text: &str, aliases: &[(String, Vec<String>)]) -> Vec<Import> {
    let covered = |spec: &str| {
        aliases.iter().any(|(pattern, _)| match pattern.strip_suffix('*') {
            Some(prefix) => spec.starts_with(prefix),
            None => pattern == spec,
        })
    };
    specifiers(text)
        .into_iter()
        .filter_map(|spec| match resolve(root, path, &spec, aliases) {
            Some(file) => Some(Import::File(file)),
            None if spec.starts_with('.') || spec.starts_with('/') || covered(&spec) || spec.starts_with('#') || spec.starts_with('~') => None,
            None => Some(Import::External(package(&spec))),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_forms() {
        let text = "import a from './a';\nimport { b } from \"./b.js\";\nexport * from './c';\nimport './d';\nconst e = await import('./e');\nconst f = require(\"./f\");\nimport type { G } from \"#/g\";";
        assert_eq!(specifiers(text), ["./a", "./b.js", "./c", "./d", "./e", "./f", "#/g"]);
    }

    #[test]
    fn a_package_is_named_by_its_first_part() {
        assert_eq!(package("lodash/fp"), "lodash");
        assert_eq!(package("@scope/pkg/deep"), "@scope/pkg");
        assert_eq!(package("node:fs"), "node:fs");
    }
}
