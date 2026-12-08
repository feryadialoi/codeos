//! External tools per language (formatters and linters): how config.toml lists them, how a
//! command line is filled in for a file, and running one with a time limit.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::syntax::Language;

/// config.toml's settings for code quality: formatters, linters, AI completion, colors.
#[derive(Clone, Debug)]
pub struct Quality {
    /// `[format.<language>]` tables, replacing the built-in formatters.
    pub format: HashMap<String, Spec>,
    /// `[lint.<language>]` tables, replacing the built-in linters.
    pub lint: HashMap<String, Spec>,
    /// `ai_completion = "off" | "claude"` and `ai_model`: inline AI suggestions (ai.rs).
    pub ai_completion: String,
    pub ai_model: String,
    /// `color_swatches = true`: color values on their own color; `rainbow_brackets`:
    /// brackets colored by depth (decorate.rs).
    pub color_swatches: bool,
    pub rainbow_brackets: bool,
}

impl Default for Quality {
    fn default() -> Quality {
        Quality {
            format: HashMap::new(),
            lint: HashMap::new(),
            ai_completion: String::new(),
            ai_model: String::new(),
            color_swatches: true,
            rainbow_brackets: false,
        }
    }
}

/// The tools for one language: commands tried in order.
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub commands: Vec<Vec<String>>,
    /// Every installed command runs, each reading the one before's output (Go's goimports
    /// then gofumpt); otherwise only the first installed one.
    pub chain: bool,
    /// Tried when none of `commands` is installed.
    pub fallback: Vec<Vec<String>>,
}

impl Spec {
    pub fn first(commands: &[&[&str]]) -> Spec {
        Spec { commands: owned(commands), chain: false, fallback: Vec::new() }
    }
}

pub fn owned(commands: &[&[&str]]) -> Vec<Vec<String>> {
    commands.iter().map(|c| c.iter().map(|s| s.to_string()).collect()).collect()
}

/// The name a language goes by in config.toml tables (`[format.go]`, `[lint.python]`).
pub fn key(language: Language) -> String {
    match language {
        Language::Tsx => "tsx".into(),
        Language::Cpp => "cpp".into(),
        Language::GoMod => "gomod".into(),
        Language::GoWork => "gowork".into(),
        Language::Robot => "robot".into(),
        other => other.name().to_ascii_lowercase(),
    }
}

/// `[<table>.<language>]` tables of config.toml: `commands = [["prog", "arg"], ...]`, and
/// optionally `chain = true` and `fallback = [[...]]`. Mistakes go to `problems`.
pub fn parse(table: &toml::Table, name: &str, problems: &mut Vec<String>) -> HashMap<String, Spec> {
    let mut out = HashMap::new();
    let Some(langs) = table.get(name).and_then(|v| v.as_table()) else { return out };
    let commands = |v: Option<&toml::Value>| -> Option<Vec<Vec<String>>> {
        v?.as_array()?
            .iter()
            .map(|c| {
                let c: Vec<String> = c.as_array()?.iter().map(|s| s.as_str().map(String::from)).collect::<Option<_>>()?;
                (!c.is_empty()).then_some(c)
            })
            .collect()
    };
    for (lang, spec) in langs {
        let Some(list) = commands(spec.get("commands")) else {
            problems.push(format!("[{name}.{lang}] needs commands = [[\"program\", \"arg\", ...], ...]"));
            continue;
        };
        let fallback = match spec.get("fallback") {
            None => Vec::new(),
            v => commands(v).unwrap_or_else(|| {
                problems.push(format!("[{name}.{lang}] fallback must be a list of commands"));
                Vec::new()
            }),
        };
        let chain = spec.get("chain").and_then(|c| c.as_bool()).unwrap_or(false);
        out.insert(lang.clone(), Spec { commands: list, chain, fallback });
    }
    out
}

/// Where a program is: the project's own node_modules/.bin first (from the file's folder
/// up to the project root), then PATH.
pub fn find_program(program: &str, file: &Path, root: &Path) -> Option<PathBuf> {
    if !program.contains('/') {
        // A Python project's own environment (ruff, black, mypy ...) wins over global tools.
        let env = crate::python::project_env(root);
        if (crate::python::is_python_project(root) || env.venv.is_some())
            && let Some(tool) = env.tool(program)
        {
            return Some(tool);
        }
        let mut dir = file.parent();
        while let Some(d) = dir {
            let local = d.join("node_modules/.bin").join(program);
            if local.is_file() {
                return Some(local);
            }
            if d == root || !d.starts_with(root) {
                break;
            }
            dir = d.parent();
        }
    }
    crate::lsp::which(program)
}

/// A command line for `file`, with its program found and `{path}`, `{dir}` and `{edition}`
/// filled in. None when the program is not installed.
pub fn fill(command: &[String], file: &Path, root: &Path) -> Option<Vec<String>> {
    let program = find_program(command.first()?, file, root)?;
    let dir = file.parent().unwrap_or(root);
    let mut out = vec![program.to_string_lossy().into_owned()];
    for arg in &command[1..] {
        let arg = arg
            .replace("{path}", &file.to_string_lossy())
            .replace("{dir}", &dir.to_string_lossy());
        let arg = if arg.contains("{edition}") { arg.replace("{edition}", &rust_edition(file, root)) } else { arg };
        out.push(arg);
    }
    Some(out)
}

/// The Rust edition of the crate `file` is in, from the nearest Cargo.toml (rustfmt reading
/// stdin cannot find it itself); 2021 when none says.
pub fn rust_edition(file: &Path, root: &Path) -> String {
    let mut dir = file.parent();
    while let Some(d) = dir {
        if let Ok(text) = std::fs::read_to_string(d.join("Cargo.toml"))
            && let Ok(table) = text.parse::<toml::Table>()
        {
            let package = table.get("package");
            let edition = package.and_then(|p| p.get("edition"));
            if let Some(e) = edition.and_then(|e| e.as_str()) {
                return e.to_string();
            }
            // edition.workspace = true: the workspace's root Cargo.toml says.
            if edition.is_none() {
                return "2021".into();
            }
        }
        if d == root || !d.starts_with(root) {
            break;
        }
        dir = d.parent();
    }
    "2021".into()
}

/// What a finished command gave back.
pub struct Output {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs `command` in `cwd`, with `input` on stdin, killed after `timeout`.
pub fn run(command: &[String], input: Option<&str>, cwd: &Path, timeout: Duration) -> Result<Output, String> {
    let (program, args) = command.split_first().ok_or("empty command")?;
    let mut child = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("can't run {program}: {e}"))?;
    // Written and read on threads, so a tool that fills one pipe while we feed the other
    // never stalls.
    let writer = input.map(|text| {
        let mut stdin = child.stdin.take();
        let text = text.to_string();
        std::thread::spawn(move || {
            if let Some(s) = stdin.as_mut() {
                let _ = s.write_all(text.as_bytes());
            }
        })
    });
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut s = String::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_string(&mut s);
            }
            s
        })
    };
    let out = read(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err = read(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{} took longer than {} s", short(program), timeout.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    if let Some(w) = writer {
        let _ = w.join();
    }
    Ok(Output { success: status.success(), stdout: out.join().unwrap_or_default(), stderr: err.join().unwrap_or_default() })
}

/// A program's name without its folder, for messages.
pub fn short(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_tables_become_specs() {
        let table: toml::Table = r#"
            [format.go]
            commands = [["gofumpt"], ["gofmt", "-s"]]
            chain = true
            [format.python]
            commands = "ruff"
        "#
        .parse()
        .unwrap();
        let mut problems = Vec::new();
        let specs = parse(&table, "format", &mut problems);
        assert_eq!(specs["go"].commands, owned(&[&["gofumpt"], &["gofmt", "-s"]]));
        assert!(specs["go"].chain);
        assert!(!specs.contains_key("python"));
        assert_eq!(problems.len(), 1, "{problems:?}");
    }

    #[test]
    fn placeholders_are_filled_and_missing_programs_skipped() {
        let dir = std::env::temp_dir().join(format!("codeos-tools-{}", std::process::id()));
        let sub = dir.join("crate/src");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(dir.join("crate/Cargo.toml"), "[package]\nname = \"x\"\nedition = \"2024\"\n").unwrap();
        let file = sub.join("main.rs");
        assert_eq!(rust_edition(&file, &dir), "2024");
        // A project-local program wins over PATH.
        std::fs::create_dir_all(dir.join("node_modules/.bin")).unwrap();
        std::fs::write(dir.join("node_modules/.bin/prettier"), "").unwrap();
        let cmd: Vec<String> = ["prettier", "--stdin-filepath", "{path}"].iter().map(|s| s.to_string()).collect();
        let filled = fill(&cmd, &file, &dir).unwrap();
        assert_eq!(filled[0], dir.join("node_modules/.bin/prettier").to_string_lossy());
        assert_eq!(filled[2], file.to_string_lossy());
        assert!(fill(&["no-such-tool-codeos".to_string()], &file, &dir).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn run_feeds_stdin_and_stops_slow_commands() {
        let cwd = std::env::temp_dir();
        let out = run(&["cat".into()], Some("hello"), &cwd, Duration::from_secs(5)).unwrap();
        assert!(out.success);
        assert_eq!(out.stdout, "hello");
        let slow = run(&["sleep".into(), "5".into()], None, &cwd, Duration::from_millis(100));
        assert!(slow.is_err());
    }

    #[test]
    fn a_python_projects_venv_tool_wins_over_path() {
        let dir = std::env::temp_dir().join(format!("codeos-pyenv-tool-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".venv/bin")).unwrap();
        std::fs::write(dir.join("pyproject.toml"), "[project]\nname = \"x\"\n").unwrap();
        std::fs::write(dir.join(".venv/pyvenv.cfg"), "home = /usr/bin\n").unwrap();
        std::fs::write(dir.join(".venv/bin/python"), "").unwrap();
        std::fs::write(dir.join(".venv/bin/codeos-fake-tool"), "").unwrap();
        let file = dir.join("a.py");
        assert_eq!(find_program("codeos-fake-tool", &file, &dir), Some(dir.join(".venv/bin/codeos-fake-tool")));
        std::fs::remove_dir_all(&dir).ok();
    }
}
