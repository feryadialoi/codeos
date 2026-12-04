//! Task runner, as overseer.nvim: `Space .` lists the project's tasks (package.json
//! scripts, Cargo, Makefile targets, justfile recipes, Taskfile tasks, Go, and `[[task]]`
//! in config.toml); Enter runs one in a new tab of the Terminal panel named after it.
//! The last task's state (running, exit code, time) shows in the status bar, and Task:
//! Rerun Last runs it again.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::app::App;

/// A task to run: its name in the list, the shell command and the folder it runs in.
#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub name: String,
    pub cmd: String,
    pub cwd: PathBuf,
    /// Where it came from: npm, cargo, make, just, task, go, config.
    pub source: String,
}

/// A task running (or ended) in a terminal tab.
#[derive(Clone, Debug)]
pub struct Run {
    pub name: String,
    pub cmd: String,
    pub cwd: PathBuf,
    pub started: Instant,
    /// The exit code and how long it ran, once it ended.
    pub ended: Option<(i32, Duration)>,
}

/// A duration for the status bar: 850 ms, 4.2 s, 3m 05s.
pub fn duration(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{:.1} s", ms as f64 / 1000.0)
    } else {
        format!("{}m {:02}s", ms / 60_000, ms % 60_000 / 1000)
    }
}

/// The scripts of a package.json, run with the package manager its lockfile names.
fn npm_tasks(root: &Path) -> Vec<Task> {
    let Ok(text) = std::fs::read_to_string(root.join("package.json")) else { return Vec::new() };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else { return Vec::new() };
    let Some(scripts) = json.get("scripts").and_then(|s| s.as_object()) else { return Vec::new() };
    let runner = if root.join("pnpm-lock.yaml").exists() {
        "pnpm run"
    } else if root.join("bun.lock").exists() || root.join("bun.lockb").exists() {
        "bun run"
    } else if root.join("yarn.lock").exists() {
        "yarn"
    } else {
        "npm run"
    };
    let source = runner.split(' ').next().unwrap_or("npm");
    scripts.keys().map(|k| Task { name: k.clone(), cmd: format!("{runner} {k}"), cwd: root.to_path_buf(), source: source.into() }).collect()
}

/// Cargo's build, test, run and clippy, and `cargo run --bin` for each [[bin]].
fn cargo_tasks(root: &Path) -> Vec<Task> {
    let Ok(text) = std::fs::read_to_string(root.join("Cargo.toml")) else { return Vec::new() };
    let task = |name: &str, cmd: &str| Task { name: name.into(), cmd: cmd.into(), cwd: root.to_path_buf(), source: "cargo".into() };
    let mut out = vec![task("cargo build", "cargo build"), task("cargo test", "cargo test"), task("cargo run", "cargo run"), task("cargo clippy", "cargo clippy --all-targets")];
    if let Ok(table) = text.parse::<toml::Table>()
        && let Some(bins) = table.get("bin").and_then(|b| b.as_array())
    {
        for name in bins.iter().filter_map(|b| b.get("name")?.as_str()) {
            out.push(task(&format!("cargo run --bin {name}"), &format!("cargo run --bin {name}")));
        }
    }
    out
}

fn make_tasks(root: &Path) -> Vec<Task> {
    let Some(text) = ["Makefile", "makefile", "GNUmakefile"].iter().find_map(|n| std::fs::read_to_string(root.join(n)).ok()) else { return Vec::new() };
    crate::syntax::make_rules(&text)
        .into_iter()
        .map(|(_, _, t)| Task { name: format!("make {t}"), cmd: format!("make {t}"), cwd: root.to_path_buf(), source: "make".into() })
        .collect()
}

/// A justfile's public recipes: `name args:` at the start of a line (not `x := y`, not
/// settings, aliases or `_private` ones).
pub fn just_recipes(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut private = false;
    for line in text.lines() {
        if line.starts_with('[') {
            private |= line.contains("private");
            continue;
        }
        if line.starts_with([' ', '\t', '#']) || line.trim().is_empty() {
            continue;
        }
        // An attribute applies to the recipe right under it.
        let hidden = std::mem::take(&mut private);
        let l = line.strip_prefix('@').unwrap_or(line);
        let name: String = l.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-').collect();
        if hidden || name.is_empty() || name.starts_with('_') || ["set", "alias", "export", "import", "mod"].contains(&name.as_str()) {
            continue;
        }
        // `name := value` is a variable; a recipe has a colon after its parameters.
        let rest = l[name.len()..].trim_start();
        if rest.starts_with(":=") || rest.starts_with('=') || !rest.contains(':') {
            continue;
        }
        out.push(name);
    }
    out
}

fn just_tasks(root: &Path) -> Vec<Task> {
    let Some(text) = ["justfile", "Justfile", ".justfile"].iter().find_map(|n| std::fs::read_to_string(root.join(n)).ok()) else { return Vec::new() };
    just_recipes(&text).into_iter().map(|r| Task { name: format!("just {r}"), cmd: format!("just {r}"), cwd: root.to_path_buf(), source: "just".into() }).collect()
}

/// The task names under a Taskfile's `tasks:`: its keys one level in.
pub fn taskfile_tasks(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut inside = false;
    let mut indent: Option<usize> = None;
    for line in text.lines() {
        let t = line.trim_start();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let depth = line.len() - t.len();
        if depth == 0 {
            inside = t.starts_with("tasks:");
            continue;
        }
        if !inside {
            continue;
        }
        let level = *indent.get_or_insert(depth);
        if depth != level {
            continue;
        }
        // A quoted key may hold a colon ("lint:fix":).
        let key = match t.chars().next() {
            Some(q @ ('"' | '\'')) => t[1..].split_once(q).map(|(k, _)| k),
            _ => t.split_once(':').map(|(k, _)| k.trim()),
        };
        if let Some(key) = key {
            out.push(key.to_string());
        }
    }
    out
}

fn taskfile(root: &Path) -> Vec<Task> {
    let names = ["Taskfile.yml", "Taskfile.yaml", "taskfile.yml", "taskfile.yaml"];
    let Some(text) = names.iter().find_map(|n| std::fs::read_to_string(root.join(n)).ok()) else { return Vec::new() };
    taskfile_tasks(&text).into_iter().map(|t| Task { name: format!("task {t}"), cmd: format!("task {t}"), cwd: root.to_path_buf(), source: "task".into() }).collect()
}

/// Whether a folder holds a Go main package.
fn go_main(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    entries.flatten().any(|e| {
        let p = e.path();
        p.extension().is_some_and(|x| x == "go")
            && !p.to_string_lossy().ends_with("_test.go")
            && std::fs::read_to_string(&p).is_ok_and(|t| t.lines().any(|l| l.trim() == "package main"))
    })
}

/// go build and test of every package, and go run of each main package (the root, cmd/*).
fn go_tasks(root: &Path) -> Vec<Task> {
    if !root.join("go.mod").exists() {
        return Vec::new();
    }
    let task = |name: String| Task { cmd: name.clone(), name, cwd: root.to_path_buf(), source: "go".into() };
    let mut out = vec![task("go build ./...".into()), task("go test ./...".into())];
    if go_main(root) {
        out.push(task("go run .".into()));
    }
    let mut cmds: Vec<String> = std::fs::read_dir(root.join("cmd"))
        .map(|d| d.flatten().filter(|e| go_main(&e.path())).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    cmds.sort();
    out.extend(cmds.into_iter().map(|c| task(format!("go run ./cmd/{c}"))));
    out
}

/// Every task of the project at `root`: config.toml's first, then those its files define.
pub fn discover(root: &Path, user: &[crate::toolbox::UserTask]) -> Vec<Task> {
    let mut out: Vec<Task> = user
        .iter()
        .map(|u| Task {
            name: u.name.clone(),
            cmd: u.cmd.clone(),
            cwd: u.cwd.as_ref().map_or_else(|| root.to_path_buf(), |c| root.join(c)),
            source: "config".into(),
        })
        .collect();
    out.extend(npm_tasks(root));
    out.extend(cargo_tasks(root));
    out.extend(go_tasks(root));
    out.extend(make_tasks(root));
    out.extend(just_tasks(root));
    out.extend(taskfile(root));
    out
}

#[derive(Default)]
pub struct State {
    /// The tasks the picker listed, by index.
    listed: Vec<Task>,
    /// The last task run, for Task: Rerun Last.
    pub last: Option<Task>,
}

impl App {
    /// Space .: the project's tasks.
    pub fn pick_task(&mut self) {
        let tasks = discover(&self.root, &crate::toolbox::user_config().tasks);
        if tasks.is_empty() {
            self.message = Some("No tasks here: no package.json, Cargo.toml, go.mod, Makefile, justfile or Taskfile, and no [[task]] in config.toml".into());
            return;
        }
        let items = tasks
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let detail = if t.name == t.cmd { t.source.clone() } else { format!("{} · {}", t.source, t.cmd) };
                crate::palette::Item { label: t.name.clone(), detail, target: crate::palette::Target::Tool(i.to_string()) }
            })
            .collect();
        self.tasks.listed = tasks;
        self.open_tool_picker(crate::toolbox::Picker::Tasks, items);
    }

    /// Enter in the tasks list.
    pub fn choose_task(&mut self, index: &str) {
        let Some(task) = index.parse::<usize>().ok().and_then(|i| self.tasks.listed.get(i).cloned()) else { return };
        self.run_task(task);
    }

    /// Task: Rerun Last.
    pub fn rerun_task(&mut self) {
        match self.tasks.last.clone() {
            Some(task) => self.run_task(task),
            None => self.pick_task(),
        }
    }

    /// Runs a task in a new terminal tab named after it; an earlier run of the same task
    /// (still running or not) is closed first, so it is restarted rather than doubled.
    pub fn run_task(&mut self, task: Task) {
        if let Some(i) = self.terminals.iter().position(|t| t.task.as_ref().is_some_and(|r| r.name == task.name)) {
            self.close_terminal(i);
        }
        let (rows, cols) = self.terminal_size();
        let run = Run { name: task.name.clone(), cmd: task.cmd.clone(), cwd: task.cwd.clone(), started: Instant::now(), ended: None };
        match crate::terminal::Terminal::start_task(run, rows, cols) {
            Ok(t) => {
                self.terminals.push(t);
                self.terminal_active = self.terminals.len() - 1;
                self.terminal_open = true;
                self.message = Some(format!("Task: {}", task.cmd));
                self.tasks.last = Some(task);
            }
            Err(e) => self.message = Some(format!("Can't start {}: {e}", task.name)),
        }
    }

    /// The last task's state for the status bar: its name, running or its exit code, and time.
    pub fn task_status(&self) -> Option<(String, ratatui::style::Color)> {
        use ratatui::style::Color;
        let name = &self.tasks.last.as_ref()?.name;
        let run = self.terminals.iter().rev().filter_map(|t| t.task.as_ref()).find(|r| &r.name == name)?;
        Some(match run.ended {
            None => (format!("▶ {name} {}", duration(run.started.elapsed())), Color::Yellow),
            Some((0, took)) => (format!("✓ {name} {}", duration(took)), Color::Green),
            Some((code, took)) => (format!("✗ {name} exit {code} {}", duration(took)), Color::Red),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("codeos-tasks-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn names(tasks: &[Task]) -> Vec<String> {
        tasks.iter().map(|t| format!("{} = {}", t.name, t.cmd)).collect()
    }

    #[test]
    fn finds_scripts_cargo_go_make_and_config_tasks() {
        let d = dir("all");
        std::fs::write(d.join("package.json"), r#"{"scripts": {"dev": "vite", "build": "vite build"}}"#).unwrap();
        std::fs::write(d.join("pnpm-lock.yaml"), "").unwrap();
        std::fs::write(d.join("Cargo.toml"), "[package]\nname = \"x\"\n[[bin]]\nname = \"tool\"\npath = \"src/tool.rs\"\n").unwrap();
        std::fs::write(d.join("go.mod"), "module x\n").unwrap();
        std::fs::write(d.join("main.go"), "package main\nfunc main() {}\n").unwrap();
        std::fs::create_dir_all(d.join("cmd/worker")).unwrap();
        std::fs::write(d.join("cmd/worker/main.go"), "package main\n").unwrap();
        std::fs::write(d.join("Makefile"), ".PHONY: lint\nlint:\n\t./lint\n").unwrap();
        let user = [crate::toolbox::UserTask { name: "serve".into(), cmd: "./serve".into(), cwd: Some("web".into()) }];
        let tasks = discover(&d, &user);
        assert_eq!(
            names(&tasks),
            [
                "serve = ./serve",
                "build = pnpm run build",
                "dev = pnpm run dev",
                "cargo build = cargo build",
                "cargo test = cargo test",
                "cargo run = cargo run",
                "cargo clippy = cargo clippy --all-targets",
                "cargo run --bin tool = cargo run --bin tool",
                "go build ./... = go build ./...",
                "go test ./... = go test ./...",
                "go run . = go run .",
                "go run ./cmd/worker = go run ./cmd/worker",
                "make lint = make lint",
            ]
        );
        assert_eq!(tasks[0].cwd, d.join("web"));
        // bun's lockfile picks bun.
        std::fs::remove_file(d.join("pnpm-lock.yaml")).unwrap();
        std::fs::write(d.join("bun.lock"), "").unwrap();
        assert_eq!(npm_tasks(&d)[0].cmd, "bun run build");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn justfile_recipes_and_taskfile_tasks() {
        let just = "set shell := [\"bash\", \"-c\"]\nversion := \"1\"\nalias b := build\n\n# Build it\nbuild target='x':\n    cargo build\n\n@test: build\n    cargo test\n_hidden:\n    true\n[private]\nhelper:\n    true\n";
        assert_eq!(just_recipes(just), ["build", "test"]);
        let taskfile = "version: '3'\n\nvars:\n  X: 1\n\ntasks:\n  build:\n    cmds:\n      - go build\n  \"lint:fix\":\n    cmds: [x]\n  test:\n    deps: [build]\n";
        assert_eq!(taskfile_tasks(taskfile), ["build", "lint:fix", "test"]);
    }

    #[test]
    fn durations_read_well() {
        assert_eq!(duration(Duration::from_millis(850)), "850 ms");
        assert_eq!(duration(Duration::from_millis(4200)), "4.2 s");
        assert_eq!(duration(Duration::from_secs(185)), "3m 05s");
    }
}
