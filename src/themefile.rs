//! Color themes from files: `<config dir>/themes/<name>.toml`, listed in Color Theme next to
//! the bundled ones and chosen like them (`theme = "<name>"` in config.toml).
//!
//! A file starts from a bundled theme (`base`, "dark" when left out) and sets only what it
//! changes; `codeos theme new <name>` writes one with every key filled in to edit, and
//! `codeos theme check <file>` reports what is wrong with one.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use ratatui::style::Color;

use crate::theme::{Palette, Syntax, THEMES, Theme};

const TOP: &[&str] = &["base", "accent", "selection", "row", "strong", "exec", "guides", "conflict", "reference", "palette", "syntax"];
const PALETTE: &[&str] = &["background", "foreground", "ansi"];
const SYNTAX: &[&str] = &[
    "keyword", "function", "macros", "types", "string", "escape", "comment", "number", "property", "attribute", "tag", "module", "parameter",
];

/// A color as a theme file writes it: `#rrggbb`, a terminal color name, or 0 to 255.
pub fn color_text(c: Color) -> String {
    match c {
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        Color::Indexed(n) => n.to_string(),
        Color::Reset => "reset".into(),
        Color::Black => "black".into(),
        Color::Red => "red".into(),
        Color::Green => "green".into(),
        Color::Yellow => "yellow".into(),
        Color::Blue => "blue".into(),
        Color::Magenta => "magenta".into(),
        Color::Cyan => "cyan".into(),
        Color::Gray => "gray".into(),
        Color::DarkGray => "darkgray".into(),
        Color::LightRed => "lightred".into(),
        Color::LightGreen => "lightgreen".into(),
        Color::LightYellow => "lightyellow".into(),
        Color::LightBlue => "lightblue".into(),
        Color::LightMagenta => "lightmagenta".into(),
        Color::LightCyan => "lightcyan".into(),
        Color::White => "white".into(),
    }
}

fn color(v: &toml::Value, key: &str) -> Result<Color, String> {
    let s = v.as_str().ok_or_else(|| format!("{key}: a color is a string such as \"#61afef\""))?;
    Color::from_str(s).map_err(|_| format!("{key}: {s:?} is not a color (use \"#rrggbb\", a name such as \"blue\", or 0 to 255)"))
}

fn colors<const N: usize>(v: &toml::Value, key: &str) -> Result<[Color; N], String> {
    let list = v.as_array().filter(|a| a.len() == N).ok_or_else(|| format!("{key}: a list of {N} colors"))?;
    let mut out = [Color::Reset; N];
    for (i, c) in list.iter().enumerate() {
        out[i] = color(c, &format!("{key}[{}]", i + 1))?;
    }
    Ok(out)
}

fn unknown(table: &toml::Table, known: &[&str], section: &str) -> Result<(), String> {
    let extra: Vec<&String> = table.keys().filter(|k| !known.contains(&k.as_str())).collect();
    if extra.is_empty() {
        return Ok(());
    }
    let place = if section.is_empty() { String::new() } else { format!(" in [{section}]") };
    Err(format!("unknown key{} {}{place}; known: {}", if extra.len() > 1 { "s" } else { "" }, extra.iter().map(|k| format!("{k:?}")).collect::<Vec<_>>().join(", "), known.join(", ")))
}

/// A theme from a file's text.
pub fn parse(text: &str) -> Result<Theme, String> {
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.message().to_string())?;
    unknown(&table, TOP, "")?;
    let base_name = match table.get("base") {
        Some(v) => v.as_str().ok_or("base: the name of a bundled theme")?,
        None => "dark",
    };
    let base = THEMES
        .iter()
        .find(|t| t.0 == base_name)
        .map(|t| t.1)
        .ok_or_else(|| format!("base: {base_name:?} is not a bundled theme ({})", THEMES.iter().map(|t| t.0).collect::<Vec<_>>().join(", ")))?;
    let mut t = base.clone();
    for (key, slot) in [("accent", &mut t.accent), ("selection", &mut t.selection), ("row", &mut t.row), ("strong", &mut t.strong), ("exec", &mut t.exec)] {
        if let Some(v) = table.get(key) {
            *slot = color(v, key)?;
        }
    }
    if let Some(v) = table.get("guides") {
        t.guides = colors::<6>(v, "guides")?;
    }
    if let Some(v) = table.get("conflict") {
        let list = v.as_array().filter(|a| a.len() == 3).ok_or("conflict: 3 pairs [plain, with the cursor], for yours, the base and theirs")?;
        for (i, pair) in list.iter().enumerate() {
            let [a, b] = colors::<2>(pair, &format!("conflict[{}]", i + 1))?;
            t.conflict[i] = (a, b);
        }
    }
    if let Some(v) = table.get("reference") {
        t.reference = colors::<2>(v, "reference")?;
    }
    if let Some(v) = table.get("palette") {
        let p = v.as_table().ok_or("palette: a [palette] table")?;
        unknown(p, PALETTE, "palette")?;
        let get = |k: &str| p.get(k);
        let mut pal = match t.palette.clone() {
            Some(p) => p,
            None => {
                let missing: Vec<&&str> = PALETTE.iter().filter(|k| get(k).is_none()).collect();
                if !missing.is_empty() {
                    return Err(format!("[palette] needs {} (base {base_name:?} has no palette of its own to start from)", missing.iter().map(|k| k.to_string()).collect::<Vec<_>>().join(", ")));
                }
                Palette { bg: Color::Reset, fg: Color::Reset, ansi: [Color::Reset; 16] }
            }
        };
        if let Some(v) = get("background") {
            pal.bg = color(v, "palette.background")?;
        }
        if let Some(v) = get("foreground") {
            pal.fg = color(v, "palette.foreground")?;
        }
        if let Some(v) = get("ansi") {
            pal.ansi = colors::<16>(v, "palette.ansi")?;
        }
        t.palette = Some(pal);
    }
    if let Some(v) = table.get("syntax") {
        let s = v.as_table().ok_or("syntax: a [syntax] table")?;
        unknown(s, SYNTAX, "syntax")?;
        let mut syn = match t.syntax.clone() {
            Some(s) => s,
            None => {
                let missing: Vec<&&str> = SYNTAX.iter().filter(|k| !s.contains_key(**k)).collect();
                if !missing.is_empty() {
                    return Err(format!("[syntax] needs {} (base {base_name:?} has no syntax colors of its own to start from)", missing.iter().map(|k| k.to_string()).collect::<Vec<_>>().join(", ")));
                }
                Syntax {
                    keyword: Color::Reset,
                    function: Color::Reset,
                    macros: Color::Reset,
                    types: Color::Reset,
                    string: Color::Reset,
                    escape: Color::Reset,
                    comment: Color::Reset,
                    number: Color::Reset,
                    property: Color::Reset,
                    attribute: Color::Reset,
                    tag: Color::Reset,
                    module: Color::Reset,
                    parameter: Color::Reset,
                }
            }
        };
        let slots = [
            ("keyword", &mut syn.keyword),
            ("function", &mut syn.function),
            ("macros", &mut syn.macros),
            ("types", &mut syn.types),
            ("string", &mut syn.string),
            ("escape", &mut syn.escape),
            ("comment", &mut syn.comment),
            ("number", &mut syn.number),
            ("property", &mut syn.property),
            ("attribute", &mut syn.attribute),
            ("tag", &mut syn.tag),
            ("module", &mut syn.module),
            ("parameter", &mut syn.parameter),
        ];
        for (key, slot) in slots {
            if let Some(v) = s.get(key) {
                *slot = color(v, &format!("syntax.{key}"))?;
            }
        }
        t.syntax = Some(syn);
    }
    Ok(t)
}

fn q(c: Color) -> String {
    format!("\"{}\"", color_text(c))
}

fn list(cs: &[Color]) -> String {
    cs.iter().map(|c| q(*c)).collect::<Vec<_>>().join(", ")
}

/// A complete theme file for `t`, every key written out with what it colors.
pub fn to_toml(name: &str, base: &str, t: &Theme) -> String {
    let mut out = format!(
        "# CodeOS color theme \"{name}\". Choose it in Color Theme (vim Space C) or with\n\
         # theme = \"{name}\" in config.toml. Colors: \"#rrggbb\", a terminal color name (black, red,\n\
         # green, yellow, blue, magenta, cyan, gray, darkgray, lightred ... white, reset) or 0 to 255.\n\
         # Any key left out keeps the base theme's color. Check it: codeos theme check {name}\n\n\
         base = \"{base}\"\n\n\
         accent = {}      # focus, links, the prompt marker\n\
         selection = {}   # selected text\n\
         row = {}         # the cursor's line, the picked row in lists\n\
         strong = {}      # titles, the active tab, the cursor's line number\n\
         exec = {}        # the line the debugger stopped on\n\
         # indent guides, one per depth (they repeat)\n\
         guides = [{}]\n\
         # merge conflicts: [plain, with the cursor in it] for yours, the base, theirs\n\
         conflict = [[{}, {}], [{}, {}], [{}, {}]]\n\
         # other uses of the symbol under the cursor: [read, write]\n\
         reference = [{}, {}]\n",
        q(t.accent),
        q(t.selection),
        q(t.row),
        q(t.strong),
        q(t.exec),
        list(&t.guides),
        q(t.conflict[0].0),
        q(t.conflict[0].1),
        q(t.conflict[1].0),
        q(t.conflict[1].1),
        q(t.conflict[2].0),
        q(t.conflict[2].1),
        q(t.reference[0]),
        q(t.reference[1]),
    );
    match &t.palette {
        Some(p) => out.push_str(&format!(
            "\n# The theme's own colors. Every color drawn by name (red, blue ...) goes through ansi,\n\
             # in the order black red green yellow blue magenta cyan white, then the 8 bright ones.\n\
             # Leave [palette] out to follow the terminal's colors instead.\n\
             [palette]\nbackground = {}\nforeground = {}\nansi = [{}]\n",
            q(p.bg),
            q(p.fg),
            list(&p.ansi)
        )),
        None => out.push_str(
            "\n# No [palette]: text and background follow the terminal's own colors. Add one with\n\
             # background, foreground and ansi (16 colors) to bring your own.\n",
        ),
    }
    match &t.syntax {
        Some(s) => out.push_str(&format!(
            "\n# Syntax colors; comment is drawn italic.\n[syntax]\nkeyword = {}\nfunction = {}\nmacros = {}\ntypes = {}\nstring = {}\nescape = {}\ncomment = {}\nnumber = {}\nproperty = {}\nattribute = {}\ntag = {}\nmodule = {}\nparameter = {}\n",
            q(s.keyword),
            q(s.function),
            q(s.macros),
            q(s.types),
            q(s.string),
            q(s.escape),
            q(s.comment),
            q(s.number),
            q(s.property),
            q(s.attribute),
            q(s.tag),
            q(s.module),
            q(s.parameter)
        )),
        None => out.push_str("\n# No [syntax]: code uses the terminal's colors. Add one with keyword, function, macros,\n# types, string, escape, comment, number, property, attribute, tag, module, parameter.\n"),
    }
    out
}

/// The `.toml` files in `dir` as themes named by their file name, and the errors of those
/// that failed. A bundled theme's name is taken by the bundled theme.
pub fn load_dir(dir: &Path) -> (Vec<(String, Theme)>, Vec<String>) {
    let mut themes = Vec::new();
    let mut errors = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else { return (themes, errors) };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "toml")).collect();
    paths.sort();
    let mut seen = BTreeSet::new();
    for path in paths {
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        if THEMES.iter().any(|t| t.0 == name) || name == "auto" || !seen.insert(name.clone()) {
            errors.push(format!("{}: the name {name:?} is taken; rename the file", path.display()));
            continue;
        }
        match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| parse(&t)) {
            Ok(t) => themes.push((name, t)),
            Err(e) => errors.push(format!("{}: {e}", path.display())),
        }
    }
    (themes, errors)
}

fn rgb(c: Color) -> Option<(u8, u8, u8)> {
    match c {
        Color::Rgb(r, g, b) => Some((r, g, b)),
        _ => None,
    }
}

/// WCAG contrast ratio of two colors (1 to 21).
fn contrast(a: (u8, u8, u8), b: (u8, u8, u8)) -> f64 {
    let lum = |(r, g, b): (u8, u8, u8)| {
        let ch = |v: u8| {
            let v = v as f64 / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(r) + 0.7152 * ch(g) + 0.0722 * ch(b)
    };
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// Colors hard to read on the theme's background: text under 4.5:1 (on the background, the
/// selection and the cursor row), syntax colors under 3:1, comments under 2:1. The bundled
/// themes pass. Only for `#rrggbb` colors.
pub fn readability(t: &Theme) -> Vec<String> {
    let Some(p) = &t.palette else { return Vec::new() };
    let Some(bg) = rgb(p.bg) else { return Vec::new() };
    let mut out = Vec::new();
    let mut check = |name: &str, c: Color, on: (u8, u8, u8), on_name: &str, min: f64| {
        if let Some(c) = rgb(c) {
            let r = contrast(c, on);
            if r < min {
                out.push(format!("{name} on {on_name}: contrast {r:.1}:1, below {min}:1"));
            }
        }
    };
    check("palette.foreground", p.fg, bg, "background", 4.5);
    for (key, shade) in [("selection", t.selection), ("row", t.row)] {
        if let Some(s) = rgb(shade) {
            check("palette.foreground", p.fg, s, key, 4.5);
        }
    }
    if let Some(s) = &t.syntax {
        for (key, c) in [
            ("keyword", s.keyword),
            ("function", s.function),
            ("macros", s.macros),
            ("types", s.types),
            ("string", s.string),
            ("escape", s.escape),
            ("number", s.number),
            ("property", s.property),
            ("attribute", s.attribute),
            ("tag", s.tag),
            ("module", s.module),
            ("parameter", s.parameter),
        ] {
            check(&format!("syntax.{key}"), c, bg, "background", 3.0);
        }
        check("syntax.comment", s.comment, bg, "background", 2.0);
    }
    out
}

const USAGE: &str = "\
Usage:
  codeos theme list                       Every theme: bundled and from files
  codeos theme new <name> [--from <base>] Write themes/<name>.toml with every key, from a bundled
                                          theme (one-dark when not given), to edit
  codeos theme check <name or file>       Check a theme file: what is wrong, and colors that are
                                          hard to read on its background (warnings)
  codeos theme path                       The folder theme files go in

Theme files live in <config dir>/themes/<name>.toml (~/.config/codeos/themes). Choose one in
Color Theme (vim Space C, or Preferences: Color Theme) or with theme = \"<name>\" in config.toml.";

/// `codeos theme ...`; the exit code.
pub fn cli(args: &[String]) -> i32 {
    let dir = crate::config::dir().join("themes");
    match args.first().map(String::as_str) {
        Some("list") => {
            for (name, _) in THEMES {
                println!("{name:<16} bundled");
            }
            let (themes, errors) = load_dir(&dir);
            for (name, _) in themes {
                println!("{name:<16} {}", dir.join(format!("{name}.toml")).display());
            }
            for e in &errors {
                eprintln!("error: {e}");
            }
            if errors.is_empty() { 0 } else { 1 }
        }
        Some("path") => {
            println!("{}", dir.display());
            0
        }
        Some("new") => {
            let Some(name) = args.get(1).filter(|n| !n.starts_with('-')) else {
                eprintln!("{USAGE}");
                return 2;
            };
            let base = match args.get(2).map(String::as_str) {
                Some("--from") => match args.get(3) {
                    Some(b) => b.as_str(),
                    None => {
                        eprintln!("{USAGE}");
                        return 2;
                    }
                },
                Some(other) => {
                    eprintln!("codeos theme new: unknown option {other}\n\n{USAGE}");
                    return 2;
                }
                None => "one-dark",
            };
            let Some((_, theme)) = THEMES.iter().find(|t| t.0 == base) else {
                eprintln!("codeos theme new: {base:?} is not a bundled theme ({})", THEMES.iter().map(|t| t.0).collect::<Vec<_>>().join(", "));
                return 1;
            };
            if THEMES.iter().any(|t| t.0 == name) || name == "auto" || name.contains(['/', '\\']) {
                eprintln!("codeos theme new: {name:?} can't be a theme file's name");
                return 1;
            }
            let path = dir.join(format!("{name}.toml"));
            if path.exists() {
                eprintln!("codeos theme new: {} already exists", path.display());
                return 1;
            }
            let written = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, to_toml(name, base, theme)));
            match written {
                Ok(()) => {
                    println!("{}", path.display());
                    0
                }
                Err(e) => {
                    eprintln!("codeos theme new: {}: {e}", path.display());
                    1
                }
            }
        }
        Some("check") => {
            let Some(arg) = args.get(1) else {
                eprintln!("{USAGE}");
                return 2;
            };
            let path = if Path::new(arg).exists() { PathBuf::from(arg) } else { dir.join(format!("{arg}.toml")) };
            match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| parse(&t)) {
                Ok(t) => {
                    let warnings = readability(&t);
                    println!("{}: ok{}", path.display(), if warnings.is_empty() { String::new() } else { format!(", {} readability warning{}", warnings.len(), if warnings.len() > 1 { "s" } else { "" }) });
                    for w in warnings {
                        println!("  warning: {w}");
                    }
                    0
                }
                Err(e) => {
                    println!("{}: {e}", path.display());
                    1
                }
            }
        }
        Some("-h" | "--help") | None => {
            println!("{USAGE}");
            0
        }
        Some(other) => {
            eprintln!("codeos theme: unknown command {other:?}\n\n{USAGE}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundled_theme_survives_a_round_trip() {
        for (name, theme) in THEMES {
            let text = to_toml("mine", name, theme);
            assert_eq!(&parse(&text).unwrap(), *theme, "{name}\n{text}");
        }
    }

    #[test]
    fn a_file_changes_only_what_it_sets() {
        let t = parse("base = \"one-dark\"\naccent = \"#ff0000\"\n[syntax]\nkeyword = \"magenta\"\n").unwrap();
        let base = THEMES.iter().find(|t| t.0 == "one-dark").unwrap().1;
        assert_eq!(t.accent, Color::Rgb(255, 0, 0));
        assert_eq!(t.syntax.as_ref().unwrap().keyword, Color::Magenta);
        assert_eq!(t.syntax.as_ref().unwrap().string, base.syntax.as_ref().unwrap().string);
        assert_eq!(t.palette, base.palette);
    }

    #[test]
    fn mistakes_say_what_and_where() {
        assert!(parse("acent = \"red\"").unwrap_err().contains("unknown key \"acent\""));
        assert!(parse("accent = \"bluish\"").unwrap_err().contains("accent: \"bluish\" is not a color"));
        assert!(parse("guides = [\"red\"]").unwrap_err().contains("guides: a list of 6 colors"));
        assert!(parse("base = \"nope\"").unwrap_err().contains("not a bundled theme"));
        // dark has no palette to start from, so a partial one is missing keys.
        assert!(parse("[palette]\nbackground = \"#000000\"").unwrap_err().contains("needs foreground, ansi"));
        assert!(parse("[syntax]\nkeword = \"red\"").unwrap_err().contains("in [syntax]"));
    }

    #[test]
    fn readability_flags_low_contrast_only() {
        assert!((contrast((0, 0, 0), (255, 255, 255)) - 21.0).abs() < 0.01);
        let low = parse("base = \"one-dark\"\n[syntax]\nkeyword = \"#30343c\"\n").unwrap();
        let w = readability(&low);
        assert!(w.iter().any(|w| w.starts_with("syntax.keyword on background")), "{w:?}");
        for (name, t) in THEMES {
            assert!(readability(t).is_empty(), "{name}: {:?}", readability(t));
        }
        // dark follows the terminal: nothing to measure.
        assert!(readability(THEMES[0].1).is_empty());
    }

    #[test]
    fn a_folder_loads_its_files_and_reports_bad_ones() {
        let dir = std::env::temp_dir().join(format!("codeos-themes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ocean.toml"), "base = \"one-dark\"\naccent = \"#00aaff\"\n").unwrap();
        std::fs::write(dir.join("broken.toml"), "accent = 3\n").unwrap();
        std::fs::write(dir.join("dark.toml"), "").unwrap();
        let (themes, errors) = load_dir(&dir);
        assert_eq!(themes.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), vec!["ocean"]);
        assert_eq!(errors.len(), 2, "{errors:?}");
        std::fs::remove_dir_all(dir).ok();
    }
}
