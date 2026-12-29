//! Markdown Preview: a Markdown file rendered for reading, in a tab of its own beside the
//! text (Space v). Unlike the reading view (Space m, markdown.rs), a block here may take more
//! rows than its source: paragraphs wrap to the split, tables are boxed, and fenced Mermaid,
//! C4 and OpenAPI blocks are drawn as text diagrams. The preview tab's text is the rendered
//! text, so moving, searching and copying work as in any tab.

pub mod canvas;
pub mod graph;
pub mod mermaid;
pub mod openapi;
pub mod table;
pub mod tab;

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::graphics;
use crate::pictures::{self, Ask, Pictures, Thumb, What};
use crate::theme::theme;
use canvas::{spans_width, width as text_width};

/// The most rows of an image and of a diagram inside a text.
const IMAGE_ROWS: u16 = 30;
const DIAGRAM_ROWS: u16 = 100;

/// A rendered document: its lines and, for each, the source line it came from.
#[derive(Default, Clone)]
pub struct Doc {
    pub lines: Vec<Line<'static>>,
    pub source: Vec<usize>,
    /// The pictures it asked for, in order.
    pub pictures: Vec<Picture>,
}

/// A picture of a document: the one it asked for, and the one it shows meanwhile or for good.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub key: u64,
    pub shown: Option<(u64, Thumb)>,
    /// The file it is of, to look for changes.
    pub file: Option<PathBuf>,
}

/// What pictures a document can have. Without `on` it is text only.
#[derive(Default)]
pub struct Look<'a> {
    on: Option<&'a Pictures>,
    /// The folder of the document, for its images.
    dir: PathBuf,
    /// The pictures the document had before: shown until the new ones are ready.
    before: Vec<Picture>,
    asked: RefCell<Vec<Picture>>,
}

impl<'a> Look<'a> {
    pub fn new(on: &'a Pictures, source: &Path, before: Vec<Picture>) -> Look<'a> {
        Look { on: on.on().then_some(on), dir: source.parent().map(Path::to_path_buf).unwrap_or_default(), before, asked: RefCell::default() }
    }

    /// Why the picture last asked for cannot be drawn.
    fn problem(&self) -> Option<String> {
        self.on?.problem(self.asked.borrow().last()?.key)
    }

    /// The picture to show for `ask`: it, or while it is not ready or cannot be drawn (a
    /// line half typed) the one that was in its place, so the preview does not jump.
    fn picture(&self, ask: Ask) -> Option<Thumb> {
        let file = match &ask.what {
            What::File(path, _) => Some(path.clone()),
            _ => None,
        };
        let on = self.on?;
        let (key, state) = on.show(ask)?;
        let mut asked = self.asked.borrow_mut();
        let shown = match state {
            pictures::Shown::Ready(t) => Some((key, t)),
            _ => self.before.get(asked.len()).and_then(|p| p.shown).filter(|(old, _)| on.has(*old)),
        };
        asked.push(Picture { key, shown, file });
        shown.map(|(_, t)| t)
    }
}

impl Doc {
    fn push(&mut self, line: Line<'static>, from: usize) {
        self.lines.push(line);
        self.source.push(from);
    }

    /// An empty line between blocks, never two. It belongs to the block above, so the line
    /// of a source line is never a blank one.
    fn gap(&mut self) {
        if self.lines.last().is_some_and(|l| spans_width(&l.spans) > 0) {
            let from = self.source.last().copied().unwrap_or(0);
            self.push(Line::default(), from);
        }
    }

    /// The line that shows source line `line`, or the nearest one after it.
    pub fn line_of(&self, line: usize) -> usize {
        self.source.iter().position(|&s| s >= line).unwrap_or(self.source.len().saturating_sub(1))
    }

    /// The text of every line, as the preview tab holds it. A picture's cells are spaces.
    pub fn text(&self) -> String {
        let text = |s: &Span| if graphics::is_cell(s) { " ".to_string() } else { s.content.to_string() };
        self.lines.iter().map(|l| l.spans.iter().map(text).collect::<String>()).collect::<Vec<_>>().join("\n")
    }

    /// The rows of a picture after `left` columns, for `n` source lines from `at` on.
    fn push_picture(&mut self, t: Thumb, left: usize, at: usize, n: usize) {
        for row in 0..t.rows {
            let mut spans = if left > 0 { vec![Span::raw(" ".repeat(left))] } else { Vec::new() };
            spans.extend(graphics::row(t.id, row, t.cols));
            self.push(Line::from(spans), at + row as usize * n / t.rows.max(1) as usize);
        }
    }
}

/// What a preview was rendered from: the source tab's revision (or the file on disk, by
/// modified time and length), the split's width and the pictures' state (`tab::pictures_of`).
pub type DrawnFrom = (Option<u64>, Option<(std::time::SystemTime, u64)>, usize, u64);

/// A preview tab's link to the file it shows.
#[derive(Clone)]
pub struct Shown {
    pub source: PathBuf,
    /// What it was last rendered from: the source tab's revision (or the file on disk) and
    /// the split's width.
    pub from: Option<DrawnFrom>,
    /// The preview's own revision when rendered: a change typed into it is undone.
    pub revision: u64,
    pub doc: Doc,
    /// The source line the source tab's cursor was on when the preview last followed it.
    pub followed: Option<usize>,
}

/// The part of a line from column `left`, at most `width` columns: a wide diagram scrolled
/// sideways.
pub fn cut(line: &Line<'static>, left: usize, width: usize) -> Line<'static> {
    let mut out = Vec::new();
    let mut col = 0;
    for s in &line.spans {
        if graphics::is_cell(s) {
            // A picture's cell is a character and its marks: whole or not at all.
            if col >= left && col < left + width {
                out.push(s.clone());
            }
            col += 1;
            continue;
        }
        let mut piece = String::new();
        for ch in s.content.chars() {
            let w = text_width(ch.encode_utf8(&mut [0; 4]));
            if col >= left && col + w <= left + width {
                piece.push(ch);
            } else if col < left && col + w > left {
                // A wide character cut in half: a space keeps the columns.
                piece.push(' ');
            }
            col += w;
        }
        if !piece.is_empty() {
            out.push(Span::styled(piece, s.style));
        }
    }
    Line::from(out)
}

pub fn dim() -> Style {
    Style::default().fg(Color::DarkGray)
}

/// A whole Markdown document as text, `width` columns wide.
pub fn render(text: &str, width: usize) -> Doc {
    render_with(text, width, &Look::default())
}

/// Under the last good picture: why the text as it is now has none.
fn problem_line(why: &str, width: usize) -> Line<'static> {
    let text = format!("⚠ Not drawn yet: {why}");
    Line::styled(crate::ui::cut_to(&text, width), Style::default().fg(Color::Yellow))
}

/// An image or SVG alone in its tab, in the middle of `width` columns and `height` rows, with
/// what it is under it. `svg` is an SVG's text as it is in the editor.
pub fn picture(source: &Path, svg: Option<String>, width: usize, height: usize, look: &Look) -> Doc {
    let mut doc = Doc::default();
    let about = if pictures::is_image(source) { pictures::describe(source) } else { String::new() };
    let what = svg.map_or_else(|| What::File(source.to_path_buf(), crate::file::stamp(source)), What::Svg);
    let most = |n: usize| n.clamp(1, graphics::MOST_CELLS as usize) as u16;
    let ask = Ask { what, cols: most(width), rows: most(height.saturating_sub(2)), alone: true };
    let left = |w: usize| width.saturating_sub(w) / 2;
    match (look.picture(ask), look.problem()) {
        (Some(t), problem) => {
            doc.push_picture(t, left(t.cols as usize), 0, 1);
            doc.push(problem.map_or_else(Line::default, |why| problem_line(&why, width)), 0);
        }
        (None, problem) => {
            let why = match problem {
                Some(why) => format!("This picture cannot be drawn: {why}"),
                None if look.on.is_none() => "No picture: pictures are turned off in config.toml, or this terminal cannot show them (Rex, kitty and Ghostty can)".into(),
                None => "Drawing...".into(),
            };
            for l in wrap(&[Span::styled(why, dim())], width) {
                doc.push(Line::from(l), 0);
            }
        }
    }
    doc.pictures = look.asked.take();
    // Under the picture, or at the left as the words that stand for it.
    let indent = if doc.pictures.iter().any(|p| p.shown.is_some()) { left(text_width(&about)) } else { 0 };
    doc.push(Line::from(vec![Span::raw(" ".repeat(indent)), Span::styled(about, dim())]), 0);
    doc
}

/// A whole Markdown document, `width` columns wide, with the pictures `look` has.
pub fn render_with(text: &str, width: usize, look: &Look) -> Doc {
    let lines: Vec<String> = text.lines().map(crate::ui::expand_tabs).collect();
    let mut doc = Doc::default();
    let mut start = 0;
    // Front matter: shown as a dim table of its keys.
    if lines.first().is_some_and(|l| l.trim_end() == "---")
        && let Some(end) = lines.iter().skip(1).position(|l| l.trim_end() == "---" || l.trim_end() == "...")
    {
        let rows: Vec<Vec<String>> = lines[1..=end]
            .iter()
            .filter_map(|l| l.split_once(':').map(|(k, v)| vec![k.trim().to_string(), v.trim().to_string()]))
            .collect();
        if !rows.is_empty() {
            for l in table::render(&[], &[], &rows, width, true) {
                doc.push(l, 0);
            }
            doc.gap();
        }
        start = end + 2;
    }
    blocks(&lines[start.min(lines.len())..], start, width.max(20), 0, &mut doc, look);
    while doc.lines.last().is_some_and(|l| spans_width(&l.spans) == 0) {
        doc.lines.pop();
        doc.source.pop();
    }
    doc.pictures = look.asked.take();
    doc
}

/// A fence's opening: its character, length and info string.
fn fence_open(t: &str) -> Option<(char, usize, &str)> {
    let c = t.chars().next()?;
    if c != '`' && c != '~' {
        return None;
    }
    let n = t.chars().take_while(|&x| x == c).count();
    (n >= 3).then(|| (c, n, t[n..].trim()))
}

fn heading(t: &str) -> Option<(usize, &str)> {
    let level = t.chars().take_while(|&c| c == '#').count();
    let rest = &t[level..];
    ((1..=6).contains(&level) && (rest.is_empty() || rest.starts_with(' '))).then(|| (level, rest.trim().trim_end_matches('#').trim()))
}

fn is_rule(t: &str) -> bool {
    let c = t.chars().next().unwrap_or(' ');
    matches!(c, '-' | '*' | '_') && t.chars().all(|x| x == c || x == ' ') && t.chars().filter(|&x| x == c).count() >= 3
}

fn is_row(t: &str) -> bool {
    t.starts_with('|') || (t.contains('|') && !t.starts_with('`'))
}

/// A table's `|---|:--:|` row: the alignment of each column.
fn rule_row(t: &str) -> Option<Vec<table::Align>> {
    if !t.contains('-') || !t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ')) {
        return None;
    }
    let cells = table::cells(t);
    cells
        .iter()
        .map(|c| {
            (!c.is_empty() && c.contains('-')).then(|| match (c.starts_with(':'), c.ends_with(':')) {
                (true, true) => table::Align::Center,
                (false, true) => table::Align::Right,
                _ => table::Align::Left,
            })
        })
        .collect()
}

/// A list item's marker: its width (with the space after it), and the number of an ordered
/// item.
fn list_marker(t: &str) -> Option<(usize, Option<&str>)> {
    if let Some(c) = t.chars().next()
        && matches!(c, '-' | '*' | '+')
        && (t.len() == 1 || t[1..].starts_with(' '))
    {
        return Some((if t.len() == 1 { 1 } else { 2 }, None));
    }
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    if (1..10).contains(&digits) && (t[digits..].starts_with(". ") || t[digits..].starts_with(") ")) {
        return Some((digits + 2, Some(&t[..digits])));
    }
    None
}

/// Whether a line starts a block other than a paragraph (ends a paragraph above it).
fn starts_block(t: &str) -> bool {
    fence_open(t).is_some() || heading(t).is_some() || t.starts_with('>') || list_marker(t).is_some() || is_rule(t) || t.starts_with("<!--")
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The lines of a block nested `by` columns deep, that much indentation removed.
fn dedent(lines: &[String], by: usize) -> Vec<String> {
    lines.iter().map(|l| if indent_of(l) >= by { l[by..].to_string() } else { l.trim_start().to_string() }).collect()
}

/// The blocks of `lines`, which start at source line `base`, nested `depth` lists deep.
fn blocks(lines: &[String], base: usize, width: usize, depth: usize, doc: &mut Doc, look: &Look) {
    let mut i = 0;
    while i < lines.len() {
        let line = &lines[i];
        let t = line.trim_start();
        let at = base + i;
        if t.is_empty() {
            i += 1;
            continue;
        }
        // An HTML comment is not shown.
        if t.starts_with("<!--") {
            while i < lines.len() && !lines[i].contains("-->") {
                i += 1;
            }
            i += 1;
            continue;
        }
        if let Some((c, n, info)) = fence_open(t) {
            let indent = indent_of(line);
            let mut end = i + 1;
            while end < lines.len() {
                let u = lines[end].trim_start();
                if u.starts_with(&c.to_string().repeat(n)) && u.trim_end().chars().all(|x| x == c) {
                    break;
                }
                end += 1;
            }
            let body = dedent(&lines[i + 1..end.min(lines.len())], indent);
            doc.gap();
            fence(info, &body, width, at, doc, look);
            doc.gap();
            i = end + 1;
            continue;
        }
        if let Some((level, text)) = heading(t) {
            doc.gap();
            heading_lines(level, text, width, at, doc);
            i += 1;
            continue;
        }
        if is_rule(t) {
            doc.gap();
            doc.push(Line::styled("─".repeat(width.min(80)), dim()), at);
            doc.gap();
            i += 1;
            continue;
        }
        if is_row(t)
            && let Some(align) = lines.get(i + 1).and_then(|l| rule_row(l.trim()))
        {
            let header = table::cells(t);
            let mut end = i + 2;
            let mut rows = Vec::new();
            while end < lines.len() && is_row(lines[end].trim_start()) && !lines[end].trim().is_empty() {
                rows.push(table::cells(lines[end].trim()));
                end += 1;
            }
            doc.gap();
            // The header and the rule row map to the table's first line, each row to its own.
            let drawn = table::render(&header, &align, &rows, width, false);
            for (k, l) in drawn.into_iter().enumerate() {
                doc.push(l, at + k.saturating_sub(2).min(end - i - 1));
            }
            doc.gap();
            i = end;
            continue;
        }
        if t.starts_with('>') {
            let mut end = i;
            while end < lines.len() && lines[end].trim_start().starts_with('>') {
                end += 1;
            }
            let inner: Vec<String> = lines[i..end]
                .iter()
                .map(|l| {
                    let q = l.trim_start().strip_prefix('>').unwrap_or("");
                    q.strip_prefix(' ').unwrap_or(q).to_string()
                })
                .collect();
            doc.gap();
            quote(&inner, at, width, depth, doc, look);
            doc.gap();
            i = end;
            continue;
        }
        if let Some((_, number)) = list_marker(t) {
            let ordered = number.is_some();
            // The items of one list: same indentation, same kind.
            let list_indent = indent_of(line);
            let mut loose = false;
            doc.gap();
            while i < lines.len() {
                let t = lines[i].trim_start();
                let Some((mw, number)) = list_marker(t) else { break };
                if indent_of(&lines[i]) != list_indent || number.is_some() != ordered {
                    break;
                }
                let content = list_indent + mw;
                let mut end = i + 1;
                while end < lines.len() {
                    let l = &lines[end];
                    if l.trim().is_empty() {
                        // A blank line continues the item only when more of it follows indented.
                        let next = lines[end + 1..].iter().position(|l| !l.trim().is_empty()).map(|k| end + 1 + k);
                        match next {
                            Some(n) if indent_of(&lines[n]) >= content => end = n,
                            _ => break,
                        }
                        continue;
                    }
                    if indent_of(l) >= content {
                        end += 1;
                        continue;
                    }
                    // A line not indented continues the item's paragraph, unless it starts a block.
                    if starts_block(l.trim_start()) || indent_of(l) > list_indent && list_marker(l.trim_start()).is_some() {
                        break;
                    }
                    end += 1;
                }
                let mut body = dedent(&lines[i..end], content);
                body[0] = t[mw..].to_string();
                // Trailing blank lines belong to no item.
                while body.len() > 1 && body.last().is_some_and(|l| l.trim().is_empty()) {
                    body.pop();
                }
                item(&body, number, base + i, width, depth, doc, look);
                // The next item, after blank lines (which make the list loose, drawn with gaps).
                let mut after = end;
                while after < lines.len() && lines[after].trim().is_empty() {
                    after += 1;
                }
                let next_item = after < lines.len()
                    && indent_of(&lines[after]) == list_indent
                    && list_marker(lines[after].trim_start()).is_some_and(|(_, n)| n.is_some() == ordered);
                if !next_item {
                    i = end;
                    break;
                }
                loose |= after > end;
                if loose {
                    doc.gap();
                }
                i = after;
            }
            doc.gap();
            continue;
        }
        // A paragraph: lines up to a blank line or another block; a line of === or --- under
        // it makes it a heading.
        let mut end = i + 1;
        let mut setext = None;
        while end < lines.len() {
            let u = lines[end].trim();
            if u.is_empty() {
                break;
            }
            if !u.is_empty() && u.chars().all(|c| c == '=') {
                setext = Some(1);
                break;
            }
            if u.chars().all(|c| c == '-') && u.len() >= 2 {
                setext = Some(2);
                break;
            }
            if starts_block(u) || (is_row(u) && lines.get(end + 1).is_some_and(|l| rule_row(l.trim()).is_some())) {
                break;
            }
            end += 1;
        }
        doc.gap();
        if let Some(level) = setext {
            let text: Vec<&str> = lines[i..end].iter().map(|l| l.trim()).collect();
            heading_lines(level, &text.join(" "), width, at, doc);
            i = end + 1;
        } else {
            paragraph(&lines[i..end], at, width, Style::default(), doc, look);
            i = end;
        }
    }
}

fn heading_lines(level: usize, text: &str, width: usize, at: usize, doc: &mut Doc) {
    let style = match level {
        1 | 2 => Style::default().fg(theme().strong).add_modifier(Modifier::BOLD),
        3 => Style::default().fg(theme().accent).add_modifier(Modifier::BOLD),
        _ => Style::default().add_modifier(Modifier::BOLD),
    };
    let spans = crate::docs::inline(text, style);
    let wrapped = wrap(&spans, width);
    let widest = wrapped.iter().map(|l| spans_width(l)).max().unwrap_or(0);
    for l in wrapped {
        doc.push(Line::from(l), at);
    }
    match level {
        1 => doc.push(Line::styled("━".repeat(widest), Style::default().fg(theme().accent)), at),
        2 => doc.push(Line::styled("─".repeat(widest), dim()), at),
        _ => {}
    }
}

/// Text lines joined and wrapped; a line ending in two spaces or a backslash breaks there.
fn paragraph(lines: &[String], at: usize, width: usize, base: Style, doc: &mut Doc, look: &Look) {
    // An image on a line of its own is drawn between the text before and after it.
    for (i, l) in lines.iter().enumerate() {
        let Some(path) = look.on.and_then(|_| local_image(l, &look.dir)) else { continue };
        let ask = Ask { what: What::File(path.clone(), crate::file::stamp(&path)), cols: width.min(graphics::MOST_CELLS as usize) as u16, rows: IMAGE_ROWS, alone: false };
        let Some(t) = look.picture(ask) else { continue };
        if i > 0 {
            paragraph(&lines[..i], at, width, base, doc, &Look::default());
        }
        doc.push_picture(t, 0, at + i, 1);
        if i + 1 < lines.len() {
            paragraph(&lines[i + 1..], at + i + 1, width, base, doc, look);
        }
        return;
    }
    for (k, part) in paragraph_parts(lines).into_iter().enumerate() {
        for l in wrap(&crate::docs::inline(&images(&part), base), width) {
            doc.push(Line::from(l), at + k);
        }
    }
}

/// The text between hard line breaks.
fn paragraph_parts(lines: &[String]) -> Vec<String> {
    let mut parts = vec![String::new()];
    for l in lines {
        let hard = l.ends_with("  ") || l.ends_with('\\');
        let t = l.trim().trim_end_matches('\\');
        let last = parts.last_mut().unwrap();
        if !last.is_empty() {
            last.push(' ');
        }
        last.push_str(t);
        if hard {
            parts.push(String::new());
        }
    }
    parts.retain(|p| !p.is_empty());
    parts
}

/// The file of an image that is all a line has, `![alt](path)` (also inside a link) or
/// `<img src="path">`; None for one on the web or not there.
fn local_image(line: &str, dir: &Path) -> Option<PathBuf> {
    static ALONE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"^(?:\[?!\[[^\]]*\]\(\s*<?([^)\s>]+)>?(?:\s+"[^"]*")?\s*\)(?:\]\([^)]*\))?|<img\s[^>]*?src="([^"]+)"[^>]*>)$"#).unwrap()
    });
    let found = ALONE.captures(line.trim())?;
    let link = found.get(1).or(found.get(2))?.as_str();
    if link.contains("://") || link.starts_with("data:") || link.starts_with("//") {
        return None;
    }
    let link = link.split(['?', '#']).next()?.replace("%20", " ");
    let path = dir.join(link);
    ((pictures::is_image(&path) || pictures::is_svg(&path)) && path.is_file()).then_some(path)
}

/// ![alt](url) as a marker and its alt text.
fn images(text: &str) -> String {
    static IMAGE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"!\[([^\]]*)\]\([^)]*\)").unwrap());
    IMAGE.replace_all(text, "▣ $1").into_owned()
}

/// Styled text broken into lines of at most `width` columns, at spaces when it can.
pub fn wrap(spans: &[Span<'static>], width: usize) -> Vec<Vec<Span<'static>>> {
    let width = width.max(1);
    // Words with the spaces before them, each a run of styled pieces.
    let mut words: Vec<(bool, Vec<Span<'static>>)> = Vec::new();
    let mut space_before = false;
    for s in spans {
        let mut piece = String::new();
        for ch in s.content.chars() {
            if ch == ' ' {
                if !piece.is_empty() {
                    push_piece(&mut words, &mut space_before, std::mem::take(&mut piece), s.style);
                }
                space_before = true;
            } else {
                piece.push(ch);
            }
        }
        if !piece.is_empty() {
            push_piece(&mut words, &mut space_before, piece, s.style);
        }
    }
    let mut out: Vec<Vec<Span<'static>>> = vec![Vec::new()];
    let mut used = 0;
    for (space, word) in words {
        let w = spans_width(&word);
        if used > 0 && used + usize::from(space) + w > width {
            out.push(Vec::new());
            used = 0;
        }
        let line = out.last_mut().unwrap();
        if used > 0 && space {
            line.push(Span::raw(" "));
            used += 1;
        }
        if w <= width - used.min(width) || used > 0 {
            used += w;
            line.extend(word);
            continue;
        }
        // A word longer than the line: cut by characters.
        for s in word {
            for ch in s.content.chars() {
                let cw = text_width(ch.encode_utf8(&mut [0; 4]));
                if used + cw > width && used > 0 {
                    out.push(Vec::new());
                    used = 0;
                }
                out.last_mut().unwrap().push(Span::styled(ch.to_string(), s.style));
                used += cw;
            }
        }
    }
    out
}

fn push_piece(words: &mut Vec<(bool, Vec<Span<'static>>)>, space_before: &mut bool, piece: String, style: Style) {
    // A piece right after another (no space between) belongs to the same word.
    if !*space_before && let Some(last) = words.last_mut() {
        last.1.push(Span::styled(piece, style));
    } else {
        words.push((*space_before, vec![Span::styled(piece, style)]));
    }
    *space_before = false;
}

/// `lines` drawn from column `by` with `first` before the first line, so nested blocks stay
/// under their marker.
fn indented(sub: Doc, first: Vec<Span<'static>>, by: usize, doc: &mut Doc) {
    for (k, (line, from)) in sub.lines.into_iter().zip(sub.source).enumerate() {
        let mut spans = if k == 0 { first.clone() } else { vec![Span::raw(" ".repeat(by))] };
        if spans_width(&line.spans) == 0 {
            spans = Vec::new();
        }
        spans.extend(line.spans);
        doc.push(Line::from(spans), from);
    }
}

fn item(body: &[String], number: Option<&str>, at: usize, width: usize, depth: usize, doc: &mut Doc, look: &Look) {
    let accent = Style::default().fg(theme().accent);
    let mut body = body.to_vec();
    let mut done = false;
    let marker = if let Some(rest) = body[0].strip_prefix("[ ] ") {
        body[0] = rest.to_string();
        Span::styled("☐ ", accent)
    } else if let Some(rest) = body[0].strip_prefix("[x] ").or_else(|| body[0].strip_prefix("[X] ")) {
        body[0] = rest.to_string();
        done = true;
        Span::styled("☑ ", Style::default().fg(Color::Green))
    } else if let Some(n) = number {
        Span::styled(format!("{n}. "), accent)
    } else {
        Span::styled(["• ", "◦ ", "▪ "][depth % 3], accent)
    };
    let by = text_width(&marker.content);
    let mut sub = Doc::default();
    blocks(&body, at, width.saturating_sub(by).max(10), depth + 1, &mut sub, look);
    // An item with no blank line in it keeps its paragraph and nested list together.
    if !body.iter().any(|l| l.trim().is_empty()) {
        let keep: Vec<bool> = sub.lines.iter().map(|l| spans_width(&l.spans) > 0).collect();
        let mut k = 0;
        sub.lines.retain(|_| (keep[k], k += 1).0);
        let mut k = 0;
        sub.source.retain(|_| (keep[k], k += 1).0);
    }
    if done {
        for l in &mut sub.lines {
            // The color of a picture's cells is its id.
            for s in l.spans.iter_mut().filter(|s| !graphics::is_cell(s)) {
                s.style = s.style.fg(Color::DarkGray);
            }
        }
    }
    if sub.lines.is_empty() {
        sub.push(Line::default(), at);
    }
    indented(sub, vec![marker], by, doc);
}

/// A block quote, or a GitHub alert (> [!NOTE]) with its title in the alert's color.
fn quote(inner: &[String], at: usize, width: usize, depth: usize, doc: &mut Doc, look: &Look) {
    let alert = inner.first().and_then(|l| {
        let t = l.trim();
        let kind = t.strip_prefix("[!")?.strip_suffix(']')?.to_ascii_uppercase();
        let (icon, color) = match kind.as_str() {
            "NOTE" => ("ℹ", Color::Blue),
            "TIP" => ("✓", Color::Green),
            "IMPORTANT" => ("!", Color::Magenta),
            "WARNING" => ("⚠", Color::Yellow),
            "CAUTION" => ("✕", Color::Red),
            _ => return None,
        };
        let mut name = kind.to_ascii_lowercase();
        name[..1].make_ascii_uppercase();
        Some((format!("{icon} {name}"), color))
    });
    let bar_style = alert.as_ref().map_or(dim(), |(_, c)| Style::default().fg(*c));
    let mut sub = Doc::default();
    let body = if alert.is_some() { &inner[1..] } else { inner };
    blocks(body, at + usize::from(alert.is_some()), width.saturating_sub(2).max(10), depth, &mut sub, look);
    if let Some((title, color)) = &alert {
        sub.lines.insert(0, Line::styled(title.clone(), Style::default().fg(*color).add_modifier(Modifier::BOLD)));
        sub.source.insert(0, at);
    }
    for (line, from) in sub.lines.into_iter().zip(sub.source) {
        let mut spans = vec![Span::styled("▎ ", bar_style)];
        spans.extend(line.spans.into_iter().map(|s| if alert.is_none() { Span::styled(s.content, s.style.add_modifier(Modifier::ITALIC)) } else { s }));
        doc.push(Line::from(spans), from);
    }
}

/// A fenced block: a diagram or an API when its language is one, else code in a box.
fn fence(info: &str, body: &[String], width: usize, at: usize, doc: &mut Doc, look: &Look) {
    let lang = info.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    let src = body.join("\n");
    let what = match lang.as_str() {
        "mermaid" | "mmd" => Some(What::Mermaid(src.clone())),
        "svg" | "xml" | "html" if src.trim_start().starts_with("<svg") => Some(What::Svg(src.clone())),
        _ => None,
    };
    let ask = |what| Ask { what, cols: width.min(graphics::MOST_CELLS as usize) as u16, rows: DIAGRAM_ROWS, alone: false };
    if let Some(t) = what.and_then(|w| look.picture(ask(w))) {
        doc.push_picture(t, 0, at + 1, body.len());
        if let Some(why) = look.problem() {
            doc.push(problem_line(&why, width), at + body.len());
        }
        return;
    }
    let drawn = match lang.as_str() {
        "mermaid" | "mmd" => Some(mermaid::render(&src, width)),
        "c4" | "c4plantuml" => Some(mermaid::c4::render(&src, width)),
        "plantuml" | "puml" if src.contains("C4") => Some(mermaid::c4::render(&src, width)),
        "openapi" | "swagger" => Some(openapi::render(&src, width)),
        _ => None,
    };
    match drawn {
        Some(Ok(lines)) => {
            // A diagram's lines map to the source evenly, so following the cursor lands near.
            let n = lines.len().max(1);
            for (k, l) in lines.into_iter().enumerate() {
                doc.push(l, at + 1 + k * body.len() / n);
            }
        }
        Some(Err(problem)) => {
            code_box(&lang, body, at, doc);
            doc.push(Line::styled(format!("⚠ {lang}: {problem}"), Style::default().fg(Color::Yellow)), at + body.len() + 1);
        }
        None => code_box(&lang, body, at, doc),
    }
}

/// Code with its language, highlighted, in a box as wide as its longest line.
fn code_box(lang: &str, body: &[String], at: usize, doc: &mut Doc) {
    let language = if lang.is_empty() { None } else { crate::ui::fence_language(lang) };
    let drawn = crate::ui::code_lines(body, language);
    let inner = body.iter().map(|l| text_width(l)).max().unwrap_or(0).max(text_width(lang) + 3);
    let frame = dim();
    let label = if lang.is_empty() { String::new() } else { format!(" {lang} ") };
    doc.push(Line::styled(format!("╭─{label}{}╮", "─".repeat(inner + 1 - text_width(&label))), frame), at);
    for (k, (line, src)) in drawn.into_iter().zip(body).enumerate() {
        let mut spans = vec![Span::styled("│ ", frame)];
        spans.extend(line.spans);
        spans.push(Span::raw(" ".repeat(inner - text_width(src))));
        spans.push(Span::styled(" │", frame));
        doc.push(Line::from(spans), at + 1 + k);
    }
    doc.push(Line::styled(format!("╰{}╯", "─".repeat(inner + 2)), frame), at + body.len() + 1);
}

const USAGE: &str = "\
Usage: codeos preview [<file.md> | -] [--width N] [--plain]

Prints the Markdown Preview of a file: wrapped text, boxed tables, and Mermaid, C4 and
OpenAPI blocks drawn as text. With no file, or -, it reads standard input:
  codeos graph src/a.rs:3:7 --format mermaid | codeos preview
A .mmd file is read as one Mermaid diagram, and so is standard input or a file not named
.md that starts with a diagram type (flowchart, sequenceDiagram, ...).

  --width N   Columns to fit (default: the terminal's, or 100)
  --plain     No colors";

/// The Markdown to draw for `text` read from `name` (None: standard input): one Mermaid
/// diagram for a .mmd file, or for text not from a .md file that starts with a diagram type.
pub fn source(text: String, name: Option<&str>) -> String {
    let named = |ends: &[&str]| name.is_some_and(|n| ends.iter().any(|e| n.ends_with(e)));
    let diagram = named(&[".mmd", ".mermaid"]) || (!named(&[".md", ".markdown"]) && mermaid::is_diagram(&text));
    if diagram { format!("```mermaid\n{text}\n```") } else { text }
}

/// `text` (Markdown, or one Mermaid diagram as `source` reads it) drawn `width` columns wide
/// with no colors.
pub fn draw_plain(text: &str, width: usize) -> String {
    let doc = render(&source(text.to_string(), None), width);
    doc.lines.iter().map(|l| format!("{l}\n")).collect()
}

/// `codeos preview`: the preview of a file, or of standard input, on standard output.
pub fn cli(args: &[String]) -> i32 {
    let mut file = None;
    let mut width = None;
    let mut plain = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--width" => width = it.next().and_then(|w| w.parse().ok()),
            "--plain" => plain = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                return 0;
            }
            "-" => file = None,
            f if !f.starts_with('-') => file = Some(f.to_string()),
            _ => {
                eprintln!("{USAGE}");
                return 2;
            }
        }
    }
    use std::io::{IsTerminal, Read};
    let read = match &file {
        Some(f) => std::fs::read_to_string(f).map_err(|e| format!("codeos: {f}: {e}")),
        None if std::io::stdin().is_terminal() => {
            eprintln!("{USAGE}");
            return 2;
        }
        None => {
            let mut t = String::new();
            std::io::stdin().read_to_string(&mut t).map(|_| t).map_err(|e| format!("codeos preview: standard input: {e}"))
        }
    };
    let text = match read {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let width = width.or_else(crossterm_width).unwrap_or(100);
    let doc = render(&source(text, file.as_deref()), width);
    let color = !plain && std::io::stdout().is_terminal();
    let out: String = doc.lines.iter().map(|line| if color { format!("{}\n", ansi(line)) } else { format!("{line}\n") }).collect();
    crate::cliout::write(&out);
    0
}

fn crossterm_width() -> Option<usize> {
    ratatui::crossterm::terminal::size().ok().map(|(w, _)| w as usize).filter(|&w| w > 0)
}

/// A line with ANSI colors.
fn ansi(line: &Line) -> String {
    let mut out = String::new();
    for s in &line.spans {
        let mut codes: Vec<String> = Vec::new();
        if let Some(fg) = s.style.fg {
            codes.push(color_code(fg, false));
        }
        if let Some(bg) = s.style.bg {
            codes.push(color_code(bg, true));
        }
        let m = s.style.add_modifier;
        for (flag, code) in [(Modifier::BOLD, "1"), (Modifier::DIM, "2"), (Modifier::ITALIC, "3"), (Modifier::UNDERLINED, "4"), (Modifier::CROSSED_OUT, "9")] {
            if m.contains(flag) {
                codes.push(code.into());
            }
        }
        if codes.is_empty() {
            out.push_str(&s.content);
        } else {
            out.push_str(&format!("\x1b[{}m{}\x1b[0m", codes.join(";"), s.content));
        }
    }
    out
}

fn color_code(c: Color, bg: bool) -> String {
    let base = if bg { 40 } else { 30 };
    let n = match c {
        Color::Black => 0,
        Color::Red => 1,
        Color::Green => 2,
        Color::Yellow => 3,
        Color::Blue => 4,
        Color::Magenta => 5,
        Color::Cyan => 6,
        Color::Gray => 7,
        Color::DarkGray => return format!("{}", base + 60),
        Color::LightRed => return format!("{}", base + 61),
        Color::LightGreen => return format!("{}", base + 62),
        Color::LightYellow => return format!("{}", base + 63),
        Color::LightBlue => return format!("{}", base + 64),
        Color::LightMagenta => return format!("{}", base + 65),
        Color::LightCyan => return format!("{}", base + 66),
        Color::White => return format!("{}", base + 67),
        Color::Indexed(i) => return format!("{};5;{i}", base + 8),
        Color::Rgb(r, g, b) => return format!("{};2;{r};{g};{b}", base + 8),
        Color::Reset => return format!("{}", base + 9),
    };
    format!("{}", base + n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(src: &str, width: usize) -> Vec<String> {
        render(src, width).lines.iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn paragraphs_wrap_and_headings_are_underlined() {
        let src = "# Title\n\nOne two three\nfour five six seven.\n\n## Part\ntext";
        assert_eq!(shown(src, 20), ["Title", "━━━━━", "", "One two three four", "five six seven.", "", "Part", "────", "", "text"]);
    }

    #[test]
    fn nested_lists_keep_their_items_under_the_marker() {
        let src = "- one\n  continued\n  - inner\n- [x] done\n1. first\n2. second";
        assert_eq!(shown(src, 40), ["• one continued", "  ◦ inner", "☑ done", "", "1. first", "2. second"]);
    }

    #[test]
    fn code_gets_a_box_with_its_language() {
        assert_eq!(shown("```go\nx := 1\n```", 40), ["╭─ go ───╮", "│ x := 1 │", "╰────────╯"]);
    }

    #[test]
    fn alerts_show_their_kind() {
        let src = "> [!WARNING]\n> Mind the gap";
        assert_eq!(shown(src, 40), ["▎ ⚠ Warning", "▎ Mind the gap"]);
    }

    #[test]
    fn source_lines_are_kept_for_each_line() {
        let doc = render("# A\n\ntext\n\n- x\n- y", 40);
        assert_eq!(doc.line_of(2), 3);
        assert_eq!(doc.source[doc.line_of(5)], 5);
    }
}
