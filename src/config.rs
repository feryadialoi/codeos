//! Settings in ~/.config/codeos (or $XDG_CONFIG_HOME/codeos).

use std::path::PathBuf;

use crate::icons::Icons;

pub struct Config {
    pub icons: Icons,
    /// Start in vim mode.
    pub vim: bool,
    /// Language server commands that replace the built-in ones, by server name.
    pub lsp: std::collections::HashMap<String, Vec<String>>,
    pub problems: Vec<String>,
    /// `format_on_save = true`: Save formats with the language server first.
    pub format_on_save: bool,
    /// Formatters, linters, AI completion and code colors (tools.rs).
    pub quality: crate::tools::Quality,
    /// `theme = "auto" | "dark" | "light"`: the UI's colors; auto follows the terminal.
    pub theme: String,
    /// `wrap = true`: long lines wrap.
    pub wrap: bool,
    /// `inlay_hints = false`: no inlay hints.
    pub inlay_hints: bool,
    /// `test_lens = false`: no Run / Debug lenses after test headers.
    pub test_lens: bool,
    /// `transparent = true`: bundled themes leave the background to the terminal.
    pub transparent: bool,
    /// `relative_numbers = true`: line numbers count from the cursor's line, as vim's
    /// relativenumber.
    pub relative_numbers: bool,
    /// `inline_diagnostics = false`: no diagnostic message at the end of the line.
    pub inline_diagnostics: bool,
    /// `highlight_references = false`: no highlight of the symbol under the cursor.
    pub highlight_references: bool,
    /// `semantic_highlighting = false`: no colors from the language server over the grammar's.
    pub semantic_highlighting: bool,
    /// `sticky_scroll = false`: no scope headers pinned at the top of an editor.
    pub sticky_scroll: bool,
    /// `spell = "off" | "markdown" | "comments"`: where words are spell checked.
    pub spell: crate::spell::Scope,
    /// `persistent_undo = false`: undo history is not kept after a file is closed.
    pub persistent_undo: bool,
    /// `[markdown] viewer = "glow -p"`: the program Markdown: Open Preview runs on the file
    /// instead of the built-in preview, given the terminal until it quits.
    pub markdown_viewer: Vec<String>,
}

/// config.toml as CodeOS ships it: every setting, commented out at its default, with what it
/// does. Written on the first start when there is no config.toml.
pub const DEFAULT: &str = include_str!("config.default.toml");

/// `[python] interpreter = "..."`: a path (absolute, or relative to the project) or an
/// environment folder, for every project. Problems are added for anything else.
fn python_table(table: &toml::Table, problems: &mut Vec<String>) -> Option<PathBuf> {
    match table.get("python") {
        None => None,
        Some(toml::Value::Table(t)) => match t.get("interpreter") {
            Some(toml::Value::String(s)) if !s.trim().is_empty() => Some(PathBuf::from(s.trim())),
            None => None,
            Some(other) => {
                problems.push(format!("[python] interpreter = {other}: use a quoted path to an interpreter or a venv folder"));
                None
            }
        },
        Some(_) => {
            problems.push("python must be a table: [python] interpreter = \"...\"".into());
            None
        }
    }
}

/// `[markdown] viewer = "glow -p"` (or a list, `["mdos", "--term"]`): the command and its
/// arguments, the file to go after them. Empty when it is not set.
fn markdown_viewer(table: &toml::Table, problems: &mut Vec<String>) -> Vec<String> {
    let Some(markdown) = table.get("markdown") else { return Vec::new() };
    let Some(markdown) = markdown.as_table() else {
        problems.push("markdown must be a table: [markdown] viewer = \"glow -p\"".into());
        return Vec::new();
    };
    match markdown.get("viewer") {
        None => Vec::new(),
        Some(toml::Value::String(s)) => s.split_whitespace().map(String::from).collect(),
        Some(toml::Value::Array(a)) if a.iter().all(toml::Value::is_str) => a.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
        Some(other) => {
            problems.push(format!("[markdown] viewer = {other}: use a command such as \"glow -p\" or \"mdos --term\""));
            Vec::new()
        }
    }
}

/// Tells crate::python about config.toml's `[python] interpreter`. Called once at start, for
/// the editor and every CLI command, so they all run the same Python.
pub fn apply_python() {
    let text = std::fs::read_to_string(dir().join("config.toml")).unwrap_or_default();
    let interpreter = text.parse::<toml::Table>().ok().and_then(|t| python_table(&t, &mut Vec::new()));
    crate::python::set_configured(interpreter);
}

/// On start: writes the commented default config.toml when there is none, and upgrades one
/// that is old (see `is_old`) as `codeos config update` does, keeping its settings and the old
/// file as config.toml.bak. A file already in the shipped form is never touched, so comments a
/// user wrote in it stay. Also run by install.sh (`codeos config init`), so the folder and file
/// are there before the editor is ever opened.
pub fn prepare() -> Prepared {
    let path = dir().join("config.toml");
    let Ok(old) = std::fs::read_to_string(&path) else {
        if !path.exists() && std::fs::create_dir_all(dir()).is_ok() && std::fs::write(&path, DEFAULT).is_ok() {
            return Prepared::Written;
        }
        return Prepared::Kept;
    };
    // A file that is not valid TOML is left for the user to fix; loading it reports why.
    if is_old(&old) && update_file().is_ok() { Prepared::Upgraded } else { Prepared::Kept }
}

#[derive(PartialEq, Debug)]
pub enum Prepared {
    /// There was none: the shipped file was written.
    Written,
    /// An old one now lists every setting, its settings kept; the old file is config.toml.bak.
    Upgraded,
    /// Already current (or not valid TOML, or not writable): untouched.
    Kept,
}

/// Whether config.toml predates a setting: some setting has neither its line nor its commented
/// default in it (a file from before the commented defaults, or from before a setting was added).
fn is_old(text: &str) -> bool {
    let top: Vec<&str> = text.lines().take_while(|l| !l.trim_start().starts_with('[')).collect();
    crate::settings::SETTINGS.iter().any(|(key, _)| {
        !top.iter().any(|l| {
            let l = l.trim_start();
            let l = l.strip_prefix('#').map_or(l, str::trim_start);
            l.strip_prefix(key).is_some_and(|rest| rest.trim_start().starts_with('='))
        })
    })
}

/// `old`, a config.toml, rewritten as the shipped one: each top-level setting it sets goes in
/// place of its commented default (one the shipped file does not know goes at the top), and
/// its tables ([lsp.x] ...) follow at the end as written. Err when `old` is not valid TOML.
pub fn upgraded(old: &str) -> Result<String, String> {
    let table = old.parse::<toml::Table>().map_err(|e| e.message().to_string())?;
    let mut out = DEFAULT.to_string();
    for (key, value) in &table {
        if !value.is_table() && !value.as_array().is_some_and(|a| a.iter().any(toml::Value::is_table)) {
            out = with_setting(&out, key, &value.to_string());
        }
    }
    // Top-level keys come before the first table, so the tables are everything from there on.
    let lines: Vec<&str> = old.lines().collect();
    if let Some(first) = lines.iter().position(|l| l.trim_start().starts_with('[')) {
        out.push_str("\n\n# ---- Kept from your config.toml ----------------------------------------------------\n\n");
        out.push_str(&lines[first..].join("\n"));
        out.push('\n');
    }
    Ok(out)
}

/// `codeos config update`: config.toml becomes the shipped file with the user's settings in
/// it; the old file is kept as config.toml.bak.
pub fn update_file() -> Result<String, String> {
    let path = dir().join("config.toml");
    let Ok(old) = std::fs::read_to_string(&path) else {
        std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
        std::fs::write(&path, DEFAULT).map_err(|e| e.to_string())?;
        return Ok(format!("wrote {}", path.display()));
    };
    let new = upgraded(&old).map_err(|e| format!("{}: {e}; fix it first (codeos config check)", path.display()))?;
    if new == old {
        return Ok(format!("{} is up to date", path.display()));
    }
    let backup = dir().join("config.toml.bak");
    std::fs::write(&backup, &old).map_err(|e| e.to_string())?;
    std::fs::write(&path, new).map_err(|e| e.to_string())?;
    Ok(format!("updated {} (the old one is {})", path.display(), backup.display()))
}

pub fn dir() -> PathBuf {
    match std::env::var_os("XDG_CONFIG_HOME") {
        Some(d) if !d.is_empty() => PathBuf::from(d).join("codeos"),
        _ => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config/codeos"),
    }
}

impl Config {
    /// Reads config.toml:
    ///
    /// ```toml
    /// icons = "nerd"   # or "none" when the terminal font has no Nerd Font glyphs
    /// mode = "vim"     # the default; "default" for VS Code style keys
    /// format_on_save = true
    /// theme = "auto"   # or "dark" / "light": the UI's colors; auto asks the terminal
    ///
    /// [lsp.java]       # use another server for a language
    /// command = ["my-java-server", "--stdio"]
    ///
    /// [lsp.elixir]     # a server CodeOS does not ship, for the files listed
    /// command = ["elixir-ls"]
    /// files = ["ex", "exs"]
    /// install = "brew install elixir-ls"
    /// ```
    pub fn load() -> Config {
        let path = dir().join("config.toml");
        match std::fs::read_to_string(&path) {
            Ok(text) => Config::from_text(&text, &path.display().to_string()),
            Err(_) => Config::from_text("", ""),
        }
    }

    /// Every setting at its default, vim keys and no icons, for tests: a new setting needs no
    /// change in them.
    #[cfg(test)]
    pub fn for_tests() -> Config {
        let mut c = Config::from_text("", "");
        c.icons = Icons::None;
        c
    }

    /// The settings in `text`, a config.toml read from `path` (named in problems).
    pub(crate) fn from_text(text: &str, path: &str) -> Config {
        let mut config =
            Config { icons: Icons::Nerd, vim: true, lsp: Default::default(), problems: Vec::new(), format_on_save: false, theme: "auto".into(), wrap: false, inlay_hints: true, transparent: false, relative_numbers: false, inline_diagnostics: true, highlight_references: true, semantic_highlighting: true, sticky_scroll: true, test_lens: true, spell: crate::spell::Scope::Markdown, persistent_undo: true, quality: Default::default(), markdown_viewer: Vec::new() };
        match text.parse::<toml::Table>() {
            Ok(table) => {
                match table.get("icons").and_then(|v| v.as_str()) {
                    Some("none") => config.icons = Icons::None,
                    Some("nerd") | None => {}
                    Some(other) => config.problems.push(format!("icons = {other:?}: use \"nerd\" or \"none\"")),
                }
                if let Some(servers) = table.get("lsp").and_then(|v| v.as_table()) {
                    for (name, server) in servers {
                        let command: Option<Vec<String>> = server
                            .get("command")
                            .and_then(|c| c.as_array())
                            .map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect());
                        match command {
                            Some(command) => {
                                let builtin = crate::lsp::SPECS.iter().any(|s| s.name == name);
                                match server.get("files").map(|f| f.as_array().filter(|a| !a.is_empty() && a.iter().all(|s| s.is_str()))) {
                                    Some(None) => config.problems.push(format!("[lsp.{name}] files must be a list of extensions or file names")),
                                    None if !builtin => config.problems.push(format!(
                                        "[lsp.{name}] is not a built-in server: add files = [\"ext\", ...] for the files it serves"
                                    )),
                                    _ => {}
                                }
                                config.lsp.insert(name.clone(), command);
                            }
                            None => config.problems.push(format!("[lsp.{name}] needs command = [\"server\", ...]")),
                        }
                    }
                }
                config.quality.format = crate::tools::parse(&table, "format", &mut config.problems);
                config.quality.lint = crate::tools::parse(&table, "lint", &mut config.problems);
                for (key, slot) in [("ai_completion", &mut config.quality.ai_completion), ("ai_model", &mut config.quality.ai_model)] {
                    match table.get(key) {
                        Some(toml::Value::String(s)) => *slot = s.clone(),
                        None => {}
                        Some(other) => config.problems.push(format!("{key} = {other}: use a quoted name")),
                    }
                }
                if !matches!(config.quality.ai_completion.as_str(), "" | "off" | "claude") {
                    config.problems.push(format!("ai_completion = {:?}: use \"off\" or \"claude\"", config.quality.ai_completion));
                }
                match table.get("theme").and_then(|v| v.as_str()) {
                    Some(t) if t == "auto" || crate::theme::named(t).is_some() => config.theme = t.into(),
                    None => {}
                    Some(other) => config.problems.push(format!(
                        "theme = {other:?}: use \"auto\" or one of {}",
                        crate::theme::names().iter().map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(", ")
                    )),
                }
                match table.get("format_on_save") {
                    Some(toml::Value::Boolean(b)) => config.format_on_save = *b,
                    None => {}
                    Some(other) => config.problems.push(format!("format_on_save = {other}: use true or false")),
                }
                for (key, slot) in [("wrap", &mut config.wrap), ("inlay_hints", &mut config.inlay_hints), ("transparent", &mut config.transparent), ("relative_numbers", &mut config.relative_numbers), ("inline_diagnostics", &mut config.inline_diagnostics), ("highlight_references", &mut config.highlight_references), ("semantic_highlighting", &mut config.semantic_highlighting), ("sticky_scroll", &mut config.sticky_scroll), ("test_lens", &mut config.test_lens), ("color_swatches", &mut config.quality.color_swatches), ("rainbow_brackets", &mut config.quality.rainbow_brackets), ("persistent_undo", &mut config.persistent_undo)] {
                    match table.get(key) {
                        Some(toml::Value::Boolean(b)) => *slot = *b,
                        None => {}
                        Some(other) => config.problems.push(format!("{key} = {other}: use true or false")),
                    }
                }
                match table.get("spell").map(|v| v.as_str().and_then(crate::spell::Scope::parse)) {
                    Some(Some(scope)) => config.spell = scope,
                    None => {}
                    Some(None) => config.problems.push("spell: use \"off\", \"markdown\" or \"comments\"".into()),
                }
                if let Some(other) = table.get("ui").filter(|v| !matches!(v.as_str(), Some("simple" | "rich"))) {
                    config.problems.push(format!("ui = {other}: use \"simple\" or \"rich\""));
                }
                python_table(&table, &mut config.problems);
                config.markdown_viewer = markdown_viewer(&table, &mut config.problems);
                match table.get("mode").and_then(|v| v.as_str()) {
                    // Vim keys unless config.toml asks for the default (VS Code style) ones.
                    Some("vim") | None => {}
                    Some("default") => config.vim = false,
                    Some(other) => config.problems.push(format!("mode = {other:?}: use \"vim\" or \"default\"")),
                }
            }
            Err(e) => config.problems.push(format!("{path}: {}", e.message())),
        }
        crate::toolbox::check(text, &mut config.problems);
        config
    }

    /// Remembers the editing mode in config.toml, keeping the rest of the file as it is.
    pub fn save_mode(vim: bool) -> std::io::Result<()> {
        save_setting("mode", if vim { "\"vim\"" } else { "\"default\"" })
    }
}

/// A true/false setting of config.toml read on its own (`breadcrumbs`), `default` when it is
/// missing or not a boolean, so a new switch needs no field in every Config a test builds.
pub fn flag(key: &str, default: bool) -> bool {
    let text = std::fs::read_to_string(dir().join("config.toml")).unwrap_or_default();
    flag_in(&text, key, default)
}

/// `ui = "rich"` in config.toml; anything else is the simple UI.
pub fn rich_ui() -> bool {
    let text = std::fs::read_to_string(dir().join("config.toml")).unwrap_or_default();
    text.parse::<toml::Table>().is_ok_and(|t| t.get("ui").and_then(|v| v.as_str()) == Some("rich"))
}

fn flag_in(text: &str, key: &str, default: bool) -> bool {
    text.parse::<toml::Table>().ok().and_then(|t| t.get(key).and_then(|v| v.as_bool())).unwrap_or(default)
}

/// Sets one top-level setting in config.toml to `literal` (`true`, `"dark"`), keeping the
/// rest of the file as it is.
pub fn save_setting(key: &str, literal: &str) -> std::io::Result<()> {
    let path = dir().join("config.toml");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    std::fs::create_dir_all(dir())?;
    std::fs::write(&path, with_setting(&text, key, literal))
}

/// The config text with its top-level `key` set: in place of its line, else of its
/// commented-out default (`# key = ...`, as the shipped config.toml has it), else added at the
/// top. A comment after the old value is kept.
fn with_setting(text: &str, key: &str, literal: &str) -> String {
    let line = format!("{key} = {literal}");
    let is_key = |t: &str| t.strip_prefix(key).is_some_and(|r| r.trim_start().starts_with('='));
    let mut in_table = false;
    let set = text.lines().any(|l| {
        let t = l.trim_start();
        in_table |= t.starts_with('[');
        !in_table && is_key(t)
    });
    if !set {
        let mut in_table = false;
        let mut done = false;
        let lines: Vec<String> = text
            .lines()
            .map(|l| {
                let t = l.trim_start();
                // A commented-out [lsp.x] example starts a table too: its lines are not settings.
                in_table |= t.starts_with('[') || t.strip_prefix('#').is_some_and(|r| r.trim_start().starts_with('['));
                if !in_table && !done && t.strip_prefix('#').is_some_and(|r| is_key(r.trim_start())) {
                    done = true;
                    line.clone()
                } else {
                    l.to_string()
                }
            })
            .collect();
        if done {
            return lines.join("\n") + "\n";
        }
    }
    let mut out = Vec::new();
    let mut done = false;
    let mut in_table = false;
    for l in text.lines() {
        let t = l.trim_start();
        in_table |= t.starts_with('[');
        if !in_table && !done && t.strip_prefix(key).is_some_and(|r| r.trim_start().starts_with('=')) {
            // A trailing comment stays (a # inside a string value is not one here: the values
            // written are booleans and plain words).
            let comment = l.find('#').map(|i| &l[l[..i].trim_end().len()..]).unwrap_or("");
            out.push(format!("{line}{comment}"));
            done = true;
        } else {
            out.push(l.to_string());
        }
    }
    if !done {
        out.insert(0, line);
    }
    out.join("\n") + "\n"
}

#[cfg(test)]
mod default_tests {
    use super::*;

    /// The shipped file with every commented-out top-level setting turned on.
    fn uncommented() -> String {
        let mut in_table = false;
        DEFAULT
            .lines()
            .map(|l| {
                in_table |= l.starts_with("# [");
                match l.strip_prefix("# ") {
                    Some(r) if !in_table && r.split_once(" = ").is_some_and(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_lowercase() || c == '_')) => r.to_string(),
                    _ => l.to_string(),
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_markdown_viewer_is_a_command_or_a_list() {
        assert_eq!(Config::from_text("[markdown]\nviewer = \"glow -p\"\n", "").markdown_viewer, ["glow", "-p"]);
        assert_eq!(Config::from_text("[markdown]\nviewer = [\"mdos\", \"--term\"]\n", "").markdown_viewer, ["mdos", "--term"]);
        assert!(Config::from_text("", "").markdown_viewer.is_empty());
        let wrong = Config::from_text("[markdown]\nviewer = 3\n", "");
        assert!(wrong.markdown_viewer.is_empty());
        assert!(wrong.problems[0].starts_with("[markdown] viewer = 3"), "{:?}", wrong.problems);
    }

    #[test]
    fn the_shipped_defaults_are_the_real_defaults() {
        let shipped = Config::from_text(&uncommented(), "config.toml");
        assert!(shipped.problems.is_empty(), "{:?}", shipped.problems);
        let code = Config::from_text("", "");
        // As written, all commented: the same as no file.
        assert!(Config::from_text(DEFAULT, "config.toml").problems.is_empty());
        let values = |c: &Config| {
            let flags = [c.icons == crate::icons::Icons::Nerd, c.vim, c.format_on_save, c.wrap, c.inlay_hints, c.test_lens, c.transparent, c.relative_numbers, c.inline_diagnostics, c.highlight_references, c.semantic_highlighting, c.sticky_scroll, c.persistent_undo];
            (flags, c.theme.clone(), c.spell)
        };
        assert_eq!(values(&shipped), values(&code));
    }

    #[test]
    fn the_python_interpreter_is_checked() {
        assert!(Config::from_text("[python]\ninterpreter = \".venv\"\n", "config.toml").problems.is_empty());
        assert!(Config::from_text("[python]\ninterpreter = 3\n", "config.toml").problems.iter().any(|p| p.contains("[python] interpreter")));
        assert!(Config::from_text("python = 1\n", "config.toml").problems.iter().any(|p| p.contains("python must be a table")));
        let table = "[python]\ninterpreter = \"venv\"\n".parse::<toml::Table>().unwrap();
        assert_eq!(python_table(&table, &mut Vec::new()), Some(PathBuf::from("venv")));
    }

    #[test]
    fn flags_read_on_their_own_fall_back_to_the_default() {
        assert!(!flag_in("breadcrumbs = false\n", "breadcrumbs", true));
        assert!(flag_in("breadcrumbs = 1\n", "breadcrumbs", true));
        assert!(flag_in(&uncommented(), "breadcrumbs", true));
        assert!(flag_in(&uncommented(), "blame", false), "the shipped blame default is on");
    }

    #[test]
    fn every_setting_is_in_the_shipped_file() {
        let text = uncommented();
        for (key, _) in crate::settings::SETTINGS {
            assert!(text.lines().any(|l| l.starts_with(&format!("{key} = "))), "{key} is missing from config.default.toml");
        }
    }

    #[test]
    fn an_old_config_is_upgraded_with_its_settings_kept() {
        let old = "theme = \"one-dark\"   # mine\nwrap = true\nmystery = 1\n\n[lsp.python]\ncommand = [\"pylsp\"]  # keep\n";
        let new = upgraded(old).unwrap();
        assert!(new.contains("\ntheme = \"one-dark\"\n") && !new.contains("# theme = \"auto\""));
        assert!(new.contains("\nwrap = true\n") && !new.contains("# wrap = false"));
        assert!(new.starts_with("mystery = 1\n"));
        assert!(new.ends_with("[lsp.python]\ncommand = [\"pylsp\"]  # keep\n"));
        // The same settings, and a second update changes nothing.
        let (a, b) = (Config::from_text(old, "a"), Config::from_text(&new, "b"));
        assert_eq!((a.theme, a.wrap, a.lsp), (b.theme, b.wrap, b.lsp));
        assert_eq!(upgraded(&new).unwrap(), new);
        assert!(upgraded("wrap = ").is_err());
    }

    #[test]
    fn only_an_old_config_is_upgraded_on_start() {
        assert!(is_old("theme = \"auto\"\n"));
        assert!(is_old(""));
        // Every setting there, set or commented: left alone, whatever else the user wrote.
        assert!(!is_old(DEFAULT));
        let mine = upgraded("theme = \"auto\"\n# my note\n").unwrap();
        assert!(!is_old(&mine));
        assert!(!is_old(&format!("# a comment of my own\n{DEFAULT}")));
        // A setting added in a later version makes it old again.
        assert!(is_old(&DEFAULT.replace("# wrap = false", "")));
        // A key only inside a table does not count.
        assert!(is_old(&format!("{}\n[x]\nwrap = true\n", DEFAULT.replace("# wrap = false", ""))));
    }

    #[test]
    fn a_setting_replaces_its_commented_default() {
        let out = with_setting(DEFAULT, "wrap", "true");
        assert!(out.contains("\nwrap = true\n") && !out.contains("# wrap = false"));
        assert_eq!(out.lines().count(), DEFAULT.lines().count());
        // A commented example inside a [lsp] table is not a setting.
        assert_eq!(with_setting("# [lsp.x]\n# command = 1\n", "command", "2"), "command = 2\n# [lsp.x]\n# command = 1\n");
    }
}

#[cfg(test)]
mod mode_tests {
    #[test]
    fn mode_line_is_set_in_place() {
        let with_mode = |t: &str, m: &str| super::with_setting(t, "mode", &format!("\"{m}\""));
        assert_eq!(with_mode("", "vim"), "mode = \"vim\"\n");
        assert_eq!(with_mode("icons = \"none\"\nmode = \"vim\"\n[lsp.x]\nmode = 1\n", "default"), "icons = \"none\"\nmode = \"default\"\n[lsp.x]\nmode = 1\n");
        assert_eq!(with_mode("[lsp.x]\ncommand = []\n", "vim"), "mode = \"vim\"\n[lsp.x]\ncommand = []\n");
        // Another key, its comment kept; a key that only starts the same is not it.
        assert_eq!(super::with_setting("theme = \"auto\"   # or dark\nthemes = 1\n", "theme", "\"light\""), "theme = \"light\"   # or dark\nthemes = 1\n");
        assert_eq!(super::with_setting("wrapper = 1\n", "wrap", "true"), "wrap = true\nwrapper = 1\n");
    }
}
