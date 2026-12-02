//! Settings in ~/.config/codeos (or $XDG_CONFIG_HOME/codeos).

use std::path::PathBuf;

use crate::icons::Icons;

pub struct Config {
    pub icons: Icons,
    /// Start in vim mode.
    pub vim: bool,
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
    /// ```
    pub fn load() -> Config {
        let mut config = Config { icons: Icons::Nerd, vim: false, problems: Vec::new() };
        let path = dir().join("config.toml");
        let Ok(text) = std::fs::read_to_string(&path) else { return config };
        match text.parse::<toml::Table>() {
            Ok(table) => {
                match table.get("icons").and_then(|v| v.as_str()) {
                    Some("none") => config.icons = Icons::None,
                    Some("nerd") | None => {}
                    Some(other) => config.problems.push(format!("icons = {other:?}: use \"nerd\" or \"none\"")),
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
