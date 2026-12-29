//! Preferences: Settings: the settings of config.toml in a list, changed with Enter. A
//! change applies at once and is saved to config.toml, rewriting only its own line.

use crate::app::App;
use crate::palette::{Item, Mode, Palette, Target};

/// The settings, by their config.toml key, with a label.
pub const SETTINGS: &[(&str, &str)] = &[
    ("theme", "Color theme"),
    ("transparent", "Transparent background"),
    ("ui", "UI style"),
    ("mode", "Keys"),
    ("format_on_save", "Format on save"),
    ("wrap", "Word wrap"),
    ("relative_numbers", "Relative line numbers"),
    ("inline_diagnostics", "Inline diagnostics"),
    ("sticky_scroll", "Sticky scroll"),
    ("breadcrumbs", "Breadcrumbs"),
    ("blame", "Git blame on the cursor's line"),
    ("inlay_hints", "Inlay hints"),
    ("highlight_references", "Highlight references"),
    ("semantic_highlighting", "Semantic highlighting"),
    ("test_lens", "Test lenses"),
    ("spell", "Spell check"),
    ("persistent_undo", "Persistent undo"),
    ("icons", "File icons"),
    ("ai_completion", "AI inline completion"),
    ("color_swatches", "Color swatches"),
    ("rainbow_brackets", "Rainbow brackets"),
    ("zen_width", "Zen mode width"),
];

/// Switches the rich UI on or off; what keeps it from showing, if something does.
fn set_rich_ui(on: bool) -> Option<String> {
    crate::theme::set_rich(on);
    (on && crate::theme::surface().is_none())
        .then(|| "this terminal does not tell its background color: choose a theme that has its own, such as one-dark".into())
}

impl App {
    /// A setting's value now, as config.toml writes it.
    pub(crate) fn setting_value(&self, key: &str) -> String {
        let on = |b: bool| if b { "true" } else { "false" }.to_string();
        match key {
            "theme" => self.theme_setting.clone(),
            "ui" => if crate::theme::rich() { "rich" } else { "simple" }.into(),
            "mode" => if self.vim.is_some() { "vim" } else { "default" }.into(),
            "format_on_save" => on(self.format_on_save),
            "wrap" => on(self.wrap),
            "transparent" => on(self.transparent),
            "relative_numbers" => on(self.relative_numbers),
            "inline_diagnostics" => on(self.inline_diagnostics),
            "sticky_scroll" => on(self.sticky_scroll),
            "breadcrumbs" => on(self.breadcrumbs),
            "blame" => on(self.blame_on),
            "inlay_hints" => on(self.lsp.inlay_on),
            "highlight_references" => on(self.lsp.refs.on),
            "semantic_highlighting" => on(self.lsp.semantic_on),
            "test_lens" => on(self.test_lens),
            "spell" => self.spell.scope.name().into(),
            "persistent_undo" => on(self.persistent_undo),
            "icons" => if self.icons == crate::icons::Icons::None { "none" } else { "nerd" }.into(),
            "color_swatches" => on(self.look.swatches),
            "rainbow_brackets" => on(self.look.rainbow),
            "ai_completion" => if self.ai.setting.is_empty() { "off".into() } else { self.ai.setting.clone() },
            "zen_width" => self.zen_width.to_string(),
            _ => String::new(),
        }
    }

    pub fn settings_items(&self) -> Vec<Item> {
        SETTINGS
            .iter()
            .map(|(key, label)| Item { label: label.to_string(), detail: self.setting_value(key), target: Target::Setting(key) })
            .collect()
    }

    /// Enter in Color Theme: the theme is applied and saved to config.toml.
    pub fn choose_theme(&mut self, name: &str) {
        self.theme_before = None;
        self.theme_setting = name.to_string();
        crate::theme::set(name);
        let saved = if cfg!(test) { Ok(()) } else { crate::config::save_setting("theme", &format!("\"{name}\"")) };
        self.message = Some(match saved {
            Ok(()) => format!("Color theme: {name} (saved)"),
            Err(e) => format!("Color theme: {name}, but config.toml could not be saved: {e}"),
        });
    }

    /// View: Toggle Rich UI: the same switch as in Settings, without the list.
    pub fn toggle_rich_ui(&mut self) {
        self.next_setting("ui");
        self.palette = None;
    }

    pub fn open_settings(&mut self) {
        self.palette = Some(Palette::new(Mode::Settings, self.settings_items(), String::new()));
    }

    /// Enter on a setting: its next value, applied and saved; the list stays open.
    pub fn next_setting(&mut self, key: &'static str) {
        let toggle = |v: &str| if v == "true" { "false" } else { "true" };
        let now = self.setting_value(key);
        let mut problem: Option<String> = None;
        let next = match key {
            // auto, then each theme in turn, then auto again.
            "theme" => {
                let themes = crate::theme::names();
                match themes.iter().position(|t| *t == now) {
                    None => themes[0],
                    Some(i) if i + 1 < themes.len() => themes[i + 1],
                    Some(_) => "auto",
                }
            }
            "ui" => if now == "rich" { "simple" } else { "rich" },
            "mode" => if now == "vim" { "default" } else { "vim" },
            "icons" => if now == "none" { "nerd" } else { "none" },
            "ai_completion" => if now == "claude" { "off" } else { "claude" },
            "zen_width" => {
                let w = crate::zen::WIDTHS;
                w.iter().position(|x| *x == now).map_or(w[1], |i| w[(i + 1) % w.len()])
            }
            "spell" => match now.as_str() {
                "off" => "markdown",
                "markdown" => "comments",
                _ => "off",
            },
            _ => toggle(&now),
        };
        match key {
            "theme" => {
                self.theme_setting = next.into();
                crate::theme::set(next);
            }
            "ui" => problem = set_rich_ui(next == "rich"),
            "mode" => {
                // toggle_vim saves the mode itself.
                self.toggle_vim();
            }
            "format_on_save" => self.format_on_save = next == "true",
            "relative_numbers" => self.relative_numbers = next == "true",
            "inline_diagnostics" => self.inline_diagnostics = next == "true",
            "highlight_references" => self.lsp.refs.on = next == "true",
            "semantic_highlighting" => self.set_semantic(next == "true"),
            "sticky_scroll" => self.sticky_scroll = next == "true",
            "breadcrumbs" => self.breadcrumbs = next == "true",
            "blame" => {
                self.blame_on = next == "true";
                self.blame.clear();
            }
            "test_lens" => self.test_lens = next == "true",
            "spell" => self.spell.set_scope(crate::spell::Scope::parse(next).unwrap_or(crate::spell::Scope::Off)),
            "persistent_undo" => self.persistent_undo = next == "true",
            "transparent" => {
                self.transparent = next == "true";
                crate::theme::set_transparent(self.transparent);
            }
            "wrap" => self.run(crate::keymap::Action::ToggleWrap),
            "inlay_hints" => self.run(crate::keymap::Action::ToggleInlayHints),
            "icons" => self.icons = if next == "none" { crate::icons::Icons::None } else { crate::icons::Icons::Nerd },
            "color_swatches" => self.look.swatches = next == "true",
            "rainbow_brackets" => self.look.rainbow = next == "true",
            "ai_completion" => {
                self.ai.setting = next.to_string();
                match crate::ai::provider(next, &self.ai.model) {
                    Ok(p) => self.ai.provider = p,
                    Err(e) => {
                        self.ai.provider = None;
                        problem = Some(e);
                    }
                }
            }
            "zen_width" => self.zen_width = next.parse().unwrap_or(100),
            _ => {}
        }
        let literal = if matches!(next, "true" | "false") || next.parse::<u16>().is_ok() { next.to_string() } else { format!("\"{next}\"") };
        let saved = if cfg!(test) || key == "mode" { Ok(()) } else { crate::config::save_setting(key, &literal) };
        let label = SETTINGS.iter().find(|s| s.0 == key).map_or(key, |s| s.1);
        self.message = Some(match saved {
            Ok(()) if key == "theme" && next == "auto" && !crate::theme::auto_known() => {
                format!("{label}: auto (follows the terminal from the next start)")
            }
            Ok(()) => format!("{label}: {next} (saved)"),
            Err(e) => format!("{label}: {next}, but config.toml could not be saved: {e}"),
        });
        if let Some(p) = problem {
            self.message = Some(format!("{label}: {next} (saved), but {p}"));
        }
        // The list shows the new value, on the same row.
        let selected = self.palette.as_ref().map_or(0, |p| p.selected);
        let input = self.palette.as_ref().map(|p| p.input.clone()).unwrap_or_default();
        let mut p = Palette::new(Mode::Settings, self.settings_items(), input);
        p.selected = selected.min(p.matches.len().saturating_sub(1));
        self.palette = Some(p);
    }
}
