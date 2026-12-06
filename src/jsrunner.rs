//! Which JavaScript/TypeScript test runner a file belongs to, and the command that runs it.
//!
//! A project can have more than one: vitest for unit tests and Playwright for end-to-end specs
//! is common. The runner is the one whose config includes the file (vitest's `include` and
//! `exclude`, Playwright's `testDir` and `testMatch`). The project's own package.json script
//! for that runner is preferred over calling the runner directly, since it carries what the
//! tests need around them (an env file loaded with dotenv, a build step).

use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Runner {
    Vitest,
    Playwright,
    Jest,
    Bun,
}

/// The runner that runs `rel` (relative to `root`), or why none does.
pub fn runner_for(root: &Path, rel: &Path) -> Result<Runner, String> {
    let file = rel.to_string_lossy().replace('\\', "/");
    let bun = ["bun.lock", "bun.lockb", "bunfig.toml"].iter().any(|f| root.join(f).exists());
    let vitest_installed = root.join("node_modules/.bin/vitest").exists();
    let vitest = vitest_config(root);
    let playwright = playwright_config(root);

    // A Playwright spec: under testDir and matching testMatch, unless vitest's own config
    // names the file.
    let vitest_names_it = vitest.as_ref().is_some_and(|v| !v.include.is_empty() && v.includes(&file));
    if let Some(p) = &playwright
        && p.includes(&file)
        && !vitest_names_it
    {
        return Ok(Runner::Playwright);
    }
    if vitest_installed || vitest.is_some() {
        return match &vitest {
            // vitest's include decides; a file it leaves out is no test of vitest's.
            Some(v) if !v.includes(&file) => Err(format!("{file}: no test runner's config includes it (vitest include/exclude, Playwright testDir/testMatch)")),
            _ => Ok(Runner::Vitest),
        };
    }
    Ok(if bun { Runner::Bun } else { Runner::Jest })
}

/// The command that runs `file`'s tests (`name` filters to one test) with `runner`.
pub fn command(root: &Path, runner: Runner, file: &str, name: Option<&str>) -> String {
    command_for(root, runner, &[file.to_string()], name)
}

/// The command that runs the tests of several files with `runner`, in one run (one build
/// step, one start of the runner).
pub fn command_many(root: &Path, runner: Runner, files: &[String]) -> String {
    command_for(root, runner, files, None)
}

fn command_for(root: &Path, runner: Runner, files: &[String], name: Option<&str>) -> String {
    let q = crate::testrun::quote;
    let list = |files: &[String]| files.iter().map(|f| q(f)).collect::<Vec<_>>().join(" ");
    match runner {
        Runner::Vitest => {
            let filter = name.map(|n| format!(" -t {}", q(n))).unwrap_or_default();
            match script(root, "vitest run") {
                Some(run) => format!("{run} {}{filter}", list(files)),
                None => {
                    let bun = ["bun.lock", "bun.lockb", "bunfig.toml"].iter().any(|f| root.join(f).exists());
                    format!("{} {}{filter}", if bun { "bunx vitest run" } else { "npx vitest run" }, list(files))
                }
            }
        }
        Runner::Playwright => {
            // --grep is a regular expression: the name's own characters are escaped.
            let filter = name.map(|n| format!(" --grep {}", q(&regex::escape(n)))).unwrap_or_default();
            match script(root, "playwright test") {
                Some(run) => format!("{run} {}{filter}", list(files)),
                None => format!("npx playwright test {}{filter}", list(files)),
            }
        }
        Runner::Jest => format!("npx jest {}{}", list(files), name.map(|n| format!(" -t {}", q(n))).unwrap_or_default()),
        // bun test takes words as filters on the path; ./ makes it the file itself.
        Runner::Bun => {
            let files: Vec<String> = files.iter().map(|f| if f.starts_with('/') { f.clone() } else { format!("./{f}") }).collect();
            format!("bun test {}{}", list(&files), name.map(|n| format!(" -t {}", q(n))).unwrap_or_default())
        }
    }
}

/// `<package manager> run <script>` for the package.json script that runs `tool` ("vitest
/// run", "playwright test") on the default config, so arguments after it reach the tool: the
/// one named test or test:e2e first, then the shortest. Scripts for one vitest project or
/// another Playwright config are passed over, since they would not run every file.
fn script(root: &Path, tool: &str) -> Option<String> {
    let text = std::fs::read_to_string(root.join("package.json")).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    let scripts = json["scripts"].as_object()?;
    let mut found: Vec<(&String, &str)> = scripts
        .iter()
        .filter_map(|(name, cmd)| cmd.as_str().map(|c| (name, c)))
        .filter(|(_, cmd)| {
            // The tool is the script's last command, so the file lands on it.
            let last = cmd.rsplit("&&").next().unwrap_or(cmd);
            let Some(at) = last.find(tool) else { return false };
            let after = &last[at + tool.len()..];
            !after.contains("--project") && !after.contains(" -c ") && !after.contains("--config") && !after.contains('|')
        })
        .collect();
    found.sort_by_key(|(name, cmd)| (!matches!(name.as_str(), "test" | "test:e2e"), cmd.len()));
    let (name, _) = found.first()?;
    let pm = if root.join("pnpm-lock.yaml").exists() {
        "pnpm run"
    } else if root.join("yarn.lock").exists() {
        "yarn run"
    } else if ["bun.lock", "bun.lockb"].iter().any(|f| root.join(f).exists()) {
        "bun run"
    } else {
        // npm passes arguments to the script only after --.
        return Some(format!("npm run {} --", crate::testrun::quote(name)));
    };
    Some(format!("{pm} {}", crate::testrun::quote(name)))
}

/// The files a runner's config takes as tests.
#[derive(Debug, Default)]
struct Config {
    include: Vec<String>,
    exclude: Vec<String>,
    /// Playwright: the folder its tests are in.
    dir: Option<String>,
}

impl Config {
    fn includes(&self, file: &str) -> bool {
        let file = match &self.dir {
            Some(dir) => match file.strip_prefix(dir.trim_start_matches("./").trim_end_matches('/')) {
                Some(rest) if dir.is_empty() || dir == "." || dir == "./" => rest.trim_start_matches('/'),
                Some(rest) if rest.starts_with('/') => &rest[1..],
                _ if dir.is_empty() || dir == "." || dir == "./" => file,
                _ => return false,
            },
            None => file,
        };
        let any = |patterns: &[String]| patterns.iter().any(|p| glob(p).is_some_and(|g| g.is_match(file)));
        let included = if self.include.is_empty() { default_test_name(file) } else { any(&self.include) };
        included && !any(&self.exclude) && !file.split('/').any(|part| part == "node_modules")
    }
}

/// `*.test.ts`, `*.spec.tsx` and the like: the name both runners take by default.
fn default_test_name(file: &str) -> bool {
    let name = file.rsplit('/').next().unwrap_or(file);
    let Some((stem, ext)) = name.rsplit_once('.') else { return false };
    matches!(ext, "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts") && (stem.ends_with(".test") || stem.ends_with(".spec"))
}

fn glob(pattern: &str) -> Option<globset::GlobMatcher> {
    let p = pattern.trim_start_matches("./");
    // A pattern without a folder matches the name in any folder, as the runners do.
    let p = if p.contains('/') { p.to_string() } else { format!("**/{p}") };
    globset::GlobBuilder::new(&p).literal_separator(true).build().ok().map(|g| g.compile_matcher())
}

/// The quoted strings in the array after `key:` (every one, for configs with projects).
fn arrays(text: &str, key: &str) -> Vec<String> {
    let re = regex::Regex::new(&format!(r"\b{key}\s*:\s*\[([^\]]*)\]")).unwrap();
    let item = regex::Regex::new(r#"["'`]([^"'`]+)["'`]"#).unwrap();
    re.captures_iter(text).flat_map(|c| item.captures_iter(c.get(1).map_or("", |m| m.as_str())).map(|i| i[1].to_string()).collect::<Vec<_>>()).collect()
}

fn first_file(root: &Path, names: &[&str]) -> Option<String> {
    names.iter().find_map(|n| std::fs::read_to_string(root.join(n)).ok())
}

/// vitest's include and exclude, from vitest.config.* or the test section of vite.config.*.
fn vitest_config(root: &Path) -> Option<Config> {
    let names = ["vitest.config.ts", "vitest.config.mts", "vitest.config.js", "vitest.config.mjs", "vitest.config.cjs"];
    let text = first_file(root, &names).or_else(|| {
        first_file(root, &["vite.config.ts", "vite.config.mts", "vite.config.js", "vite.config.mjs"]).filter(|t| regex::Regex::new(r"\btest\s*:\s*\{").unwrap().is_match(t))
    })?;
    Some(Config { include: arrays(&text, "include"), exclude: arrays(&text, "exclude"), dir: None })
}

/// Playwright's testDir and testMatch (string or array of globs), from playwright.config.*.
fn playwright_config(root: &Path) -> Option<Config> {
    let text = first_file(root, &["playwright.config.ts", "playwright.config.mts", "playwright.config.js", "playwright.config.mjs", "playwright.config.cjs"])?;
    let one = |key: &str| {
        regex::Regex::new(&format!(r#"\b{key}\s*:\s*["'`]([^"'`]+)["'`]"#)).unwrap().captures(&text).map(|c| c[1].to_string())
    };
    let mut include = arrays(&text, "testMatch");
    include.extend(one("testMatch"));
    let mut exclude = arrays(&text, "testIgnore");
    exclude.extend(one("testIgnore"));
    Some(Config { include, exclude, dir: Some(one("testDir").unwrap_or_else(|| ".".into())) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[(&str, &str)]) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("codeos-js-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        for (name, text) in files {
            let p = dir.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        dir
    }

    // praja-ai's setup: vitest projects with their own include, Playwright specs in tests/e2e,
    // both run through package.json scripts that load .env.test.
    const VITEST: &str = r#"export default defineConfig({ test: { projects: [
        { test: { name: "unit", include: ["tests/unit/**/*.test.ts"] } },
        { test: { name: "integration", include: ["tests/integration/**/*.test.ts"] } },
    ] } });"#;
    const PLAYWRIGHT: &str = r#"export default defineConfig({ testDir: "tests/e2e", workers: 4 });"#;
    const PACKAGE: &str = r#"{ "scripts": {
        "test": "dotenv -e .env.test -- vitest run",
        "test:unit": "dotenv -e .env.test -- vitest run --project unit",
        "test:e2e": "vite build --logLevel warn && dotenv -e .env.test -- playwright test",
        "test:live:e2e": "dotenv -e .env.live -- playwright test -c playwright.live.config.ts"
    } }"#;

    #[test]
    fn each_file_goes_to_the_runner_whose_config_includes_it() {
        let root = project(&[("vitest.config.ts", VITEST), ("playwright.config.ts", PLAYWRIGHT), ("package.json", PACKAGE), ("pnpm-lock.yaml", "")]);
        let r = |f: &str| runner_for(&root, Path::new(f));
        assert_eq!(r("tests/unit/money.test.ts"), Ok(Runner::Vitest));
        assert_eq!(r("tests/integration/api.test.ts"), Ok(Runner::Vitest));
        assert_eq!(r("tests/e2e/subjek-kasus-view-only.spec.ts"), Ok(Runner::Playwright));
        // Neither config takes it: skipped, not run with the wrong tool.
        assert!(r("src/lib/helper.test.ts").is_err());
        assert_eq!(
            command(&root, Runner::Playwright, "tests/e2e/subjek-kasus-view-only.spec.ts", None),
            "pnpm run 'test:e2e' 'tests/e2e/subjek-kasus-view-only.spec.ts'"
        );
        assert_eq!(command(&root, Runner::Playwright, "tests/e2e/a.spec.ts", Some("opens (view)")), "pnpm run 'test:e2e' 'tests/e2e/a.spec.ts' --grep 'opens \\(view\\)'");
        assert_eq!(command(&root, Runner::Vitest, "tests/unit/money.test.ts", Some("adds")), "pnpm run 'test' 'tests/unit/money.test.ts' -t 'adds'");
        assert_eq!(command_many(&root, Runner::Vitest, &["tests/unit/a.test.ts".into(), "tests/integration/b.test.ts".into()]), "pnpm run 'test' 'tests/unit/a.test.ts' 'tests/integration/b.test.ts'");
    }

    #[test]
    fn defaults_without_configs_or_scripts() {
        // No config: vitest installed takes test-named files; Playwright's default testMatch.
        let root = project(&[("node_modules/.bin/vitest", ""), ("src/a.test.ts", "")]);
        assert_eq!(runner_for(&root, Path::new("src/a.test.ts")), Ok(Runner::Vitest));
        assert_eq!(command(&root, Runner::Vitest, "src/a.test.ts", None), "npx vitest run 'src/a.test.ts'");
        let root = project(&[("playwright.config.ts", "export default {}"), ("e2e/login.spec.ts", "")]);
        assert_eq!(runner_for(&root, Path::new("e2e/login.spec.ts")), Ok(Runner::Playwright));
        assert_eq!(command(&root, Runner::Playwright, "e2e/login.spec.ts", None), "npx playwright test 'e2e/login.spec.ts'");
        // vitest excluding the e2e folder leaves it to Playwright even with vitest installed.
        let root = project(&[
            ("node_modules/.bin/vitest", ""),
            ("vite.config.ts", r#"export default { test: { exclude: ["e2e/**"] } }"#),
            ("playwright.config.ts", r#"export default { testDir: "./e2e" }"#),
            ("package.json", r#"{ "scripts": { "e2e": "playwright test" } }"#),
        ]);
        assert_eq!(runner_for(&root, Path::new("e2e/login.spec.ts")), Ok(Runner::Playwright));
        assert_eq!(runner_for(&root, Path::new("src/a.test.ts")), Ok(Runner::Vitest));
        assert_eq!(command(&root, Runner::Playwright, "e2e/login.spec.ts", None), "npm run 'e2e' -- 'e2e/login.spec.ts'");
        // Bun and jest as before.
        let root = project(&[("bun.lock", "")]);
        assert_eq!(runner_for(&root, Path::new("a.test.ts")), Ok(Runner::Bun));
        let root = project(&[("package.json", "{}")]);
        assert_eq!(runner_for(&root, Path::new("a.test.ts")), Ok(Runner::Jest));
    }
}
