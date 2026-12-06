//! The tests related to changed JavaScript/TypeScript source files: the test files that import
//! a changed file, directly or through other source files (up to MAX_DEPTH imports away). `codeos verify --related` runs
//! them, so the callers of a changed function are tested and not only listed.
//!
//! Imports are read from the text (import/export ... from, import(), require()), and resolved
//! like the bundlers do: relative to the importer, or through tsconfig.json `paths` aliases
//! (`@/*`, `#/*`), trying the TypeScript extensions and index files. A package import is
//! skipped.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// How many imports away from a changed file a related test may be: a test importing a route
/// that imports a service that imports a shared helper is 3.
const MAX_DEPTH: usize = 5;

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

/// A segment of a file route's URL.
#[derive(Debug, Clone, PartialEq)]
enum Seg {
    Name(String),
    /// `$id`, `[id]`, `:id`: any one segment.
    Param,
    /// `$`, `[...rest]`, `[[...rest]]`: the rest of the URL.
    Rest,
}

/// The URL a file route serves, from its path: a file under a `routes` folder (TanStack,
/// Remix, SvelteKit) or a Next.js `app` or `pages` folder. `index`, `route`, `page`, `layout`
/// and SvelteKit's `+page`/`+server` names are the folder itself; `_pathless` and `(group)`
/// segments add nothing; TanStack's flat `a.b.ts` is `a/b`. None when it is no route file.
fn route_pattern(rel: &str) -> Option<Vec<Seg>> {
    let parts: Vec<&str> = rel.split('/').collect();
    let at = parts.iter().position(|p| *p == "routes").or_else(|| {
        let i = parts.iter().position(|p| *p == "app" || *p == "pages")?;
        (i == 0 || (i == 1 && parts[0] == "src")).then_some(i)
    })?;
    let inside = &parts[at + 1..];
    let (file, folders) = inside.split_last()?;
    let stem = file.rsplit_once('.').map_or(*file, |(s, _)| s);
    if stem.starts_with("__") || stem.contains(".test") || stem.contains(".spec") || stem.starts_with('-') {
        return None;
    }
    let mut out = Vec::new();
    let mut words: Vec<&str> = folders.to_vec();
    words.extend(stem.split('.'));
    for (i, w) in words.iter().enumerate() {
        let last = i == words.len() - 1;
        if last && matches!(*w, "index" | "route" | "page" | "layout" | "_index") || w.starts_with('+') {
            continue;
        }
        if w.starts_with('_') || (w.starts_with('(') && w.ends_with(')')) || w.is_empty() {
            continue;
        }
        let w = w.trim_end_matches('_');
        out.push(if *w == *"$" || w.starts_with("[...") || w.starts_with("[[...") {
            Seg::Rest
        } else if w.starts_with('$') || w.starts_with('[') || w.starts_with(':') {
            Seg::Param
        } else {
            Seg::Name(w.to_string())
        });
    }
    Some(out)
}

/// The URL paths a test names in its strings ("/api/cases", `/api/cases/${id}`), each as its
/// segments; a segment built from `${...}` is None, matching any.
fn urls(text: &str) -> Vec<Vec<Option<String>>> {
    let re = regex::Regex::new(r#"["'`](/[A-Za-z0-9_\-./${}()]*[A-Za-z0-9_\-}])"#).unwrap();
    let mut out: Vec<Vec<Option<String>>> = Vec::new();
    for c in re.captures_iter(text) {
        let segs: Vec<Option<String>> = c[1].split('/').filter(|s| !s.is_empty()).map(|s| (!s.contains("${")).then(|| s.to_string())).collect();
        // A bare "/" or a file path such as "/tmp/x" says too little; a route has a name.
        if segs.first().is_some_and(|s| s.is_some()) && !out.contains(&segs) {
            out.push(segs);
        }
    }
    out
}

/// The route files serving `url`: the matching ones with the fewest parameters, so
/// /api/users/form-options is form-options.ts and not $userId.ts.
fn serving<'a>(routes: &'a [(String, Vec<Seg>)], url: &[Option<String>]) -> Vec<&'a String> {
    let fits = |pattern: &[Seg]| -> Option<usize> {
        let mut params = 0;
        for (i, seg) in pattern.iter().enumerate() {
            match seg {
                Seg::Rest => return (url.len() > i).then_some(params + 100),
                Seg::Param => params += 1,
                Seg::Name(n) => match url.get(i)? {
                    Some(u) if u == n => {}
                    // ${...} can be any word, but a literal route name is a better match.
                    None => params += 1,
                    Some(_) => return None,
                },
            }
            url.get(i)?;
        }
        (pattern.len() == url.len()).then_some(params)
    };
    let scored: Vec<(usize, &String)> = routes.iter().filter_map(|(file, p)| fits(p).map(|n| (n, file))).collect();
    let best = scored.iter().map(|(n, _)| *n).min();
    scored.into_iter().filter(|(n, _)| Some(*n) == best).map(|(_, f)| f).collect()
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
    let mut routes: Vec<(String, Vec<Seg>)> = Vec::new();
    let mut callers: Vec<(String, Vec<Vec<Option<String>>>)> = Vec::new();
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
        if let Some(pattern) = route_pattern(&from) {
            routes.push((from.clone(), pattern));
        }
        if is_test(&from) {
            let urls = urls(&text);
            if !urls.is_empty() {
                callers.push((from.clone(), urls));
            }
        }
    }
    // A test calling a URL uses the route file that serves it, as if it imported it.
    for (test, urls) in &callers {
        for url in urls {
            for route in serving(&routes, url) {
                let list = importers.entry(route.clone()).or_default();
                if !list.contains(test) {
                    list.push(test.clone());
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
        // Breadth first up the importers, each file once, at most MAX_DEPTH imports away; a
        // test found marks the files on its way back to the source as reached.
        let mut parent: HashMap<&String, &String> = HashMap::new();
        let mut seen: HashSet<&String> = HashSet::from([source]);
        let mut frontier: Vec<&String> = vec![source];
        for _ in 0..MAX_DEPTH {
            let mut next: Vec<&String> = Vec::new();
            for file in &frontier {
                for user in importers.get(file.as_str()).into_iter().flatten() {
                    if is_test(user) {
                        add(user, &mut tests);
                        if !tested.contains(source) {
                            tested.push(source.clone());
                        }
                        let mut at = *file;
                        while at != source {
                            if !changed_set.contains(at) && !reached.contains(at) {
                                reached.push(at.clone());
                            }
                            at = parent[at];
                        }
                    } else if seen.insert(user) {
                        parent.insert(user, file);
                        next.push(user);
                    }
                }
            }
            frontier = next;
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
        // far.spec.ts is two files away (index.ts, then case-service.ts).
        assert_eq!(r.tests, ["tests/e2e/far.spec.ts", "tests/integration/cases.test.ts", "tests/integration/subjek.test.ts"]);
        assert_eq!(r.reached, ["src/cases/case-service.ts", "src/cases/index.ts"]);
        assert_eq!(r.tested, ["src/subjek/subjek-service.ts"]);
        // A changed test file runs anyway; a changed test is not a source to follow.
        let r = find(&root, &["src/subjek/subjek-service.ts".into(), "tests/integration/subjek.test.ts".into()], is_test);
        assert_eq!(r.tests, ["tests/e2e/far.spec.ts", "tests/integration/cases.test.ts"]);

        // A chain longer than MAX_DEPTH imports is cut: f5 is 5 away, f6 (via f5) 6.
        let mut files: Vec<(String, String)> = vec![("src/f0.ts".into(), String::new())];
        for i in 1..=6 {
            files.push((format!("src/f{i}.ts"), format!("import \"./f{}\";", i - 1)));
        }
        files.push(("tests/at5.test.ts".into(), "import \"../src/f4\";".into()));
        files.push(("tests/at6.test.ts".into(), "import \"../src/f5\";".into()));
        let refs: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        let chain = project(&refs);
        assert_eq!(find(&chain, &["src/f0.ts".into()], is_test).tests, ["tests/at5.test.ts"]);
        assert_eq!(find(&root, &["README.md".into()], is_test), Related::default());
    }

    #[test]
    fn a_test_calling_a_url_reaches_the_route_file_that_serves_it() {
        let p = |r: &str| route_pattern(r);
        let n = |s: &str| Seg::Name(s.into());
        assert_eq!(p("src/routes/api/subjek-pantauan/$subjekId/index.ts"), Some(vec![n("api"), n("subjek-pantauan"), Seg::Param]));
        assert_eq!(p("src/routes/panel/route.tsx"), Some(vec![n("panel")]));
        assert_eq!(p("src/routes/__root.tsx"), None);
        assert_eq!(p("src/routes/_auth/api.users.$id.ts"), Some(vec![n("api"), n("users"), Seg::Param]));
        assert_eq!(p("app/api/cases/[id]/route.ts"), Some(vec![n("api"), n("cases"), Seg::Param]));
        assert_eq!(p("src/app/(shop)/cart/page.tsx"), Some(vec![n("cart")]));
        assert_eq!(p("src/routes/blog/[slug]/+page.svelte"), Some(vec![n("blog"), Seg::Param]));
        assert_eq!(p("src/features/cases/case-service.ts"), None);

        let text = "await callApi(`/api/subjek-pantauan/${id}/photos`);\nawait callApi(\"/api/users/form-options\");\nawait open(page, \"/panel/subjek-pantauan\");\ntest(\"/panel/integrations opens the NMS page\", f);";
        let found = urls(text);
        assert_eq!(found[0], vec![Some("api".into()), Some("subjek-pantauan".into()), None, Some("photos".into())]);
        assert_eq!(found.len(), 4);

        let routes: Vec<(String, Vec<Seg>)> = [
            "src/routes/api/users/$userId.ts",
            "src/routes/api/users/form-options.ts",
            "src/routes/api/subjek-pantauan/$subjekId/photos/index.ts",
            "src/routes/panel/subjek-pantauan/index.tsx",
        ]
        .iter()
        .map(|f| (f.to_string(), route_pattern(f).unwrap()))
        .collect();
        assert_eq!(serving(&routes, &found[0]), ["src/routes/api/subjek-pantauan/$subjekId/photos/index.ts"]);
        assert_eq!(serving(&routes, &found[1]), ["src/routes/api/users/form-options.ts"]);
        assert_eq!(serving(&routes, &found[2]), ["src/routes/panel/subjek-pantauan/index.tsx"]);
        assert!(serving(&routes, &found[3]).is_empty());

        // End to end: the service changes, the route imports it, the test calls the route.
        let root = project(&[
            ("package.json", "{}"),
            ("src/features/subjek/subjek-service.ts", "export function deleteSubjek() {}"),
            ("src/routes/api/subjek-pantauan/$subjekId/index.ts", "import { deleteSubjek } from \"../../../../features/subjek/subjek-service\";"),
            ("tests/integration/subjek-pantauan.test.ts", "await callApi(`/api/subjek-pantauan/${id}`, { method: \"DELETE\" });"),
        ]);
        let r = find(&root, &["src/features/subjek/subjek-service.ts".into()], |f: &str| f.contains(".test."));
        assert_eq!(r.tests, ["tests/integration/subjek-pantauan.test.ts"]);
        assert_eq!(r.reached, ["src/routes/api/subjek-pantauan/$subjekId/index.ts"]);
    }

    #[test]
    fn a_changed_e2e_spec_covers_the_page_it_opens_and_what_the_page_imports() {
        // Without --related only the changed spec counts as a test: nothing new to run, but
        // the page route and the changed component it imports are reached.
        let root = project(&[
            ("package.json", "{}"),
            ("src/lib/api-client.ts", "export function downloadFile() {}"),
            ("src/features/kartu/register.tsx", "import { downloadFile } from \"../../lib/api-client\";"),
            ("src/routes/panel/kartu.tsx", "import { Register } from \"../../features/kartu/register\";"),
            ("tests/e2e/kartu.spec.ts", "await page.goto(\"/panel/kartu\");"),
        ]);
        let changed: Vec<String> = ["src/lib/api-client.ts", "src/features/kartu/register.tsx", "tests/e2e/kartu.spec.ts"].iter().map(|s| s.to_string()).collect();
        let r = find(&root, &changed, |f: &str| f == "tests/e2e/kartu.spec.ts");
        assert!(r.tests.is_empty(), "{:?}", r.tests);
        assert_eq!(r.reached, ["src/routes/panel/kartu.tsx"]);
        assert_eq!(r.tested, ["src/features/kartu/register.tsx", "src/lib/api-client.ts"]);
    }

    #[test]
    fn import_forms() {
        let text = "import a from './a';\nimport { b } from \"./b.js\";\nexport * from './c';\nimport './d';\nconst e = await import('./e');\nconst f = require(\"./f\");\nimport type { G } from \"#/g\";";
        assert_eq!(specifiers(text), ["./a", "./b.js", "./c", "./d", "./e", "./f", "#/g"]);
    }
}
