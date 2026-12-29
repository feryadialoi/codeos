//! Run Test: runs the test under the cursor, or the file's tests, with the project's own
//! test tool, and shows the output in a Test Results panel under the Editors.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};

use crate::app::App;
use crate::syntax::Language;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    /// The test the cursor is in.
    Here,
    /// Every test in the file.
    File,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Running,
    Passed,
    Failed(i32),
}

pub struct TestRun {
    /// What ran, for the panel title and Rerun.
    pub label: String,
    pub command: String,
    pub root: PathBuf,
    pub lines: Vec<String>,
    pub status: Status,
    /// Lines scrolled up from the bottom.
    pub scroll: usize,
    /// The file and its revision the test lens belongs to, when a test of it was run.
    pub file: Option<(PathBuf, u64)>,
    child: Option<Child>,
    rx: Option<Receiver<Option<String>>>,
}

impl Drop for TestRun {
    fn drop(&mut self) {
        if let Some(c) = self.child.as_mut() {
            // sh and everything under it, such as the servers a Playwright run started.
            crate::proctree::stop(c);
        }
    }
}

/// Puts a value in single quotes for `sh`.
pub(crate) fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The project's Python as shell words (`uv run python` or its interpreter's path).
fn python_words(root: &Path) -> String {
    let word = |w: String| if w.chars().all(|c| c.is_alphanumeric() || "/._-+@:".contains(c)) { w } else { quote(&w) };
    crate::python::project_env(root).run_python().into_iter().map(word).collect::<Vec<_>>().join(" ")
}

/// For a failed pytest run whose output says pytest is missing: how to install it into the
/// project's environment.
pub(crate) fn missing_pytest(root: &Path, output: &str) -> Option<String> {
    output.contains("No module named pytest").then(|| format!("pytest is not installed in this environment: {}", crate::python::project_env(root).install_hint("pytest")))
}

/// The name after `fn ` (Rust) or `func ` (Go), if the line declares one.
pub(crate) fn declared(line: &str, keyword: &str) -> Option<String> {
    let at = line.find(&format!("{keyword} "))?;
    // Only a declaration: what comes before is visibility or async, not code.
    let before = line[..at].trim();
    if !before.split_whitespace().all(|w| matches!(w, "pub" | "pub(crate)" | "async" | "unsafe" | "const" | "def")) {
        return None;
    }
    let rest = &line[at + keyword.len() + 1..];
    let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    (!name.is_empty() && rest[name.len()..].trim_start().starts_with(['(', '<'])).then_some(name)
}

/// The function at or above `line`, if it is a test (`#[test]`, `#[tokio::test]`, ...).
pub fn rust_test(lines: &[&str], line: usize) -> Option<String> {
    for i in (0..=line.min(lines.len().saturating_sub(1))).rev() {
        let Some(name) = declared(lines[i], "fn") else { continue };
        // Only the attributes and doc comments directly on this function.
        let attrs = lines[..i]
            .iter()
            .rev()
            .map(|l| l.trim())
            .take_while(|l| l.starts_with("#[") || l.starts_with("//"))
            .any(|l| l.starts_with("#[") && l.contains("test"));
        return attrs.then_some(name);
    }
    None
}

pub fn go_test(lines: &[&str], line: usize) -> Option<String> {
    for i in (0..=line.min(lines.len().saturating_sub(1))).rev() {
        let Some(name) = declared(lines[i], "func") else { continue };
        return name.starts_with("Test").then_some(name);
    }
    None
}

/// `Class::test_name` or `test_name` for the def at or above the cursor.
pub fn python_test(lines: &[&str], line: usize) -> Option<String> {
    let indent = |l: &str| l.len() - l.trim_start().len();
    for i in (0..=line.min(lines.len().saturating_sub(1))).rev() {
        let l = lines[i].trim_start();
        let Some(rest) = l.strip_prefix("def ").or_else(|| l.strip_prefix("async def ")) else { continue };
        let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        if !name.starts_with("test") {
            return None;
        }
        let depth = indent(lines[i]);
        if depth > 0 {
            for j in (0..i).rev() {
                let c = lines[j];
                if !c.trim().is_empty() && indent(c) < depth {
                    if let Some(class) = c.trim_start().strip_prefix("class ") {
                        let class: String = class.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                        return Some(format!("{class}::{name}"));
                    }
                    break;
                }
            }
        }
        return Some(name);
    }
    None
}

/// The name in `it("...")`, `test("...")` or `describe("...")` at or above the cursor.
pub(crate) fn js_test(lines: &[&str], line: usize) -> Option<String> {
    for i in (0..=line.min(lines.len().saturating_sub(1))).rev() {
        let l = lines[i].trim_start();
        for call in ["it(", "test(", "describe(", "it.only(", "test.only("] {
            if let Some(rest) = l.strip_prefix(call) {
                let q = rest.chars().next()?;
                if !matches!(q, '"' | '\'' | '`') {
                    continue;
                }
                let body = &rest[1..];
                return body.find(q).map(|end| body[..end].to_string());
            }
        }
    }
    None
}

/// Robot Framework on `files` through the project's Python, one test when `test` is given.
/// Its output.xml, log.html and report.html go to a temporary folder, not the project.
pub(crate) fn robot_command(root: &Path, files: &[String], test: Option<&str>) -> String {
    let mut command = format!("{} -m robot --consolecolors off --console verbose --outputdir \"${{TMPDIR:-/tmp}}/codeos-robot\"", python_words(root));
    if let Some(name) = test {
        command.push_str(&format!(" --test {}", quote(name)));
    }
    for f in files {
        command.push_str(&format!(" {}", quote(f)));
    }
    command
}

/// The project's Karate runner: the test class under src/test/java that runs Karate
/// (`Runner.path(...)`, `@Karate.Test`), one that runs in parallel first. Its simple name.
pub(crate) fn karate_runner(root: &Path) -> Option<String> {
    fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, found);
            } else if p.extension().is_some_and(|x| x == "java") {
                found.push(p);
            }
        }
    }
    let mut files = Vec::new();
    walk(&root.join("src/test/java"), &mut files);
    files.sort();
    let mut runners: Vec<(bool, String)> = files
        .iter()
        .filter_map(|p| {
            let text = std::fs::read_to_string(p).ok()?;
            let karate = text.contains("com.intuit.karate") || text.contains("io.karatelabs");
            let runs = text.contains("Runner.") || text.contains("Karate.Test") || text.contains("Karate.run");
            let name = p.file_stem()?.to_string_lossy().into_owned();
            (karate && runs).then(|| (!text.contains(".parallel("), name))
        })
        .collect();
    runners.sort_by_key(|r| r.0);
    runners.into_iter().next().map(|r| r.1)
}

/// Karate on `targets` (feature files, or `file:line` for one scenario): through Maven and
/// the project's runner class, with karate.options naming the targets so the runner's own
/// tags (`~@ignore`) still apply to whole files; else the standalone `karate` command.
pub(crate) fn karate_command(root: &Path, targets: &[String]) -> Result<String, String> {
    if root.join("pom.xml").is_file() {
        let runner = karate_runner(root).ok_or("No Karate runner class in src/test/java: a JUnit test that calls Runner.path(...) or has @Karate.Test")?;
        let mvn = if root.join("mvnw").is_file() { "./mvnw" } else { "mvn" };
        return Ok(format!("{mvn} -q test -Dtest={runner} -Dsurefire.failIfNoSpecifiedTests=false -Dkarate.options={}", quote(&targets.join(" "))));
    }
    if crate::lsp::which("karate").is_some() {
        return Ok(format!("karate {}", targets.iter().map(|t| quote(t)).collect::<Vec<_>>().join(" ")));
    }
    Err("Can't run Karate here: no pom.xml (Maven) in the project and no karate command on PATH".into())
}

/// The tests/ target a Rust file belongs to, and its module in there or in the crate
/// (`a::b::`, empty for a crate's own file). src/a/b.rs is module a::b. tests/foo.rs is the
/// target foo, and so is tests/foo/main.rs; the other files in tests/foo/ are modules of it.
/// A file in a folder that is no target (tests/common/mod.rs) has none: any target may use it.
pub(crate) fn rust_target(root: &Path, rel: &Path) -> (Option<String>, String) {
    let module = |rel: &Path| {
        let m = rel.with_extension("").to_string_lossy().replace('/', "::");
        let m = m.strip_suffix("::mod").unwrap_or(&m);
        if matches!(m, "main" | "lib") { String::new() } else { format!("{m}::") }
    };
    let Ok(inside) = rel.strip_prefix("tests") else {
        return (None, module(rel.strip_prefix("src").unwrap_or(rel)));
    };
    let mut parts = inside.components();
    let first = parts.next().map(|c| c.as_os_str().to_string_lossy().to_string()).unwrap_or_default();
    let rest = parts.as_path();
    if rest.as_os_str().is_empty() {
        return (Some(first.trim_end_matches(".rs").to_string()), String::new());
    }
    let tests = root.join("tests");
    if tests.join(&first).join("main.rs").is_file() || tests.join(format!("{first}.rs")).is_file() {
        return (Some(first), module(rest));
    }
    (None, module(inside))
}

/// The shell command that runs the tests, and a label for it. `rel` is the file's path
/// inside `root`.
pub fn command(language: Language, root: &Path, rel: &Path, text: &str, line: usize, scope: Scope) -> Result<(String, String), String> {
    let lines: Vec<&str> = text.lines().collect();
    let file = rel.to_string_lossy().to_string();
    let none_here = || "No test at the cursor. Run File Tests runs the whole file.".to_string();
    match language {
        Language::Rust => {
            let (target, module) = rust_target(root, rel);
            let target = target.map(|t| format!(" --test {t}")).unwrap_or_default();
            match scope {
                Scope::Here => {
                    let name = rust_test(&lines, line).ok_or_else(none_here)?;
                    // A test's path has its own module (vim::tests::adds), so filter by name.
                    Ok((format!("cargo test{target} {}", quote(&name)), name))
                }
                Scope::File => {
                    let filter = if module.is_empty() { String::new() } else { format!(" {}", quote(&module)) };
                    Ok((format!("cargo test{target}{filter}"), file))
                }
            }
        }
        Language::Go => {
            let dir = rel.parent().map(|d| d.to_string_lossy().to_string()).unwrap_or_default();
            let pkg = if dir.is_empty() { "./".to_string() } else { format!("./{dir}") };
            match scope {
                Scope::Here => {
                    let name = go_test(&lines, line).ok_or_else(none_here)?;
                    Ok((format!("go test {pkg} -v -run {}", quote(&format!("^{name}$"))), name))
                }
                Scope::File => {
                    let names: Vec<String> = lines.iter().filter_map(|l| declared(l, "func")).filter(|n| n.starts_with("Test")).collect();
                    if names.is_empty() {
                        return Err(format!("No Test functions in {file}"));
                    }
                    Ok((format!("go test {pkg} -v -run {}", quote(&format!("^({})$", names.join("|")))), file))
                }
            }
        }
        Language::Python => match scope {
            Scope::Here => {
                let name = python_test(&lines, line).ok_or_else(none_here)?;
                Ok((format!("{} -m pytest -q {}", python_words(root), quote(&format!("{file}::{name}"))), name))
            }
            Scope::File => Ok((format!("{} -m pytest -q {}", python_words(root), quote(&file)), file)),
        },
        Language::JavaScript | Language::TypeScript | Language::Tsx => {
            // The runner whose config includes the file (vitest, Playwright, bun, jest), through
            // the project's own package.json script for it when there is one.
            let runner = crate::jsrunner::runner_for(root, rel)?;
            match scope {
                Scope::Here => {
                    let name = js_test(&lines, line).ok_or_else(none_here)?;
                    Ok((crate::jsrunner::command(root, runner, &file, Some(&name)), name))
                }
                Scope::File => Ok((crate::jsrunner::command(root, runner, &file, None), file)),
            }
        }
        Language::Makefile => {
            // make runs in the file's folder; a file other than make's default names is -f.
            let mut make = String::from("make");
            if let Some(dir) = rel.parent().filter(|d| !d.as_os_str().is_empty()) {
                make.push_str(&format!(" -C {}", quote(&dir.to_string_lossy())));
            }
            let name = rel.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if !matches!(name.as_str(), "Makefile" | "makefile" | "GNUmakefile") {
                make.push_str(&format!(" -f {}", quote(&name)));
            }
            match scope {
                Scope::Here => {
                    let rules = crate::syntax::make_rules(text);
                    let (_, _, target) = rules
                        .into_iter()
                        .find(|(first, last, _)| (*first..=*last).contains(&line))
                        .ok_or_else(|| "No target at the cursor. Run File Tests runs the default goal.".to_string())?;
                    Ok((format!("{make} {}", quote(&target)), target))
                }
                Scope::File => Ok((make, file)),
            }
        }
        Language::Robot => match scope {
            Scope::Here => {
                let (name, ..) = crate::robot::tests(text).into_iter().rev().find(|(_, first, last)| *first <= line && line <= *last).ok_or_else(none_here)?;
                Ok((robot_command(root, std::slice::from_ref(&file), Some(&name)), name))
            }
            Scope::File => {
                if crate::robot::tests(text).is_empty() {
                    return Err(format!("No test cases or tasks in {file}"));
                }
                Ok((robot_command(root, std::slice::from_ref(&file), None), file))
            }
        },
        Language::Gherkin => match scope {
            Scope::Here => {
                let (name, heading, _) = crate::gherkin::scenarios(text).into_iter().find(|(_, first, last)| *first <= line && line <= *last).ok_or_else(none_here)?;
                // Karate runs the scenario whose heading is on that line, every Examples row of an outline.
                Ok((karate_command(root, &[format!("{file}:{}", heading + 1)])?, name))
            }
            Scope::File => Ok((karate_command(root, std::slice::from_ref(&file))?, file)),
        },
        other => Err(format!("Run Test does not know {} yet", other.name())),
    }
}

impl TestRun {
    pub fn start(label: String, command: String, root: PathBuf) -> TestRun {
        let mut run = TestRun { label, command, root, lines: Vec::new(), status: Status::Running, scroll: 0, file: None, child: None, rx: None };
        run.lines.push(format!("$ {}", run.command));
        let child = Command::new("sh")
            .arg("-c")
            // Both streams in one, in order.
            .arg(format!("exec 2>&1; {}", run.command))
            .current_dir(&run.root)
            .env("CARGO_TERM_COLOR", "never")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn();
        match child {
            Ok(mut child) => {
                let (tx, rx) = channel();
                if let Some(out) = child.stdout.take() {
                    std::thread::spawn(move || {
                        for line in BufReader::new(out).lines().map_while(Result::ok) {
                            if tx.send(Some(line)).is_err() {
                                return;
                            }
                        }
                        let _ = tx.send(None);
                    });
                }
                run.child = Some(child);
                run.rx = Some(rx);
            }
            Err(e) => {
                run.lines.push(format!("Could not start: {e}"));
                run.status = Status::Failed(-1);
            }
        }
        run
    }

    /// Takes new output; returns whether anything changed.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else { return false };
        let mut changed = false;
        let mut ended = false;
        while let Ok(msg) = rx.try_recv() {
            changed = true;
            match msg {
                Some(line) => self.lines.push(line),
                None => ended = true,
            }
        }
        if ended {
            self.rx = None;
            if let Some(mut child) = self.child.take() {
                let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
                self.status = if code == 0 { Status::Passed } else { Status::Failed(code) };
                if code != 0
                    && let Some(hint) = missing_pytest(&self.root, &self.lines.join("\n"))
                {
                    self.lines.push(hint);
                }
            }
        }
        // Keep the last 5000 lines.
        if self.lines.len() > 5000 {
            self.lines.drain(..self.lines.len() - 5000);
        }
        changed
    }
}

impl App {
    pub fn run_test(&mut self, scope: Scope) {
        // In an .http or .sql file, Space t sends the request or runs the statement.
        if scope == Scope::Here && self.tool_run_here() {
            return;
        }
        let Some(e) = self.current() else { return };
        let Some(path) = e.file.path.clone() else {
            self.message = Some("Save the file first to run its tests".into());
            return;
        };
        let Some(language) = e.file.language else {
            self.message = Some("Run Test does not know this file's language".into());
            return;
        };
        let line = e.line_of(e.cursor);
        let text = e.file.text.to_string();
        let root = crate::cli::project_root(&path);
        let rel = path.strip_prefix(&root).unwrap_or(&path).to_path_buf();
        match command(language, &root, &rel, &text, line, scope) {
            Ok((cmd, label)) => {
                // Unsaved edits would not be in the run.
                if self.tabs.iter().any(|t| t.file.is_dirty()) {
                    self.save_all();
                }
                let revision = self.current().map_or(0, |e| e.file.revision());
                let mut run = TestRun::start(label, cmd, root);
                run.file = Some((path, revision));
                self.test = Some(run);
            }
            Err(msg) => self.message = Some(msg),
        }
    }

    pub fn rerun_test(&mut self) {
        match self.test.as_ref() {
            Some(t) => {
                let (label, cmd, root, file) = (t.label.clone(), t.command.clone(), t.root.clone(), t.file.clone());
                self.save_all();
                let mut run = TestRun::start(label, cmd, root);
                run.file = file;
                self.test = Some(run);
            }
            None => self.run_test(Scope::Here),
        }
    }

    pub fn test_poll(&mut self) -> bool {
        self.test.as_mut().is_some_and(TestRun::poll)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn make_runs_the_target_the_cursor_is_in() {
        let src = "all: app\n\t@echo hi\n\ntest:\n\t./run\n";
        let cmd = |rel: &str, line, scope| command(Language::Makefile, Path::new("/p"), Path::new(rel), src, line, scope);
        assert_eq!(cmd("Makefile", 4, Scope::Here), Ok(("make 'test'".into(), "test".into())));
        assert_eq!(cmd("web/Makefile", 1, Scope::Here), Ok(("make -C 'web' 'all'".into(), "all".into())));
        assert_eq!(cmd("build/rules.mk", 0, Scope::Here), Ok(("make -C 'build' -f 'rules.mk' 'all'".into(), "all".into())));
        assert_eq!(cmd("Makefile", 0, Scope::File), Ok(("make".into(), "Makefile".into())));
        assert!(cmd("Makefile", 2, Scope::Here).is_err());
    }

    const RUST: &str = "fn helper() {}\n\n#[test]\nfn adds() {\n    assert_eq!(1, 1);\n}\n";

    #[test]
    fn a_rust_test_in_a_folder_runs_in_its_target() {
        let root = std::env::temp_dir().join(format!("codeos-testrun-folders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for file in ["tests/resume.rs", "tests/resume/discord.rs", "tests/acp/main.rs", "tests/acp/editor/mod.rs", "tests/common/mod.rs"] {
            std::fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
            std::fs::write(root.join(file), RUST).unwrap();
        }
        let run = |rel: &str, scope| command(Language::Rust, &root, Path::new(rel), RUST, 4, scope).unwrap().0;
        assert_eq!(run("tests/resume.rs", Scope::Here), "cargo test --test resume 'adds'");
        assert_eq!(run("tests/resume.rs", Scope::File), "cargo test --test resume");
        assert_eq!(run("tests/resume/discord.rs", Scope::Here), "cargo test --test resume 'adds'");
        assert_eq!(run("tests/resume/discord.rs", Scope::File), "cargo test --test resume 'discord::'");
        assert_eq!(run("tests/acp/main.rs", Scope::Here), "cargo test --test acp 'adds'");
        assert_eq!(run("tests/acp/main.rs", Scope::File), "cargo test --test acp");
        assert_eq!(run("tests/acp/editor/mod.rs", Scope::File), "cargo test --test acp 'editor::'");
        // Shared by the targets, and none itself.
        assert_eq!(run("tests/common/mod.rs", Scope::Here), "cargo test 'adds'");
        assert_eq!(run("tests/common/mod.rs", Scope::File), "cargo test 'common::'");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn finds_the_test_under_the_cursor() {
        let root = Path::new("/p");
        let (cmd, name) = command(Language::Rust, root, Path::new("src/vim.rs"), RUST, 4, Scope::Here).unwrap();
        assert_eq!(name, "adds");
        assert_eq!(cmd, "cargo test 'adds'");
        assert!(command(Language::Rust, root, Path::new("src/vim.rs"), RUST, 0, Scope::Here).is_err());
        let below = "#[test]\nfn adds() {}\nfn main() {}\n";
        assert!(command(Language::Rust, root, Path::new("src/main.rs"), below, 2, Scope::Here).is_err());
        let (cmd, _) = command(Language::Rust, root, Path::new("src/vim.rs"), RUST, 0, Scope::File).unwrap();
        assert_eq!(cmd, "cargo test 'vim::'");
        let (cmd, _) = command(Language::Rust, root, Path::new("tests/api.rs"), RUST, 4, Scope::Here).unwrap();
        assert_eq!(cmd, "cargo test --test api 'adds'");

        let go = "package x\n\nfunc TestA(t *testing.T) {\n\tt.Log()\n}\n\nfunc TestB(t *testing.T) {}\n";
        let (cmd, _) = command(Language::Go, root, Path::new("pkg/a_test.go"), go, 3, Scope::Here).unwrap();
        assert_eq!(cmd, "go test ./pkg -v -run '^TestA$'");
        let (cmd, _) = command(Language::Go, root, Path::new("a_test.go"), go, 0, Scope::File).unwrap();
        assert_eq!(cmd, "go test ./ -v -run '^(TestA|TestB)$'");

        let py = "class TestMath:\n    def test_add(self):\n        assert 1\n";
        let (cmd, _) = command(Language::Python, root, Path::new("t/test_m.py"), py, 2, Scope::Here).unwrap();
        assert!(cmd.ends_with(" -m pytest -q 't/test_m.py::TestMath::test_add'"), "{cmd}");

        // A project with its own .venv runs pytest with that interpreter.
        if std::env::var_os("VIRTUAL_ENV").is_none() {
            let dir = std::env::temp_dir().join(format!("codeos-testrun-venv-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join(".venv/bin")).unwrap();
            std::fs::write(dir.join(".venv/bin/python"), "").unwrap();
            std::fs::write(dir.join(".venv/pyvenv.cfg"), "home = /usr/bin\n").unwrap();
            let (cmd, _) = command(Language::Python, &dir, Path::new("t/test_m.py"), py, 2, Scope::File).unwrap();
            assert_eq!(cmd, format!("{}/.venv/bin/python -m pytest -q 't/test_m.py'", dir.display()));
            let hint = missing_pytest(&dir, "/x/python: No module named pytest").unwrap();
            assert!(hint.starts_with("pytest is not installed in this environment: ") && hint.ends_with("-m pip install pytest"), "{hint}");
            std::fs::remove_dir_all(&dir).unwrap();
        }

        let js = "describe(\"math\", () => {\n  it('adds two', () => {\n    expect(1).toBe(1)\n  })\n})\n";
        let (cmd, _) = command(Language::TypeScript, root, Path::new("a.test.ts"), js, 2, Scope::Here).unwrap();
        assert_eq!(cmd, "npx jest 'a.test.ts' -t 'adds two'");

        // A Bun project: bun test, with the file as a path.
        let bun_root = std::env::temp_dir().join(format!("codeos-bun-{}", std::process::id()));
        std::fs::create_dir_all(&bun_root).unwrap();
        std::fs::write(bun_root.join("bun.lock"), "{}").unwrap();
        let (cmd, _) = command(Language::TypeScript, &bun_root, Path::new("a.test.ts"), js, 2, Scope::Here).unwrap();
        assert_eq!(cmd, "bun test './a.test.ts' -t 'adds two'");
        let _ = std::fs::remove_dir_all(&bun_root);
    }
}
