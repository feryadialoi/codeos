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
        let mut config =
            Config { icons: Icons::Nerd, vim: true, lsp: Default::default(), problems: Vec::new(), format_on_save: false, theme: "auto".into(), wrap: false, inlay_hints: true, transparent: false, relative_numbers: false, inline_diagnostics: true, highlight_references: true, semantic_highlighting: true, sticky_scroll: true, test_lens: true };
        let path = dir().join("config.toml");
        let Ok(text) = std::fs::read_to_string(&path) else { return config };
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
                for (key, slot) in [("wrap", &mut config.wrap), ("inlay_hints", &mut config.inlay_hints), ("transparent", &mut config.transparent), ("relative_numbers", &mut config.relative_numbers), ("inline_diagnostics", &mut config.inline_diagnostics), ("highlight_references", &mut config.highlight_references), ("semantic_highlighting", &mut config.semantic_highlighting), ("sticky_scroll", &mut config.sticky_scroll), ("test_lens", &mut config.test_lens)] {
                    match table.get(key) {
                        Some(toml::Value::Boolean(b)) => *slot = *b,
                        None => {}
                        Some(other) => config.problems.push(format!("{key} = {other}: use true or false")),
                    }
                }
                match table.get("mode").and_then(|v| v.as_str()) {
                    // Vim keys unless config.toml asks for the default (VS Code style) ones.
                    Some("vim") | None => {}
                    Some("default") => config.vim = false,
                    Some(other) => config.problems.push(format!("mode = {other:?}: use \"vim\" or \"default\"")),
                }
            }
            Err(e) => config.problems.push(format!("{}: {}", path.display(), e.message())),
        }
        config
    }

    /// Remembers the editing mode in config.toml, keeping the rest of the file as it is.
    pub fn save_mode(vim: bool) -> std::io::Result<()> {
        save_setting("mode", if vim { "\"vim\"" } else { "\"default\"" })
    }
}

/// Sets one top-level setting in config.toml to `literal` (`true`, `"dark"`), keeping the
/// rest of the file as it is.
pub fn save_setting(key: &str, literal: &str) -> std::io::Result<()> {
    let path = dir().join("config.toml");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    std::fs::create_dir_all(dir())?;
    std::fs::write(&path, with_setting(&text, key, literal))
}

/// The config text with its top-level `key` set, added at the top when missing. A comment
/// after the old value is kept.
fn with_setting(text: &str, key: &str, literal: &str) -> String {
    let line = format!("{key} = {literal}");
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
