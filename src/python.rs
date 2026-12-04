//! A Python project's interpreter: which Python runs its tests, debugger, language server,
//! tools and terminal. Looked for in this order: `[python] interpreter` in config.toml (or
//! the one picked with Python: Select Interpreter), `$VIRTUAL_ENV`, the project's `.venv`,
//! `venv`, then `python3` on PATH. A uv project (uv.lock, or `[tool.uv]` in pyproject.toml)
//! runs its commands through `uv run`, which creates and syncs `.venv` first.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Where the interpreter came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// `[python] interpreter` in config.toml, or Python: Select Interpreter.
    Chosen,
    /// `$VIRTUAL_ENV`, an environment activated in the shell CodeOS started from.
    Activated,
    /// A virtual environment in the project (`.venv`, `venv`).
    Project,
    /// No environment: `python3` from PATH.
    System,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Env {
    /// The interpreter. For a uv project whose `.venv` does not exist yet, the path it will
    /// have once `uv run` or `uv sync` creates it.
    pub python: PathBuf,
    /// The environment's folder (the one with bin/ in it), when the interpreter is in one.
    pub venv: Option<PathBuf>,
    pub source: Source,
    /// A uv project: commands run through `uv run`.
    pub uv: bool,
}

/// The environment folders looked for in a project, in order.
pub const PROJECT_VENVS: &[&str] = &[".venv", "venv"];

/// Whether `root` is a uv project: uv.lock, or a `[tool.uv]` table in pyproject.toml.
pub fn is_uv_project(root: &Path) -> bool {
    root.join("uv.lock").is_file()
        || std::fs::read_to_string(root.join("pyproject.toml"))
            .is_ok_and(|t| t.lines().any(|l| l.trim_start().starts_with("[tool.uv")))
}

/// The interpreter inside an environment folder.
pub fn venv_python(venv: &Path) -> PathBuf {
    if cfg!(windows) { venv.join("Scripts/python.exe") } else { venv.join("bin/python") }
}

/// The environment folder an interpreter is in (`<venv>/bin/python` with a pyvenv.cfg).
pub fn venv_of(python: &Path) -> Option<PathBuf> {
    let venv = python.parent()?.parent()?;
    venv.join("pyvenv.cfg").is_file().then(|| venv.to_path_buf())
}

/// The project's interpreter, `chosen` being config.toml's `[python] interpreter` or the
/// one picked for this project (relative to the project when not absolute).
pub fn find(root: &Path, chosen: Option<&Path>) -> Env {
    let uv = is_uv_project(root);
    if let Some(c) = chosen {
        let python = if c.is_absolute() { c.to_path_buf() } else { root.join(c) };
        // A folder means the environment in it.
        let python = if python.is_dir() { venv_python(&python) } else { python };
        return Env { venv: venv_of(&python), python, source: Source::Chosen, uv };
    }
    if let Some(v) = std::env::var_os("VIRTUAL_ENV").map(PathBuf::from).filter(|v| venv_python(v).is_file()) {
        return Env { python: venv_python(&v), venv: Some(v), source: Source::Activated, uv };
    }
    // uv puts the project's environment where UV_PROJECT_ENVIRONMENT says, else .venv.
    let uv_venv = uv.then(|| match std::env::var_os("UV_PROJECT_ENVIRONMENT").map(PathBuf::from) {
        Some(p) if p.is_absolute() => p,
        Some(p) => root.join(p),
        None => root.join(".venv"),
    });
    let found = uv_venv.iter().cloned().chain(PROJECT_VENVS.iter().map(|d| root.join(d))).find(|v| venv_python(v).is_file());
    if let Some(v) = found {
        return Env { python: venv_python(&v), venv: Some(v), source: Source::Project, uv };
    }
    if let Some(v) = uv_venv {
        // Not created yet: `uv run` makes it on the first run.
        return Env { python: venv_python(&v), venv: Some(v), source: Source::Project, uv };
    }
    let python = crate::lsp::which("python3").unwrap_or_else(|| PathBuf::from("python3"));
    Env { python, venv: None, source: Source::System, uv }
}

/// The interpreters chosen per project (config.toml's `[python] interpreter` applies to
/// every project; Python: Select Interpreter sets one for a project). Set at startup and
/// when the user picks one; read by every part that runs Python.
/// config.toml's interpreter, and the ones picked per project.
type Chosen = (Option<PathBuf>, std::collections::HashMap<PathBuf, PathBuf>);
static CHOSEN: std::sync::Mutex<Option<Chosen>> = std::sync::Mutex::new(None);

/// Sets config.toml's `[python] interpreter` (None when it is not set).
pub fn set_configured(python: Option<PathBuf>) {
    let mut c = CHOSEN.lock().unwrap_or_else(|e| e.into_inner());
    c.get_or_insert_with(Default::default).0 = python;
}

/// Sets (Some) or clears (None) the interpreter picked for one project.
pub fn set_chosen(root: &Path, python: Option<PathBuf>) {
    let mut c = CHOSEN.lock().unwrap_or_else(|e| e.into_inner());
    let map = &mut c.get_or_insert_with(Default::default).1;
    match python {
        Some(p) => map.insert(root.to_path_buf(), p),
        None => map.remove(root),
    };
}

/// The project's interpreter: the one picked for it, else config.toml's, else found (see
/// `find`). Every part that runs Python asks this.
pub fn project_env(root: &Path) -> Env {
    let chosen = {
        let c = CHOSEN.lock().unwrap_or_else(|e| e.into_inner());
        c.as_ref().and_then(|(configured, map)| map.get(root).cloned().or_else(|| configured.clone()))
    };
    find(root, chosen.as_deref())
}

impl Env {
    /// The command that runs Python in this project, as a shell word list: `uv run python`
    /// in a uv project, else the interpreter itself.
    pub fn run_python(&self) -> Vec<String> {
        if self.uv && self.source != Source::Chosen && crate::lsp::which("uv").is_some() {
            vec!["uv".into(), "run".into(), "python".into()]
        } else {
            vec![self.python.to_string_lossy().into_owned()]
        }
    }

    /// The environment's bin folder, where its tools (pytest, ruff, mypy ...) are.
    pub fn bin(&self) -> Option<PathBuf> {
        let v = self.venv.as_ref()?;
        Some(if cfg!(windows) { v.join("Scripts") } else { v.join("bin") })
    }

    /// Whether the interpreter exists yet (a uv project's .venv may not).
    pub fn exists(&self) -> bool {
        self.python.is_file() || (self.source == Source::System && crate::lsp::which("python3").is_some())
    }

    /// A short name for the status bar: `.venv`, `venv`, `uv`, the activated environment's
    /// folder name, or `system`.
    pub fn label(&self) -> String {
        let name = self.venv.as_ref().and_then(|v| v.file_name()).map(|n| n.to_string_lossy().into_owned());
        match (self.source, name) {
            (Source::System, _) => "system".into(),
            (_, Some(n)) if self.uv => format!("uv {n}"),
            (_, Some(n)) => n,
            (_, None) => self.python.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        }
    }

    /// The interpreter's version, as "3.12.4". None when it does not run.
    pub fn version(&self) -> Option<String> {
        let out = Command::new(&self.python).arg("--version").output().ok()?;
        let text = String::from_utf8_lossy(if out.stdout.is_empty() { &out.stderr } else { &out.stdout }).to_string();
        text.trim().strip_prefix("Python ").map(|v| v.to_string())
    }

    /// How to install a package into this environment, for messages: `uv add --dev pytest`
    /// in a uv project, else the interpreter's pip.
    pub fn install_hint(&self, package: &str) -> String {
        if self.uv {
            format!("uv add --dev {package}")
        } else if self.venv.is_some() {
            format!("{} -m pip install {package}", self.python.display())
        } else {
            format!("python3 -m pip install --user {package}")
        }
    }

    /// The environment variables of an activated environment: VIRTUAL_ENV and PATH with
    /// its bin folder first. Empty without an environment.
    pub fn activate_env(&self) -> Vec<(String, String)> {
        let (Some(venv), Some(bin)) = (self.venv.as_ref(), self.bin()) else { return Vec::new() };
        if !bin.is_dir() {
            return Vec::new();
        }
        let path = std::env::var_os("PATH").unwrap_or_default();
        let joined = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path))).unwrap_or(path);
        vec![("VIRTUAL_ENV".into(), venv.to_string_lossy().into_owned()), ("PATH".into(), joined.to_string_lossy().into_owned())]
    }

    /// A program from the environment's bin folder, when it is there.
    pub fn tool(&self, program: &str) -> Option<PathBuf> {
        let p = self.bin()?.join(program);
        p.is_file().then_some(p)
    }
}

/// Whether a project looks like Python: pyproject.toml, setup.py, requirements.txt,
/// uv.lock, or an environment folder.
pub fn is_python_project(root: &Path) -> bool {
    ["pyproject.toml", "setup.py", "setup.cfg", "requirements.txt", "uv.lock", "Pipfile"].iter().any(|f| root.join(f).is_file())
        || PROJECT_VENVS.iter().any(|d| venv_python(&root.join(d)).is_file())
}

/// The interpreters to offer in Python: Select Interpreter: the project's environments,
/// the activated one, and the Pythons on PATH (and uv's, when uv is installed).
pub fn candidates(root: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut add = |p: PathBuf| {
        if p.is_file() && !out.contains(&p) {
            out.push(p);
        }
    };
    for d in PROJECT_VENVS {
        add(venv_python(&root.join(d)));
    }
    if let Some(v) = std::env::var_os("VIRTUAL_ENV") {
        add(venv_python(Path::new(&v)));
    }
    for name in ["python3", "python3.14", "python3.13", "python3.12", "python3.11", "python3.10"] {
        if let Some(p) = crate::lsp::which(name) {
            add(p);
        }
    }
    if crate::lsp::which("uv").is_some()
        && let Ok(o) = Command::new("uv").args(["python", "list", "--only-installed", "--output-format", "json"]).output()
        && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&o.stdout)
    {
        for p in v.as_array().into_iter().flatten().filter_map(|e| e["path"].as_str()) {
            add(PathBuf::from(p));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("codeos-python-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn fake_venv(dir: &Path) {
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin/python"), "").unwrap();
        std::fs::write(dir.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
    }

    #[test]
    fn a_project_venv_is_found_and_a_chosen_one_wins() {
        // SAFETY of the env read: VIRTUAL_ENV may be set where the tests run; skip then.
        if std::env::var_os("VIRTUAL_ENV").is_some() {
            return;
        }
        let root = project("venv");
        fake_venv(&root.join(".venv"));
        let env = find(&root, None);
        assert_eq!(env.python, root.join(".venv/bin/python"));
        assert_eq!((env.source, env.uv, env.label()), (Source::Project, false, ".venv".to_string()));
        assert_eq!(env.run_python(), vec![root.join(".venv/bin/python").to_string_lossy().to_string()]);
        assert!(env.install_hint("pytest").ends_with(".venv/bin/python -m pip install pytest"));
        fake_venv(&root.join("other"));
        let chosen = find(&root, Some(Path::new("other")));
        assert_eq!((chosen.python, chosen.source), (root.join("other/bin/python"), Source::Chosen));
    }

    #[test]
    fn a_uv_project_runs_through_uv_even_before_its_venv_exists() {
        if std::env::var_os("VIRTUAL_ENV").is_some() || std::env::var_os("UV_PROJECT_ENVIRONMENT").is_some() {
            return;
        }
        let root = project("uv");
        std::fs::write(root.join("pyproject.toml"), "[project]\nname = \"x\"\n\n[tool.uv]\ndev-dependencies = []\n").unwrap();
        assert!(is_uv_project(&root));
        let env = find(&root, None);
        assert!(env.uv);
        assert_eq!(env.python, root.join(".venv/bin/python"));
        assert!(!env.exists());
        assert_eq!(env.label(), "uv .venv");
        assert_eq!(env.install_hint("pytest"), "uv add --dev pytest");
        if crate::lsp::which("uv").is_some() {
            assert_eq!(env.run_python(), ["uv", "run", "python"]);
        }
    }

    #[test]
    fn no_environment_is_the_system_python() {
        if std::env::var_os("VIRTUAL_ENV").is_some() {
            return;
        }
        let root = project("system");
        let env = find(&root, None);
        assert_eq!((env.source, env.venv.clone(), env.label()), (Source::System, None, "system".to_string()));
        assert!(env.activate_env().is_empty());
    }
}
