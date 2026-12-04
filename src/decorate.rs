//! Colors drawn over the syntax colors: TODO comments (todo.rs), color swatches (a hex,
//! rgb() or hsl() value on its own color, as nvim-colorizer) and rainbow brackets (each
//! nesting level of (), [] and {} in its own color, as rainbow-delimiters). Worked out once
//! per revision of a file and kept on its editor.

use std::sync::OnceLock;

use ratatui::style::{Color, Modifier, Style};
use regex::Regex;

use crate::syntax::Language;

/// What the settings turn on: `color_swatches` and `rainbow_brackets`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Look {
    pub swatches: bool,
    pub rainbow: bool,
}

/// The bracket colors by depth: named colors, so a bundled theme draws them in its own.
pub const RAINBOW: [Color; 6] = [Color::Yellow, Color::Magenta, Color::Blue, Color::Cyan, Color::Green, Color::Red];

/// How a run of text is drawn over its syntax color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Patch {
    /// A TODO comment's keyword: its kind's color, bold.
    Keyword(Color),
    /// The rest of a TODO comment: its kind's color, dimmer.
    Tint(Color),
    /// A color value on its own color, with text that reads on it.
    Swatch(Color, Color),
    /// A bracket at some depth.
    Bracket(Color),
}

impl Patch {
    pub fn apply(self, style: Style) -> Style {
        match self {
            Patch::Keyword(c) => style.fg(c).add_modifier(Modifier::BOLD),
            Patch::Tint(c) => style.fg(c).add_modifier(Modifier::DIM),
            Patch::Swatch(bg, fg) => style.bg(bg).fg(fg),
            Patch::Bracket(c) => style.fg(c),
        }
    }
}

/// A run of text, in bytes, and how it is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Deco {
    pub start: usize,
    pub end: usize,
    pub patch: Patch,
}

/// The decorations of an editor's text, for one revision.
#[derive(Default)]
pub struct Cache {
    key: Option<(u64, Look)>,
    /// Sorted by start; they may nest (a TODO keyword inside its comment's tint).
    pub decos: Vec<Deco>,
}

impl Cache {
    /// The decorations that start in bytes `start..end` (a line), in order: a later one is
    /// drawn over an earlier one. None crosses a line break, so these are all of the line's.
    pub fn within(&self, start: usize, end: usize) -> &[Deco] {
        let a = self.decos.partition_point(|d| d.start < start);
        let b = self.decos.partition_point(|d| d.start < end);
        &self.decos[a..b.max(a)]
    }
}

/// Files where CSS colors are written: rgb() and hsl(), and the short #rgb.
fn css_like(language: Option<Language>) -> bool {
    matches!(language, Some(Language::Css | Language::Html | Language::JavaScript | Language::TypeScript | Language::Tsx))
}

fn hex_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(^|[^\w&#])#([0-9a-fA-F]{8}|[0-9a-fA-F]{6}|[0-9a-fA-F]{3,4})\b").expect("valid"))
}

fn css_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        let n = r"\s*([\d.]+%?)(?:deg)?\s*";
        let alpha = r"(?:[,/]\s*[\d.]+%?\s*)?";
        Regex::new(&format!(r"\b(rgba?|hsla?)\({n}[,\s]{n}[,\s]{n}{alpha}\)")).expect("valid")
    })
}

/// The color a hex value names: `abc`, `aabbcc`, or either with alpha (dropped).
pub fn hex(digits: &str) -> Option<(u8, u8, u8)> {
    let d: Vec<u8> = digits.chars().map(|c| c.to_digit(16).map(|v| v as u8)).collect::<Option<_>>()?;
    match d.len() {
        3 | 4 => Some((d[0] * 17, d[1] * 17, d[2] * 17)),
        6 | 8 => Some((d[0] * 16 + d[1], d[2] * 16 + d[3], d[4] * 16 + d[5])),
        _ => None,
    }
}

/// The color of rgb(r, g, b) or hsl(h, s%, l%) from its three numbers.
pub fn css(function: &str, a: &str, b: &str, c: &str) -> Option<(u8, u8, u8)> {
    let num = |s: &str| s.trim_end_matches('%').parse::<f64>().ok();
    let (x, y, z) = (num(a)?, num(b)?, num(c)?);
    if function.starts_with("rgb") {
        let ch = |s: &str, v: f64| (if s.ends_with('%') { v * 255.0 / 100.0 } else { v }).round().clamp(0.0, 255.0) as u8;
        return Some((ch(a, x), ch(b, y), ch(c, z)));
    }
    let (h, s, l) = (x.rem_euclid(360.0) / 360.0, (y / 100.0).clamp(0.0, 1.0), (z / 100.0).clamp(0.0, 1.0));
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let f = |t: f64| {
        let t = t.rem_euclid(1.0);
        let v = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        (v * 255.0).round() as u8
    };
    Some((f(h + 1.0 / 3.0), f(h), f(h - 1.0 / 3.0)))
}

/// A swatch for a color: the color behind, black or white text, whichever reads.
fn swatch((r, g, b): (u8, u8, u8)) -> Patch {
    let luma = 0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64;
    Patch::Swatch(Color::Rgb(r, g, b), if luma > 140.0 { Color::Rgb(0, 0, 0) } else { Color::Rgb(255, 255, 255) })
}

/// The color values in `text`, each on its own color.
pub fn swatches(text: &str, language: Option<Language>) -> Vec<Deco> {
    let mut out = Vec::new();
    let css_file = css_like(language);
    for c in hex_re().captures_iter(text) {
        let Some(digits) = c.get(2) else { continue };
        // In code a #abc is as often an issue number or an anchor as a color.
        if !css_file && digits.len() < 6 {
            continue;
        }
        if let Some(rgb) = hex(digits.as_str()) {
            out.push(Deco { start: digits.start() - 1, end: digits.end(), patch: swatch(rgb) });
        }
    }
    if css_file {
        for c in css_re().captures_iter(text) {
            let (Some(all), Some(f)) = (c.get(0), c.get(1)) else { continue };
            if let Some(rgb) = css(f.as_str(), &c[2], &c[3], &c[4]) {
                out.push(Deco { start: all.start(), end: all.end(), patch: swatch(rgb) });
            }
        }
    }
    out
}

/// The brackets of `tree` outside strings and comments, each in the color of its depth.
pub fn rainbow(tree: &tree_sitter::Tree) -> Vec<Deco> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        let kind = node.kind();
        let skip = node.is_named() && (kind.contains("string") || kind.contains("comment") || kind.contains("regex"));
        if !skip && !node.is_named() && node.child_count() == 0 {
            match kind {
                "(" | "[" | "{" => {
                    out.push(Deco { start: node.start_byte(), end: node.end_byte(), patch: Patch::Bracket(RAINBOW[depth % RAINBOW.len()]) });
                    depth += 1;
                }
                ")" | "]" | "}" => {
                    depth = depth.saturating_sub(1);
                    out.push(Deco { start: node.start_byte(), end: node.end_byte(), patch: Patch::Bracket(RAINBOW[depth % RAINBOW.len()]) });
                }
                _ => {}
            }
        }
        if !skip && cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return out;
            }
        }
    }
}

/// Every decoration of `text`: brackets first, so a TODO or a swatch draws over them.
pub fn compute(text: &str, highlights: Option<&[crate::syntax::Span]>, language: Option<Language>, look: Look, brackets: Vec<Deco>) -> Vec<Deco> {
    let mut out = brackets;
    if look.swatches && text.len() < MAX_BYTES {
        out.extend(swatches(text, language));
    }
    if let Some(spans) = highlights {
        for t in crate::todo::find(text, spans) {
            let color = crate::todo::color(t.kind);
            out.push(Deco { start: t.keyword_end, end: t.end, patch: Patch::Tint(color) });
            out.push(Deco { start: t.start, end: t.keyword_end, patch: Patch::Keyword(color) });
        }
    }
    // Stable: at one start the one pushed later (a keyword) still draws over the other.
    out.sort_by_key(|d| d.start);
    out
}

/// Bigger files get no swatches or brackets: working them out on every edit would show.
const MAX_BYTES: usize = 1024 * 1024;

impl crate::editor::Editor {
    /// Works the decorations out again when the text or the settings changed. Call after
    /// `file.update_highlights`.
    pub fn update_decorations(&mut self, look: Look) {
        let revision = self.file.revision();
        if self.deco.key == Some((revision, look)) {
            return;
        }
        let language = self.file.language;
        // Prose and tables have no brackets to match.
        let code = !matches!(language, None | Some(Language::Markdown | Language::Csv | Language::Tsv | Language::Diff));
        let brackets = match self.file.tree() {
            Some(tree) if look.rainbow && code && tree.root_node().end_byte() < MAX_BYTES => rainbow(tree),
            _ => Vec::new(),
        };
        let text = self.file.text.to_string();
        self.deco.decos = compute(&text, self.file.highlights(), language, look, brackets);
        self.deco.key = Some((revision, look));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_todo_comment_has_its_keyword_and_a_tint() {
        let src = "fn a() {} // FIXME: later\n";
        let spans = crate::syntax::highlight(crate::syntax::Language::Rust, src.as_bytes()).unwrap();
        let decos = compute(src, Some(&spans), Some(crate::syntax::Language::Rust), Look::default(), Vec::new());
        let at = src.find("FIXME").unwrap();
        assert_eq!(decos[0], Deco { start: at, end: at + 6, patch: Patch::Keyword(Color::Red) });
        assert_eq!(decos[1], Deco { start: at + 6, end: src.len() - 1, patch: Patch::Tint(Color::Red) });
        let cache = Cache { key: None, decos };
        assert_eq!(cache.within(0, 5).len(), 0);
        assert_eq!(cache.within(0, src.len()).len(), 2);
    }

    #[test]
    fn colors_are_read_from_hex_rgb_and_hsl() {
        assert_eq!(hex("fff"), Some((255, 255, 255)));
        assert_eq!(hex("1e90ffcc"), Some((30, 144, 255)));
        assert_eq!(css("rgb", "255", "0", "50%"), Some((255, 0, 128)));
        assert_eq!(css("hsl", "120", "100%", "50%"), Some((0, 255, 0)));
        assert_eq!(css("hsla", "0", "100%", "50%"), Some((255, 0, 0)));
        let src = "a { color: #f00; background: rgba(0, 0, 255, 0.5); border: hsl(120deg 100% 25%); }\n";
        let found = swatches(src, Some(Language::Css));
        let texts: Vec<&str> = found.iter().map(|d| &src[d.start..d.end]).collect();
        assert_eq!(texts, ["#f00", "rgba(0, 0, 255, 0.5)", "hsl(120deg 100% 25%)"]);
        // Dark text on a light color, light on a dark one.
        assert_eq!(found[0].patch, Patch::Swatch(Color::Rgb(255, 0, 0), Color::Rgb(255, 255, 255)));
        assert_eq!(swatch((250, 250, 200)), Patch::Swatch(Color::Rgb(250, 250, 200), Color::Rgb(0, 0, 0)));
        // In code only the long forms, never an issue number or an HTML entity.
        let go = "// see #123 and &#123; color := \"#00ff00\"\n";
        let texts: Vec<&str> = swatches(go, Some(Language::Go)).iter().map(|d| &go[d.start..d.end]).collect();
        assert_eq!(texts, ["#00ff00"]);
    }

    #[test]
    fn brackets_cycle_by_depth_outside_strings_and_comments() {
        let src = "fn a() { let v = [(1)]; } // (x)\nconst S: &str = \"(\";\n";
        let tree = crate::syntax::parse(Language::Rust, src.as_bytes()).unwrap();
        let found = rainbow(&tree);
        let shown: Vec<(&str, Color)> = found.iter().map(|d| (&src[d.start..d.end], match d.patch { Patch::Bracket(c) => c, _ => Color::Reset })).collect();
        assert_eq!(
            shown,
            [
                ("(", RAINBOW[0]),
                (")", RAINBOW[0]),
                ("{", RAINBOW[0]),
                ("[", RAINBOW[1]),
                ("(", RAINBOW[2]),
                (")", RAINBOW[2]),
                ("]", RAINBOW[1]),
                ("}", RAINBOW[0]),
            ]
        );
    }
}
