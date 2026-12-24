//! File and folder icons from Nerd Fonts, each in its language's color.

use std::path::Path;

use ratatui::style::Color;

/// Whether to draw Nerd Font icons or plain marks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icons {
    Nerd,
    None,
}

/// A glyph and its color.
#[derive(Clone, Copy)]
pub struct Icon {
    pub glyph: &'static str,
    pub color: Color,
}

const fn icon(glyph: &'static str, rgb: u32) -> Icon {
    Icon { glyph, color: Color::Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8) }
}

const FILE: Icon = icon("\u{f016}", 0x8a8f98);

impl Icons {
    pub fn folder(self, open: bool) -> Icon {
        match (self, open) {
            (Icons::Nerd, true) => icon("\u{e5fe}", 0x7fb4ca),
            (Icons::Nerd, false) => icon("\u{e5ff}", 0x7fb4ca),
            (Icons::None, true) => Icon { glyph: "▾", color: Color::DarkGray },
            (Icons::None, false) => Icon { glyph: "▸", color: Color::DarkGray },
        }
    }

    /// The gutter's fold arrow: VS Code's chevrons (codicons), which fill the cell, where
    /// the small triangles drew at half its height.
    pub fn fold(self, folded: bool) -> &'static str {
        match (self, folded) {
            (Icons::Nerd, true) => "\u{eab6}",
            (Icons::Nerd, false) => "\u{eab4}",
            (Icons::None, true) => "▸",
            (Icons::None, false) => "▾",
        }
    }

    pub fn file(self, path: &Path) -> Icon {
        if self == Icons::None {
            return Icon { glyph: " ", color: Color::Reset };
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
        match name.as_str() {
            "dockerfile" | "containerfile" | "docker-compose.yml" | "compose.yaml" => {
                return icon("\u{e7b0}", 0x2496ed);
            }
            "makefile" | "gnumakefile" => return icon("\u{e779}", 0x6d8086),
            "cargo.toml" | "cargo.lock" => return icon("\u{e7a8}", 0xdea584),
            "go.mod" | "go.sum" => return icon("\u{e627}", 0x00add8),
            "license" | "license.md" | "licence" => return icon("\u{f0219}", 0xd0bf41),
            ".gitignore" | ".gitattributes" | ".gitmodules" => return icon("\u{e702}", 0xf14e32),
            _ => {}
        }
        let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
        match ext {
            "rs" => icon("\u{e7a8}", 0xdea584),
            "go" => icon("\u{e627}", 0x00add8),
            "py" | "pyi" => icon("\u{e606}", 0xffbc03),
            "js" | "mjs" | "cjs" => icon("\u{e74e}", 0xf1e05a),
            "jsx" | "tsx" => icon("\u{e7ba}", 0x61dafb),
            "ts" | "mts" | "cts" => icon("\u{e628}", 0x3178c6),
            "json" | "jsonc" => icon("\u{e60b}", 0xcbcb41),
            "md" | "markdown" => icon("\u{e609}", 0x519aba),
            "toml" => icon("\u{e6b2}", 0x9c4221),
            "yaml" | "yml" => icon("\u{e6a8}", 0xcb171e),
            "sh" | "bash" | "zsh" | "fish" => icon("\u{e795}", 0x89e051),
            "html" | "htm" => icon("\u{e736}", 0xe34c26),
            "css" | "scss" => icon("\u{e749}", 0x42a5f5),
            "c" | "h" => icon("\u{e61e}", 0x599eff),
            "cc" | "cpp" | "cxx" | "hpp" | "hh" => icon("\u{e61d}", 0xf34b7d),
            "java" => icon("\u{e738}", 0xcc3e44),
            "sql" => icon("\u{e706}", 0xdad8d8),
            // Nerd Font's robot and checklist glyphs, in Robot Framework's and Cucumber's colors.
            "robot" | "resource" => icon("\u{f06a9}", 0x00c0b5),
            "feature" => icon("\u{f0756}", 0x23d96c),
            "swift" => icon("\u{e755}", 0xf05138),
            "lock" => icon("\u{f023}", 0x8a8f98),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg" => icon("\u{f1c5}", 0xa074c4),
            "pdf" => icon("\u{f1c1}", 0xe5534b),
            "zip" | "gz" | "tar" | "tgz" | "xz" | "zst" => icon("\u{f410}", 0xeca517),
            "txt" | "log" => icon("\u{f15c}", 0x8a8f98),
            _ => FILE,
        }
    }

    /// Glyphs used in the chrome, with plain fallbacks.
    pub fn branch(self) -> &'static str {
        if self == Icons::Nerd { "\u{e725}" } else { "⎇" }
    }

    /// The mark for a kind of symbol in Go to Symbol.
    pub fn symbol(self, kind: &str) -> &'static str {
        if self == Icons::None {
            return match kind {
                "function" | "method" => "ƒ",
                "class" | "interface" | "type" => "◆",
                _ => "•",
            };
        }
        match kind {
            "function" | "method" => "\u{ea8c}",
            "class" | "type" => "\u{eb5b}",
            "interface" => "\u{eb61}",
            "module" => "\u{ea8b}",
            "constant" => "\u{eb5d}",
            _ => "\u{ea88}",
        }
    }

    pub fn close(self) -> &'static str {
        if self == Icons::Nerd { "\u{f00d}" } else { "×" }
    }

    pub fn search(self) -> &'static str {
        if self == Icons::Nerd { "\u{f002}" } else { "⌕" }
    }
}
