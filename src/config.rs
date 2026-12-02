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
    ///
    /// [lsp.java]       # use another server for a language
    /// command = ["my-java-server", "--stdio"]
    /// ```
    pub fn load() -> Config {
        let mut config = Config { icons: Icons::Nerd, vim: false, lsp: Default::default(), problems: Vec::new() };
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
}
