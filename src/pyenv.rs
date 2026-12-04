//! The Python environment in the editor: its name in the status bar, and Python: Select
//! Interpreter, which picks one for the project (remembered in state.json) and restarts the
//! Python language server so it uses it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::app::App;
use crate::palette::{Item, Target};

/// How long the status bar's text is kept before the project is looked at again (a venv
/// created or removed shows up within this).
const FRESH: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct State {
    /// The interpreter picked for this project (also in state.json), relative to nothing.
    pub chosen: Option<PathBuf>,
    /// Interpreter versions, asked once each: running the interpreter is never done per frame.
    versions: RefCell<HashMap<PathBuf, Option<String>>>,
    /// The status bar's text and when it was made.
    status: RefCell<Option<(Instant, String)>>,
}

impl State {
    /// "3.12.4" of an interpreter, running it only the first time.
    fn version(&self, env: &crate::python::Env) -> Option<String> {
        if let Some(v) = self.versions.borrow().get(&env.python) {
            return v.clone();
        }
        let v = if env.python.is_file() { env.version() } else { None };
        self.versions.borrow_mut().insert(env.python.clone(), v.clone());
        v
    }
}

/// The text for the status bar: `Python 3.12.4 (.venv)`; `Python (uv)` for a uv project
/// whose environment is not created yet.
pub fn describe(env: &crate::python::Env, version: Option<&str>) -> String {
    if env.uv && !env.exists() {
        return "Python (uv)".into();
    }
    match version {
        Some(v) => format!("Python {v} ({})", env.label()),
        None => format!("Python ({})", env.label()),
    }
}

impl App {
    /// The Python environment's name for the status bar, None outside a Python file.
    pub fn python_status(&self) -> Option<String> {
        if self.current()?.file.language != Some(crate::syntax::Language::Python) {
            return None;
        }
        if let Some((at, text)) = self.pyenv.status.borrow().as_ref()
            && at.elapsed() < FRESH
        {
            return Some(text.clone());
        }
        let env = crate::python::project_env(&self.root);
        let text = describe(&env, self.pyenv.version(&env).as_deref());
        *self.pyenv.status.borrow_mut() = Some((Instant::now(), text.clone()));
        Some(text)
    }

    /// Python: Select Interpreter: the project's environments and the Pythons found, the
    /// current one marked, and "Automatic" to go back to finding one.
    pub fn pick_python(&mut self) {
        let root = self.root.clone();
        let current = crate::python::project_env(&root);
        let automatic = crate::python::find(&root, None);
        let chosen = self.pyenv.chosen.is_some();
        let mut items = vec![Item {
            label: format!("Automatic (found: {})", describe(&automatic, self.pyenv.version(&automatic).as_deref())),
            detail: if chosen { String::new() } else { "current".into() },
            target: Target::Tool(String::new()),
        }];
        for path in crate::python::candidates(&root) {
            let env = crate::python::find(&root, Some(&path));
            let is_current = chosen && same(&current.python, &path);
            let version = self.pyenv.version(&env).map(|v| format!("Python {v}")).unwrap_or_else(|| "Python".into());
            let shown = self.relative(&path);
            items.push(Item {
                label: format!("{version} ({})", env.label()),
                detail: if is_current { format!("current · {shown}") } else { shown },
                target: Target::Tool(path.to_string_lossy().into_owned()),
            });
        }
        self.open_tool_picker(crate::toolbox::Picker::PythonInterpreter, items);
    }

    /// Enter on an interpreter ("" is Automatic).
    pub fn choose_python(&mut self, value: &str) {
        let python = (!value.is_empty()).then(|| PathBuf::from(value));
        self.set_python(python.clone());
        // Tests never write the user's state.json.
        if !cfg!(test) {
            self.save_session();
        }
        self.restart_language_server(crate::syntax::Language::Python);
        self.message = Some(match python {
            Some(p) => {
                let env = crate::python::project_env(&self.root);
                format!("Python: {} ({})", describe(&env, self.pyenv.version(&env).as_deref()), self.relative(&p))
            }
            None => "Python: automatic".into(),
        });
    }

    /// Sets (or clears) this project's interpreter in crate::python and forgets the status
    /// bar's text. Under the project's path as given and as saved, so every part finds it.
    pub fn set_python(&mut self, python: Option<PathBuf>) {
        crate::python::set_chosen(&self.root, python.clone());
        let saved = std::fs::canonicalize(&self.root).unwrap_or(self.root.clone());
        if saved != self.root {
            crate::python::set_chosen(&saved, python.clone());
        }
        self.pyenv.chosen = python;
        *self.pyenv.status.borrow_mut() = None;
    }
}

fn same(a: &Path, b: &Path) -> bool {
    a == b || std::fs::canonicalize(a).ok().is_some_and(|a| std::fs::canonicalize(b).ok() == Some(a))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::python::{Env, Source};

    fn env(uv: bool, venv: Option<&str>, python: &str) -> Env {
        Env { python: PathBuf::from(python), venv: venv.map(PathBuf::from), source: Source::Project, uv }
    }

    #[test]
    fn the_status_names_the_version_and_the_environment() {
        let e = env(false, Some("/p/.venv"), "/bin/sh");
        assert_eq!(describe(&e, Some("3.12.4")), "Python 3.12.4 (.venv)");
        assert_eq!(describe(&e, None), "Python (.venv)");
    }

    #[test]
    fn a_uv_project_without_an_environment_shows_uv() {
        let e = env(true, Some("/nowhere/.venv"), "/nowhere/.venv/bin/python");
        assert_eq!(describe(&e, None), "Python (uv)");
    }

    #[test]
    fn the_status_bar_shows_the_python_of_a_python_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("codeos-pyenv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".venv/bin")).unwrap();
        std::fs::write(dir.join(".venv/pyvenv.cfg"), "home = /usr/bin\n").unwrap();
        let python = dir.join(".venv/bin/python");
        std::fs::write(&python, "#!/bin/sh\necho Python 3.12.4\n").unwrap();
        std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("a.py"), "print(1)\n").unwrap();
        std::fs::write(dir.join("b.txt"), "x\n").unwrap();
        // Chosen, so a VIRTUAL_ENV in the test's shell does not matter.
        crate::python::set_chosen(&dir, Some(python.clone()));
        let mut app = App::new(dir.clone(), Some(dir.join("a.py")), crate::keymap::Keymap::defaults(), Vec::new(), crate::config::Config::for_tests());
        let bar = |app: &mut App| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 12)).unwrap();
            term.draw(|f| crate::ui::draw(f, app)).unwrap();
            let buf = term.backend().buffer().clone();
            (0..buf.area.width).map(|x| buf[(x, buf.area.height - 1)].symbol().to_string()).collect::<String>()
        };
        assert!(bar(&mut app).contains("Python 3.12.4 (.venv)"), "{}", bar(&mut app));
        // Another language keeps its own name.
        app.open(&dir.join("b.txt"));
        assert!(bar(&mut app).contains("Plain Text") && !bar(&mut app).contains("Python"), "{}", bar(&mut app));
        // Picking an interpreter lists it, marks it current, and Automatic clears it.
        app.set_python(Some(python.clone()));
        app.pick_python();
        let items = &app.palette.as_ref().unwrap().items;
        assert!(items[0].label.starts_with("Automatic (found: "), "{}", items[0].label);
        assert!(items.iter().any(|i| i.label == "Python 3.12.4 (.venv)" && i.detail.starts_with("current")), "{:?}", items.iter().map(|i| (&i.label, &i.detail)).collect::<Vec<_>>());
        app.choose_python("");
        assert!(app.pyenv.chosen.is_none() && app.message.as_deref() == Some("Python: automatic"));
        crate::python::set_chosen(&dir, None);
    }
}
