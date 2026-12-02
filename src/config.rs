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
    /// mode = "vim"     # or "default": vim keys, with Space for commands
    /// format_on_save = true
    /// theme = "auto"   # or "dark" / "light": the UI's colors; auto asks the terminal
    ///
    /// [lsp.java]       # use another server for a language
    /// command = ["my-java-server", "--stdio"]
    /// ```
    pub fn load() -> Config {
        let mut config =
            Config { icons: Icons::Nerd, vim: false, lsp: Default::default(), problems: Vec::new(), format_on_save: false, theme: "auto".into() };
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
                                config.lsp.insert(name.clone(), command);
                            }
                            None => config.problems.push(format!("[lsp.{name}] needs command = [\"server\", ...]")),
                        }
                    }
                }
                match table.get("theme").and_then(|v| v.as_str()) {
                    Some(t @ ("auto" | "dark" | "light")) => config.theme = t.into(),
                    None => {}
                    Some(other) => config.problems.push(format!("theme = {other:?}: use \"auto\", \"dark\" or \"light\"")),
                }
                match table.get("format_on_save") {
                    Some(toml::Value::Boolean(b)) => config.format_on_save = *b,
                    None => {}
                    Some(other) => config.problems.push(format!("format_on_save = {other}: use true or false")),
                }
                match table.get("mode").and_then(|v| v.as_str()) {
                    Some("vim") => config.vim = true,
                    Some("default") | None => {}
                    Some(other) => config.problems.push(format!("mode = {other:?}: use \"vim\" or \"default\"")),
                }
            }
            Err(e) => config.problems.push(format!("{}: {}", path.display(), e.message())),
        }
        config
    }

    /// Remembers the editing mode in config.toml, keeping the rest of the file as it is.
    pub fn save_mode(vim: bool) -> std::io::Result<()> {
        let path = dir().join("config.toml");
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        std::fs::create_dir_all(dir())?;
        std::fs::write(&path, with_mode(&text, if vim { "vim" } else { "default" }))
    }
}

/// The config text with its top-level `mode` set, added at the top when missing.
fn with_mode(text: &str, mode: &str) -> String {
    let line = format!("mode = \"{mode}\"");
    let mut out = Vec::new();
    let mut done = false;
    let mut in_table = false;
    for l in text.lines() {
        let t = l.trim_start();
        in_table |= t.starts_with('[');
        if !in_table && !done && (t.starts_with("mode ") || t.starts_with("mode=")) {
            out.push(line.clone());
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
        assert_eq!(super::with_mode("", "vim"), "mode = \"vim\"\n");
        assert_eq!(super::with_mode("icons = \"none\"\nmode = \"vim\"\n[lsp.x]\nmode = 1\n", "default"), "icons = \"none\"\nmode = \"default\"\n[lsp.x]\nmode = 1\n");
        assert_eq!(super::with_mode("[lsp.x]\ncommand = []\n", "vim"), "mode = \"vim\"\n[lsp.x]\ncommand = []\n");
    }
}
