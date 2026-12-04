//! Linters, as nvim-lint runs them: when a file is opened or saved (its copy on disk
//! changed), after a short pause, its language's first installed linter runs on a thread of
//! its own, and what it reports joins the language server's diagnostics with the linter's
//! name as their source. `[lint.<language>]` in config.toml replaces the built-in ones.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

use crate::lsp::Diagnostic;
use crate::syntax::Language;
use crate::tools::{self, Spec};

/// How long a file must stay unchanged on disk before it is linted (saves come in bursts).
const DEBOUNCE: Duration = Duration::from_millis(300);
/// How long a linter may take: golangci-lint on a cold cache takes a while.
const TIMEOUT: Duration = Duration::from_secs(60);

/// The built-in linters of a language.
pub fn builtin(language: Language) -> Option<Spec> {
    Some(match language {
        Language::Go => Spec::first(&[&["golangci-lint", "run", "--out-format", "json", "{dir}"]]),
        Language::Python => Spec::first(&[&["ruff", "check", "--output-format", "json", "{path}"]]),
        Language::JavaScript | Language::TypeScript | Language::Tsx => Spec::first(&[&["eslint", "--format", "json", "{path}"]]),
        Language::Shell => Spec::first(&[&["shellcheck", "-f", "json", "{path}"]]),
        _ => return None,
    })
}

/// Whether the project has an eslint config between `file` and `root`: eslint without one
/// only complains that it has none.
fn has_eslint_config(file: &Path, root: &Path) -> bool {
    let names = ["eslint.config.js", "eslint.config.mjs", "eslint.config.cjs", "eslint.config.ts", ".eslintrc", ".eslintrc.js", ".eslintrc.cjs", ".eslintrc.json", ".eslintrc.yml", ".eslintrc.yaml"];
    let mut dir = file.parent();
    while let Some(d) = dir {
        if names.iter().any(|n| d.join(n).is_file()) {
            return true;
        }
        if std::fs::read_to_string(d.join("package.json")).is_ok_and(|t| t.contains("\"eslintConfig\"")) {
            return true;
        }
        if d == root || !d.starts_with(root) {
            break;
        }
        dir = d.parent();
    }
    false
}

/// The command line that lints `file`, filled in for it; None when no linter is installed.
pub fn command(language: Language, file: &Path, root: &Path, config: &HashMap<String, Spec>) -> Option<Vec<String>> {
    let own = config.get(&tools::key(language)).cloned();
    let builtin_eslint = own.is_none() && matches!(language, Language::JavaScript | Language::TypeScript | Language::Tsx);
    if builtin_eslint && !has_eslint_config(file, root) {
        return None;
    }
    let spec = own.or_else(|| builtin(language))?;
    let mut cmd = spec.commands.iter().chain(&spec.fallback).find_map(|c| tools::fill(c, file, root))?;
    if tools::short(&cmd[0]) == "golangci-lint" && golangci_v2(&cmd[0]) {
        cmd = golangci_args_v2(cmd);
    }
    Some(cmd)
}

/// golangci-lint 2 replaced `--out-format json` with `--output.json.path stdout`.
fn golangci_args_v2(cmd: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut args = cmd.into_iter();
    while let Some(a) = args.next() {
        if a == "--out-format" {
            if args.next().as_deref() == Some("json") {
                out.extend(["--output.json.path".to_string(), "stdout".to_string()]);
            }
        } else if a == "--out-format=json" {
            out.extend(["--output.json.path".to_string(), "stdout".to_string()]);
        } else {
            out.push(a);
        }
    }
    out
}

/// Whether this golangci-lint is version 2 or later, asked once.
fn golangci_v2(program: &str) -> bool {
    static V2: OnceLock<std::sync::Mutex<HashMap<String, bool>>> = OnceLock::new();
    let cache = V2.get_or_init(Default::default);
    if let Some(v) = cache.lock().ok().and_then(|c| c.get(program).copied()) {
        return v;
    }
    let out = tools::run(&[program.to_string(), "--version".to_string()], None, Path::new("/"), Duration::from_secs(10));
    let v2 = out.is_ok_and(|o| version_major(&o.stdout).is_some_and(|m| m >= 2));
    if let Ok(mut c) = cache.lock() {
        c.insert(program.to_string(), v2);
    }
    v2
}

/// "golangci-lint has version 2.15.0 built with ..." gives 2.
fn version_major(text: &str) -> Option<u32> {
    let rest = text.split("version").nth(1)?.trim_start().trim_start_matches('v');
    rest.split('.').next()?.parse().ok()
}

/// A diagnostic from a linter: 1-based line and column, as linters count.
fn diag(source: &str, line: u64, col: u64, end: Option<(u64, u64)>, severity: u8, code: Option<String>, message: &str) -> Diagnostic {
    let start = json!({ "line": line.saturating_sub(1), "character": col.saturating_sub(1) });
    let end = match end {
        Some((l, c)) if (l, c) > (line, col) => json!({ "line": l.saturating_sub(1), "character": c.saturating_sub(1) }),
        _ => json!({ "line": line.saturating_sub(1), "character": col }),
    };
    let mut raw = json!({ "range": { "start": start, "end": end }, "severity": severity, "message": message, "source": source });
    if let Some(code) = code {
        raw["code"] = Value::String(code);
    }
    Diagnostic { start, end, severity, message: message.to_string(), raw }
}

/// Whether a path a linter printed (absolute, or relative to the project) is `file`.
fn same_file(printed: &str, file: &Path, root: &Path) -> bool {
    let p = Path::new(printed);
    if p.is_absolute() { p == file } else { root.join(p) == file || file.ends_with(p) }
}

/// What a linter printed, as diagnostics for `file`. `name` is the linter's program name,
/// which says how its output reads.
pub fn parse(name: &str, stdout: &str, file: &Path, root: &Path) -> Result<Vec<Diagnostic>, String> {
    // golangci-lint 2 prints its text summary after the JSON line.
    let json_text = match name {
        "golangci-lint" => stdout.lines().find(|l| l.starts_with('{')).unwrap_or(""),
        _ => stdout.trim(),
    };
    if json_text.is_empty() {
        return Ok(Vec::new());
    }
    let Ok(v) = serde_json::from_str::<Value>(json_text) else {
        return Ok(parse_lines(name, stdout, file, root));
    };
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let n = |v: &Value| v.as_u64().unwrap_or(1);
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    Ok(match name {
        "golangci-lint" => list(&v["Issues"])
            .iter()
            .filter(|i| same_file(i["Pos"]["Filename"].as_str().unwrap_or(""), file, root))
            .map(|i| {
                let severity = if s(&i["Severity"]) == "error" { 1 } else { 2 };
                let col = n(&i["Pos"]["Column"]).max(1);
                diag(name, n(&i["Pos"]["Line"]), col, None, severity, Some(s(&i["FromLinter"])), &s(&i["Text"]))
            })
            .collect(),
        "ruff" => list(&v)
            .iter()
            .filter(|i| same_file(i["filename"].as_str().unwrap_or(""), file, root))
            .map(|i| {
                let (l, c) = (n(&i["location"]["row"]), n(&i["location"]["column"]));
                let end = (n(&i["end_location"]["row"]), n(&i["end_location"]["column"]));
                let code = i["code"].as_str().map(String::from);
                let severity = if code.is_none() { 1 } else { 2 };
                diag(name, l, c, Some(end), severity, code, &s(&i["message"]))
            })
            .collect(),
        "eslint" => list(&v)
            .iter()
            .filter(|f| same_file(f["filePath"].as_str().unwrap_or(""), file, root))
            .flat_map(|f| list(&f["messages"]))
            .map(|m| {
                let end = m["endLine"].as_u64().map(|l| (l, n(&m["endColumn"])));
                let severity = if m["severity"].as_u64() == Some(2) { 1 } else { 2 };
                diag(name, n(&m["line"]), n(&m["column"]), end, severity, m["ruleId"].as_str().map(String::from), &s(&m["message"]))
            })
            .collect(),
        "shellcheck" => list(&v)
            .iter()
            .map(|i| {
                let end = Some((n(&i["endLine"]), n(&i["endColumn"])));
                let severity = match i["level"].as_str() {
                    Some("error") => 1,
                    Some("warning") => 2,
                    Some("info") => 3,
                    _ => 4,
                };
                let code = i["code"].as_u64().map(|c| format!("SC{c}"));
                diag(name, n(&i["line"]), n(&i["column"]), end, severity, code, &s(&i["message"]))
            })
            .collect(),
        _ => parse_lines(name, stdout, file, root),
    })
}

/// Any other linter: lines like `path:line:col: message` (or `path:line: message`), the
/// form most compilers and linters print.
fn parse_lines(name: &str, stdout: &str, file: &Path, root: &Path) -> Vec<Diagnostic> {
    let re = regex::Regex::new(r"^(.+?):(\d+):(?:(\d+):)?\s*(.+)$").expect("valid");
    stdout
        .lines()
        .filter_map(|l| {
            let c = re.captures(l)?;
            if !same_file(&c[1], file, root) {
                return None;
            }
            let line: u64 = c[2].parse().ok()?;
            let col: u64 = c.get(3).and_then(|m| m.as_str().parse().ok()).unwrap_or(1);
            let message = c[4].trim();
            let lower = message.to_ascii_lowercase();
            let severity = if lower.starts_with("error") { 1 } else { 2 };
            Some(diag(name, line, col, None, severity, None, message))
        })
        .collect()
}

/// A finished run: the file and what was found, or why the linter failed.
struct Done {
    path: PathBuf,
    result: Result<Vec<Diagnostic>, String>,
}

/// The linting of open files.
pub struct Linter {
    pub config: HashMap<String, Spec>,
    /// Each open file's modification time when last seen, to notice opens and saves.
    seen: HashMap<PathBuf, SystemTime>,
    /// Files to lint, and when they last changed.
    due: HashMap<PathBuf, Instant>,
    /// Files with a linter running now.
    running: Vec<PathBuf>,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    last_scan: Option<Instant>,
}

impl Linter {
    pub fn new(config: HashMap<String, Spec>) -> Linter {
        let (tx, rx) = channel();
        Linter { config, seen: HashMap::new(), due: HashMap::new(), running: Vec::new(), tx, rx, last_scan: None }
    }
}

impl crate::app::App {
    /// Starts linters for files opened or saved since the last call, once they have been
    /// still for a moment, and takes in what finished ones found. Returns whether the
    /// diagnostics changed.
    pub fn lint_poll(&mut self) -> bool {
        if !self.lsp.enabled {
            return false;
        }
        let mut changed = false;
        while let Ok(done) = self.linter.rx.try_recv() {
            self.linter.running.retain(|p| *p != done.path);
            match done.result {
                Ok(list) => {
                    self.lsp.linted.insert(done.path.clone(), list);
                    self.lsp.merge_diagnostics(&done.path);
                    changed = true;
                }
                Err(e) => {
                    self.message = Some(e);
                    changed = true;
                }
            }
        }
        // The files' times on disk, four times a second.
        if self.linter.last_scan.is_none_or(|t| t.elapsed() > Duration::from_millis(250)) {
            self.linter.last_scan = Some(Instant::now());
            for e in &self.tabs {
                let (Some(path), Some(_)) = (e.file.path.as_ref(), e.file.language) else { continue };
                let Ok(time) = std::fs::metadata(path).and_then(|m| m.modified()) else { continue };
                if self.linter.seen.insert(path.clone(), time) != Some(time) {
                    self.linter.due.insert(path.clone(), Instant::now());
                }
            }
        }
        let ready: Vec<PathBuf> = self
            .linter
            .due
            .iter()
            .filter(|(p, at)| at.elapsed() >= DEBOUNCE && !self.linter.running.contains(p))
            .map(|(p, _)| p.clone())
            .collect();
        for path in ready {
            self.linter.due.remove(&path);
            let Some(language) = Language::detect(&path) else { continue };
            let (root, config, tx) = (self.root.clone(), self.linter.config.clone(), self.linter.tx.clone());
            self.linter.running.push(path.clone());
            std::thread::spawn(move || {
                let result = match command(language, &path, &root, &config) {
                    None => Ok(Vec::new()),
                    Some(cmd) => {
                        let name = tools::short(&cmd[0]).to_string();
                        match tools::run(&cmd, None, &root, TIMEOUT) {
                            // Linters exit non-zero when they find something; only no output is a failure.
                            Ok(out) if out.stdout.trim().is_empty() && !out.success => {
                                Err(format!("{name}: {}", out.stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("failed")))
                            }
                            Ok(out) => parse(&name, &out.stdout, &path, &root),
                            Err(e) => Err(e),
                        }
                    }
                };
                let _ = tx.send(Done { path, result });
            });
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn golangci_lint_both_versions() {
        let cmd: Vec<String> = ["golangci-lint", "run", "--out-format", "json", "./x"].iter().map(|s| s.to_string()).collect();
        assert_eq!(golangci_args_v2(cmd), ["golangci-lint", "run", "--output.json.path", "stdout", "./x"]);
        assert_eq!(version_major("golangci-lint has version 2.15.0 built with go1.27"), Some(2));
        assert_eq!(version_major("golangci-lint has version v1.61.0 built"), Some(1));
        // Version 2 prints a text summary after the JSON line.
        let out = r#"{"Issues":[{"FromLinter":"errcheck","Text":"Error return value of `os.Remove` is not checked","Severity":"","Pos":{"Filename":"trial.go","Line":6,"Column":11}},{"FromLinter":"unused","Text":"x","Pos":{"Filename":"other.go","Line":1,"Column":1}}],"Report":{}}
2 issues:
* errcheck: 1
"#;
        let list = parse("golangci-lint", out, Path::new("/p/trial.go"), Path::new("/p")).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].start, json!({ "line": 5, "character": 10 }));
        assert_eq!(list[0].raw["source"], "golangci-lint");
        assert_eq!(list[0].raw["code"], "errcheck");
        assert_eq!(list[0].severity, 2);
    }

    #[test]
    fn ruff_eslint_and_shellcheck_json() {
        let file = Path::new("/p/a.py");
        let ruff = r#"[{"code":"F401","message":"`os` imported but unused","location":{"row":1,"column":8},"end_location":{"row":1,"column":10},"filename":"/p/a.py"}]"#;
        let d = parse("ruff", ruff, file, Path::new("/p")).unwrap();
        assert_eq!((d[0].start.clone(), d[0].end.clone()), (json!({"line":0,"character":7}), json!({"line":0,"character":9})));
        let eslint = r#"[{"filePath":"/p/a.js","messages":[{"ruleId":"no-unused-vars","severity":2,"message":"'x' is unused","line":2,"column":5,"endLine":2,"endColumn":6}]}]"#;
        let d = parse("eslint", eslint, Path::new("/p/a.js"), Path::new("/p")).unwrap();
        assert_eq!((d[0].severity, d[0].raw["code"].as_str()), (1, Some("no-unused-vars")));
        let sc = r#"[{"file":"a.sh","line":3,"endLine":3,"column":6,"endColumn":8,"level":"info","code":2086,"message":"Double quote to prevent globbing"}]"#;
        let d = parse("shellcheck", sc, Path::new("/p/a.sh"), Path::new("/p")).unwrap();
        assert_eq!((d[0].severity, d[0].raw["code"].as_str()), (3, Some("SC2086")));
        assert!(parse("ruff", "", file, Path::new("/p")).unwrap().is_empty());
    }

    #[test]
    fn other_linters_print_path_line_col() {
        let out = "a.lua:3:5: unused variable x\nother.lua:1:1: no\nnoise\n";
        let d = parse("luacheck", out, Path::new("/p/a.lua"), Path::new("/p")).unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].start, json!({ "line": 2, "character": 4 }));
        assert_eq!(d[0].message, "unused variable x");
    }

    #[test]
    fn eslint_only_with_a_config() {
        let dir = std::env::temp_dir().join(format!("codeos-lint-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let file = dir.join("src/a.js");
        assert!(!has_eslint_config(&file, &dir));
        assert!(command(Language::JavaScript, &file, &dir, &HashMap::new()).is_none());
        std::fs::write(dir.join("eslint.config.js"), "export default [];").unwrap();
        assert!(has_eslint_config(&file, &dir));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn real_ruff_when_installed() {
        let dir = std::env::temp_dir().join(format!("codeos-ruff-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.py");
        std::fs::write(&file, "import os\n").unwrap();
        let Some(cmd) = command(Language::Python, &file, &dir, &HashMap::new()) else {
            eprintln!("skipped: ruff is not installed");
            return;
        };
        let out = tools::run(&cmd, None, &dir, TIMEOUT).unwrap();
        let d = parse("ruff", &out.stdout, &file, &dir).unwrap();
        assert!(d.iter().any(|d| d.raw["code"] == "F401"), "{}", out.stdout);
        std::fs::remove_dir_all(&dir).ok();
    }
}
