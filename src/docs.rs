//! Reading mode for doc comments: rustdoc, godoc, javadoc, JSDoc, Swift and Python
//! docstrings drawn without their comment markers, with Markdown and @tags styled. The
//! text is not changed, each line still shows as one line, and the block holding the
//! cursor stays raw so it can be edited.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::syntax::Language;

const TEXT: Color = Color::Gray;
const CODE: Color = Color::Cyan;
const DIM: Color = Color::DarkGray;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// `///`, `//!` or a godoc `//` run.
    Slashes,
    /// `/** ... */`
    Star,
    /// `"""..."""` or `'''...'''`
    Docstring,
}

/// A doc comment: its first and last line, inclusive.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Block {
    pub first: usize,
    pub last: usize,
    kind: Kind,
}

impl Block {
    pub fn contains(&self, line: usize) -> bool {
        (self.first..=self.last).contains(&line)
    }
}

fn is_declaration(line: &str) -> bool {
    let l = line.trim_start();
    ["func ", "type ", "var ", "const ", "package "].iter().any(|k| l.starts_with(k)) || l == "var (" || l == "const ("
}

/// The doc comments in a file.
pub fn blocks(language: Language, lines: &[String]) -> Vec<Block> {
    let mut out = Vec::new();
    let mut i = 0;
    let trimmed = |i: usize| lines[i].trim_start();
    while i < lines.len() {
        let t = trimmed(i);
        match language {
            Language::Rust | Language::Swift | Language::C | Language::Cpp if t.starts_with("///") || t.starts_with("//!") => {
                let first = i;
                while i + 1 < lines.len() && (trimmed(i + 1).starts_with("///") || trimmed(i + 1).starts_with("//!")) {
                    i += 1;
                }
                out.push(Block { first, last: i, kind: Kind::Slashes });
            }
            // godoc: a // run right above a declaration.
            Language::Go if t.starts_with("//") && !t.starts_with("//go:") => {
                let first = i;
                while i + 1 < lines.len() && trimmed(i + 1).starts_with("//") {
                    i += 1;
                }
                if i + 1 < lines.len() && is_declaration(&lines[i + 1]) {
                    out.push(Block { first, last: i, kind: Kind::Slashes });
                }
            }
            Language::Java
            | Language::JavaScript
            | Language::TypeScript
            | Language::Tsx
            | Language::Swift
            | Language::C
            | Language::Cpp
            | Language::Rust
                if t.starts_with("/**") && !t.starts_with("/**/") =>
            {
                let first = i;
                while !lines[i].contains("*/") && i + 1 < lines.len() {
                    i += 1;
                }
                out.push(Block { first, last: i, kind: Kind::Star });
            }
            Language::Python if t.starts_with("\"\"\"") || t.starts_with("'''") => {
                // Only a docstring: first in the file, or right under a def or class.
                let prev = (0..i).rev().find(|&j| !lines[j].trim().is_empty());
                let doc = match prev {
                    None => true,
                    Some(j) => {
                        let p = lines[j].trim();
                        p.ends_with(':') && (p.starts_with("def ") || p.starts_with("async def ") || p.starts_with("class "))
                    }
                };
                let quote = &t[..3];
                let first = i;
                // Closed on the same line, or on a later one.
                if t[3..].contains(quote) {
                } else {
                    while i + 1 < lines.len() {
                        i += 1;
                        if lines[i].contains(quote) {
                            break;
                        }
                    }
                }
                if doc {
                    out.push(Block { first, last: i, kind: Kind::Docstring });
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// A line's text without its comment markers.
fn strip(kind: Kind, line: &str, first: bool, last: bool) -> String {
    let t = line.trim_start();
    let s = match kind {
        Kind::Slashes => t.strip_prefix("///").or_else(|| t.strip_prefix("//!")).or_else(|| t.strip_prefix("//")).unwrap_or(t),
        Kind::Star => {
            let mut s = t;
            if first {
                s = s.strip_prefix("/**").unwrap_or(s);
            }
            if last && let Some(at) = s.rfind("*/") {
                s = &s[..at];
            }
            if !first {
                s = s.strip_prefix('*').unwrap_or(s);
            }
            s.trim_end()
        }
        Kind::Docstring => t.trim_start_matches("\"\"\"").trim_start_matches("'''").trim_end().trim_end_matches("\"\"\"").trim_end_matches("'''"),
    };
    s.strip_prefix(' ').unwrap_or(s).to_string()
}

/// Inline Markdown and javadoc: `code`, **bold**, *italic*, [links](..), {@code x}, {@link X}.
pub fn inline(text: &str, base: Style) -> Vec<Span<'static>> {
    // HTML that javadoc uses, as Markdown.
    let text = text
        .replace("<code>", "`")
        .replace("</code>", "`")
        .replace("<b>", "**")
        .replace("</b>", "**")
        .replace("<strong>", "**")
        .replace("</strong>", "**")
        .replace("<i>", "*")
        .replace("</i>", "*")
        .replace("<em>", "*")
        .replace("</em>", "*")
        .replace("<p>", "")
        .replace("</p>", "")
        .replace("<br>", "")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut Vec<Span<'static>>| {
        if !run.is_empty() {
            out.push(Span::styled(std::mem::take(run), base));
        }
    };
    let find = |from: usize, pat: &str| -> Option<usize> {
        let p: Vec<char> = pat.chars().collect();
        (from..chars.len()).find(|&k| chars[k..].starts_with(&p))
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let rest: String = chars[i..].iter().take(12).collect();
        // {@code x} and {@link X}
        if rest.starts_with("{@")
            && let Some(end) = find(i, "}")
        {
            let inner: String = chars[i + 2..end].iter().collect();
            let (tag, body) = inner.split_once(' ').unwrap_or((&inner, ""));
            flush(&mut run, &mut out);
            let shown = if body.is_empty() { tag.to_string() } else { body.to_string() };
            let style = match tag {
                "code" | "literal" => Style::default().fg(CODE),
                _ => Style::default().fg(CODE).add_modifier(Modifier::UNDERLINED),
            };
            out.push(Span::styled(shown, style));
            i = end + 1;
            continue;
        }
        if c == '`'
            && let Some(end) = find(i + 1, "`")
        {
            flush(&mut run, &mut out);
            out.push(Span::styled(chars[i + 1..end].iter().collect::<String>(), Style::default().fg(CODE)));
            i = end + 1;
            continue;
        }
        if rest.starts_with("**")
            && let Some(end) = find(i + 2, "**")
        {
            flush(&mut run, &mut out);
            out.push(Span::styled(chars[i + 2..end].iter().collect::<String>(), base.fg(crate::theme::theme().strong).add_modifier(Modifier::BOLD)));
            i = end + 2;
            continue;
        }
        // *italic* or _italic_, not inside a word.
        if (c == '*' || c == '_')
            && (i == 0 || !chars[i - 1].is_alphanumeric())
            && chars.get(i + 1).is_some_and(|n| !n.is_whitespace())
            && let Some(end) = find(i + 1, &c.to_string())
            && end > i + 1
            && chars.get(end + 1).is_none_or(|n| !n.is_alphanumeric())
        {
            flush(&mut run, &mut out);
            out.push(Span::styled(chars[i + 1..end].iter().collect::<String>(), base.add_modifier(Modifier::ITALIC)));
            i = end + 1;
            continue;
        }
        // [text](url) or [text]: the text, underlined.
        if c == '['
            && let Some(close) = find(i + 1, "]")
        {
            let label: String = chars[i + 1..close].iter().collect();
            let mut next = close + 1;
            if chars.get(next) == Some(&'(')
                && let Some(end) = find(next, ")")
            {
                next = end + 1;
            }
            flush(&mut run, &mut out);
            let label = label.trim_matches('`').to_string();
            out.push(Span::styled(label, Style::default().fg(CODE).add_modifier(Modifier::UNDERLINED)));
            i = next;
            continue;
        }
        run.push(c);
        i += 1;
    }
    flush(&mut run, &mut out);
    out
}

/// One stripped line, styled: headings, fences, lists and @tags.
fn render_text(text: &str, in_fence: &mut bool) -> Vec<Span<'static>> {
    let base = Style::default().fg(TEXT);
    let t = text.trim_start();
    if t.starts_with("```") {
        *in_fence = !*in_fence;
        return vec![Span::styled("┄".repeat(12), Style::default().fg(DIM))];
    }
    if *in_fence {
        return vec![Span::styled(text.to_string(), Style::default().fg(CODE))];
    }
    if let Some(h) = t.strip_prefix('#') {
        let h = h.trim_start_matches('#').trim();
        return vec![Span::styled(h.to_string(), Style::default().fg(crate::theme::theme().strong).add_modifier(Modifier::BOLD))];
    }
    if let Some(tag) = t.strip_prefix('@') {
        let (name, rest) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
        let rest = rest.trim_start();
        let label = Style::default().fg(DIM).add_modifier(Modifier::BOLD);
        let mut spans = vec![Span::styled(format!("{name} "), label)];
        match name {
            "param" | "throws" | "exception" | "tparam" => {
                let (what, desc) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                spans.push(Span::styled(what.to_string(), Style::default().fg(CODE)));
                spans.push(Span::styled("  ", base));
                spans.extend(inline(desc.trim_start(), base));
            }
            _ => spans.extend(inline(rest, base)),
        }
        return spans;
    }
    let indent = text.len() - t.len();
    for bullet in ["- ", "* ", "+ "] {
        if let Some(item) = t.strip_prefix(bullet) {
            let mut spans = vec![Span::styled(format!("{}• ", " ".repeat(indent)), Style::default().fg(DIM))];
            spans.extend(inline(item, base));
            return spans;
        }
    }
    inline(text, base)
}

/// The block's lines in reading mode, one per line of the block.
pub fn render(block: &Block, lines: &[String]) -> Vec<Line<'static>> {
    let mut in_fence = false;
    let indent: String = lines[block.first].chars().take_while(|c| c.is_whitespace()).collect();
    (block.first..=block.last)
        .map(|i| {
            let text = strip(block.kind, &lines[i], i == block.first, i == block.last);
            let mut spans = vec![Span::raw(indent.clone()), Span::styled("▎ ", Style::default().fg(DIM))];
            if !text.trim().is_empty() || in_fence {
                spans.extend(render_text(&text, &mut in_fence));
            }
            Line::from(spans)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        s.lines().map(String::from).collect()
    }

    fn plain(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn finds_doc_comments() {
        let rust = lines("/// Adds.\n/// More.\nfn add() {}\n// plain\nfn b() {}\n");
        assert_eq!(blocks(Language::Rust, &rust), vec![Block { first: 0, last: 1, kind: Kind::Slashes }]);
        let go = lines("// Add adds.\nfunc Add() {}\n\n// not a doc\n\nx := 1\n");
        assert_eq!(blocks(Language::Go, &go).len(), 1);
        let java = lines("/**\n * Adds {@code a}.\n * @param a the first\n */\nint add(int a);\n");
        assert_eq!(blocks(Language::Java, &java), vec![Block { first: 0, last: 3, kind: Kind::Star }]);
        let py = lines("def f():\n    \"\"\"Does f.\n\n    More.\n    \"\"\"\n    x = \"\"\"not a doc\"\"\"\n");
        assert_eq!(blocks(Language::Python, &py), vec![Block { first: 1, last: 4, kind: Kind::Docstring }]);
    }

    #[test]
    fn renders_without_markers() {
        let java = lines("    /**\n     * Adds {@code a} to <b>b</b>.\n     * @param a the first\n     */");
        let b = blocks(Language::Java, &java)[0];
        let out: Vec<String> = render(&b, &java).iter().map(plain).collect();
        assert_eq!(out, ["    ▎ ", "    ▎ Adds a to b.", "    ▎ param a  the first", "    ▎ "]);

        let rust = lines("/// Returns `x`, see [`Vec`](std::vec).\n/// # Examples\n/// ```\n/// let a = 1;\n/// ```");
        let b = blocks(Language::Rust, &rust)[0];
        let out: Vec<String> = render(&b, &rust).iter().map(plain).collect();
        assert_eq!(out[0], "▎ Returns x, see Vec.");
        assert_eq!(out[1], "▎ Examples");
        assert_eq!(out[3], "▎ let a = 1;");
    }
}
