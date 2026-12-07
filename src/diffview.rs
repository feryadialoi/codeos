//! Diffs drawn for reading: a removed line on a red background, an added one on green, the
//! code in its syntax colors, the words that changed in a stronger shade, and the old and new
//! line numbers. Wide windows show the old code on the left and the new on the right, with an
//! empty side where a line has no partner; narrow ones show one column.
//!
//! The tab's text stays the plain unified diff (`git diff` output, with `#` note lines), so
//! everything that reads it (staging a hunk, accepting one, a comment's line, Enter) works the
//! same. This module only parses that text into rows and draws them; the cursor moves on its
//! lines, and side by side one row can hold two of them (a removed line and the added line
//! beside it): the cursor then rests on the added one.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::editor::Editor;
use crate::syntax::Language;

/// Side by side from this many columns (hunk.dev's default), one column below.
pub const SPLIT_MIN_WIDTH: u16 = 160;

/// How diffs are laid out: by the window's width, or as chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Layout {
    #[default]
    Auto,
    Split,
    Unified,
}

impl Layout {
    /// The next one for the toggle: auto (whichever it showed) goes to the other.
    pub fn toggled(self, showed_split: bool) -> Layout {
        match self {
            Layout::Auto if showed_split => Layout::Unified,
            Layout::Auto => Layout::Split,
            Layout::Split => Layout::Unified,
            Layout::Unified => Layout::Split,
        }
    }

    /// Its name in state.json; None for auto (nothing chosen).
    pub fn name(self) -> Option<&'static str> {
        match self {
            Layout::Auto => None,
            Layout::Split => Some("split"),
            Layout::Unified => Some("unified"),
        }
    }

    pub fn from_name(name: Option<&str>) -> Layout {
        match name {
            Some("split") => Layout::Split,
            Some("unified") => Layout::Unified,
            _ => Layout::Auto,
        }
    }

    pub fn split(self, width: u16) -> bool {
        match self {
            Layout::Auto => width >= SPLIT_MIN_WIDTH,
            Layout::Split => true,
            Layout::Unified => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Context,
    Removed,
    Added,
}

/// What one line of the diff text is.
#[derive(Clone, Debug, PartialEq)]
pub enum Info {
    /// Not code: a file header, a hunk's `@@` line (`hunk`), a `#` note.
    Meta { hunk: bool },
    /// Code, with its line numbers in the old and the new file.
    Code { kind: Kind, old: Option<usize>, new: Option<usize> },
}

/// A row on screen: text lines (indexes into the diff text).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Row {
    Meta(usize),
    /// One column: any code line.
    One(usize),
    /// Side by side: the old side, the new side. A context line is on both.
    Two(Option<usize>, Option<usize>),
}

impl Row {
    /// The line the cursor rests on in this row: the new side when there is one.
    pub fn line(self) -> usize {
        match self {
            Row::Meta(l) | Row::One(l) => l,
            Row::Two(l, r) => r.or(l).unwrap_or(0),
        }
    }

    fn lines(self) -> [Option<usize>; 2] {
        match self {
            Row::Meta(l) | Row::One(l) => [Some(l), None],
            Row::Two(l, r) => [l, r],
        }
    }
}

/// The parsed diff: what each line is, its colors, and the rows of both layouts.
#[derive(Debug, Default)]
pub struct Model {
    pub lines: Vec<String>,
    pub info: Vec<Info>,
    /// Syntax colors of each code line's text (after its first character): byte range, highlight.
    syntax: Vec<Vec<(usize, usize, u16)>>,
    /// The changed words of a removed or added line that has a partner: byte ranges.
    words: Vec<Vec<(usize, usize)>>,
    pub unified: Vec<Row>,
    pub split: Vec<Row>,
    /// Each text line's row in `unified` and in `split`.
    unified_row: Vec<usize>,
    split_row: Vec<usize>,
    /// The largest line number, for the number columns' width.
    widest: usize,
}

impl Model {
    pub fn rows(&self, split: bool) -> &[Row] {
        if split { &self.split } else { &self.unified }
    }

    /// The row each text line is on (side by side, a removed line and the added line beside it
    /// share one, so rows are not in line order).
    pub fn row_of(&self, split: bool, line: usize) -> usize {
        let table = if split { &self.split_row } else { &self.unified_row };
        table.get(line).or(table.last()).copied().unwrap_or(0)
    }
}

/// `@@ -a,b +c,d @@` → (a, b, c, d); a missing count is 1, a missing side 0 lines.
fn hunk_header(line: &str) -> Option<(usize, usize, usize, usize)> {
    let rest = line.strip_prefix("@@ ")?;
    let end = rest.find(" @@").unwrap_or(rest.len());
    let mut old = (0, 0);
    let mut new = (0, 0);
    for part in rest[..end].split_whitespace() {
        let (sign, nums) = part.split_at(1);
        let mut it = nums.splitn(2, ',');
        let start: usize = it.next()?.parse().ok()?;
        let count: usize = it.next().map_or(Some(1), |c| c.parse().ok())?;
        match sign {
            "-" => old = (start, count),
            "+" => new = (start, count),
            _ => return None,
        }
    }
    Some((old.0, old.1, new.0, new.1))
}

/// The file a header line names, if it names one.
fn header_path(line: &str) -> Option<&str> {
    if let Some(rest) = line.strip_prefix("diff --git ") {
        // "a/x b/x": the new name.
        return rest.rsplit_once(" b/").map(|(_, b)| b);
    }
    if let Some(rest) = line.strip_prefix("+++ ") {
        return rest.strip_prefix("b/").or((rest != "/dev/null").then_some(rest));
    }
    // CodeOS's own header for a new, untracked file (not git's "new file mode").
    line.strip_prefix("new file ").filter(|r| !r.starts_with("mode "))
}

/// Byte ranges in a line.
type Ranges = Vec<(usize, usize)>;

/// A line cut into words (letters, digits, _), runs of spaces, and single other characters, so
/// `x = 1;` against `x = 2;` differs in `1` alone.
fn tokens(s: &str) -> Vec<&str> {
    let kind = |c: char| if c.is_alphanumeric() || c == '_' { 0 } else if c.is_whitespace() { 1 } else { 2 };
    let mut out = Vec::new();
    let mut start = 0;
    let mut last: Option<u8> = None;
    for (i, c) in s.char_indices() {
        let k = kind(c);
        if let Some(l) = last
            && (l != k || k == 2)
        {
            out.push(&s[start..i]);
            start = i;
        }
        last = Some(k);
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// Byte ranges that differ between two lines, word by word; nothing when they share too little
/// for the words to say anything (the whole line is already marked).
fn changed_words(old: &str, new: &str) -> (Ranges, Ranges) {
    let (a, b) = (tokens(old), tokens(new));
    let diff = similar::TextDiff::from_slices(&a, &b);
    let (mut a, mut b) = (Vec::new(), Vec::new());
    let (mut at_old, mut at_new) = (0, 0);
    for change in diff.iter_all_changes() {
        let len = change.value().len();
        match change.tag() {
            similar::ChangeTag::Equal => {
                at_old += len;
                at_new += len;
            }
            similar::ChangeTag::Delete => {
                if !change.value().trim().is_empty() {
                    a.push((at_old, at_old + len));
                }
                at_old += len;
            }
            similar::ChangeTag::Insert => {
                if !change.value().trim().is_empty() {
                    b.push((at_new, at_new + len));
                }
                at_new += len;
            }
        }
    }
    // Mostly different: the words say nothing the whole line's color does not.
    let marked: usize = a.iter().chain(&b).map(|(s, e)| e - s).sum();
    let total = old.trim().len() + new.trim().len();
    if marked * 10 > total * 6 {
        return (Vec::new(), Vec::new());
    }
    (a, b)
}

/// Each line's highlights, from highlighting `lines` (code without their first character) as
/// one text in `language`.
fn highlight_lines(language: Language, lines: &[(usize, &str)], out: &mut [Vec<(usize, usize, u16)>]) {
    let mut text = String::new();
    let mut starts = Vec::with_capacity(lines.len());
    for (_, l) in lines {
        starts.push(text.len());
        text.push_str(l);
        text.push('\n');
    }
    let Some(spans) = crate::syntax::highlight(language, text.as_bytes()) else { return };
    for s in spans {
        // Every line the span covers.
        let first = starts.partition_point(|&st| st <= s.start).saturating_sub(1);
        for (k, &st) in starts.iter().enumerate().skip(first) {
            let end = st + lines[k].1.len();
            if st >= s.end {
                break;
            }
            let (a, b) = (s.start.max(st), s.end.min(end));
            if a < b {
                out[lines[k].0].push((a - st, b - st, s.highlight));
            }
        }
    }
}

/// Parses a unified diff (with headers and `#` lines anywhere) into rows.
pub fn parse(text: &str) -> Model {
    parse_with(text, None)
}

/// `parse`, with the language of hunks that come before any file header (a lone hunk).
pub fn parse_with(text: &str, language: Option<Language>) -> Model {
    let lines: Vec<String> = text.lines().map(String::from).collect();
    let n = lines.len();
    let mut info = Vec::with_capacity(n);
    // The language of each hunk's file, and its code lines: (first line, last line, language).
    let mut hunks: Vec<(usize, usize, Option<Language>)> = Vec::new();
    let mut language = language;
    let (mut old_no, mut new_no, mut old_left, mut new_left): (usize, usize, usize, usize) = (0, 0, 0, 0);
    let mut widest = 0;
    for (i, l) in lines.iter().enumerate() {
        if old_left > 0 || new_left > 0 {
            let code = match l.chars().next() {
                None | Some(' ') => Some(Kind::Context),
                Some('-') => Some(Kind::Removed),
                Some('+') => Some(Kind::Added),
                _ => None,
            };
            let note = l.starts_with('#') || l.starts_with('\\');
            match code {
                Some(kind) => {
                    let (old, new) = match kind {
                        Kind::Context => (Some(old_no), Some(new_no)),
                        Kind::Removed => (Some(old_no), None),
                        Kind::Added => (None, Some(new_no)),
                    };
                    if old.is_some() {
                        old_no += 1;
                        old_left = old_left.saturating_sub(1);
                    }
                    if new.is_some() {
                        new_no += 1;
                        new_left = new_left.saturating_sub(1);
                    }
                    widest = widest.max(old.unwrap_or(0)).max(new.unwrap_or(0));
                    info.push(Info::Code { kind, old, new });
                    if let Some(h) = hunks.last_mut() {
                        h.1 = i;
                    }
                    continue;
                }
                None if note => {
                    info.push(Info::Meta { hunk: false });
                    continue;
                }
                // Something else: the hunk ended early (a cut diff).
                None => (old_left, new_left) = (0, 0),
            }
        }
        if let Some(path) = header_path(l) {
            language = Language::detect(Path::new(path));
        }
        if let Some((a, b, c, d)) = hunk_header(l) {
            (old_no, old_left, new_no, new_left) = (a, b, c, d);
            hunks.push((i + 1, i, language));
            info.push(Info::Meta { hunk: true });
            continue;
        }
        info.push(Info::Meta { hunk: false });
    }

    // Colors: each hunk's old side and new side highlighted as code.
    let mut syntax = vec![Vec::new(); n];
    for &(first, last, lang) in &hunks {
        let Some(lang) = lang.filter(|l| *l != Language::Diff) else { continue };
        if last < first {
            continue;
        }
        let side = |keep: Kind| -> Vec<(usize, &str)> {
            (first..=last)
                .filter(|&i| matches!(&info[i], Info::Code { kind, .. } if *kind == Kind::Context || *kind == keep))
                .map(|i| (i, lines[i].get(1..).unwrap_or("")))
                .collect()
        };
        let old = side(Kind::Removed);
        let mut old_hl = vec![Vec::new(); n];
        highlight_lines(lang, &old, &mut old_hl);
        highlight_lines(lang, &side(Kind::Added), &mut syntax);
        for (i, _) in old {
            if matches!(info[i], Info::Code { kind: Kind::Removed, .. }) {
                syntax[i] = std::mem::take(&mut old_hl[i]);
            }
        }
    }

    // Rows; removed lines followed by added ones pair up side by side, and their words compare.
    let mut words = vec![Vec::new(); n];
    let mut unified = Vec::with_capacity(n);
    let mut split = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        match &info[i] {
            Info::Meta { .. } => {
                unified.push(Row::Meta(i));
                split.push(Row::Meta(i));
                i += 1;
            }
            Info::Code { kind: Kind::Context, .. } => {
                unified.push(Row::One(i));
                split.push(Row::Two(Some(i), Some(i)));
                i += 1;
            }
            Info::Code { .. } => {
                let is = |i: usize, k: Kind| matches!(&info[i], Info::Code { kind, .. } if *kind == k);
                let mut j = i;
                while j < n && is(j, Kind::Removed) {
                    j += 1;
                }
                let mut k = j;
                while k < n && is(k, Kind::Added) {
                    k += 1;
                }
                let (removed, added): (Vec<usize>, Vec<usize>) = ((i..j).collect(), (j..k).collect());
                for x in 0..removed.len().max(added.len()) {
                    let (l, r) = (removed.get(x).copied(), added.get(x).copied());
                    if let (Some(l), Some(r)) = (l, r) {
                        (words[l], words[r]) = changed_words(&lines[l][1..], &lines[r][1..]);
                    }
                    split.push(Row::Two(l, r));
                }
                unified.extend((i..k).map(Row::One));
                i = k;
            }
        }
    }
    let table = |rows: &[Row]| {
        let mut t = vec![0; n];
        for (r, row) in rows.iter().enumerate() {
            for l in row.lines().into_iter().flatten() {
                t[l] = r;
            }
        }
        t
    };
    let (unified_row, split_row) = (table(&unified), table(&split));
    Model { lines, info, syntax, words, unified, split, unified_row, split_row, widest }
}

/// Whether `editor` is one of CodeOS's diff tabs (Source Control, a commit, a review), drawn
/// here; a .patch file opened from disk is edited as text.
pub fn is_view(editor: &Editor) -> bool {
    editor.file.language == Some(Language::Diff) && editor.file.path.is_none()
}

thread_local! {
    static CACHE: RefCell<Option<(String, u64, Rc<Model>)>> = const { RefCell::new(None) };
}

/// The model of a diff tab, parsed once per revision.
pub fn model(editor: &Editor) -> Rc<Model> {
    let key = editor.file.title.clone().or_else(|| editor.file.path.as_ref().map(|p| p.display().to_string())).unwrap_or_default();
    let revision = editor.file.revision();
    CACHE.with_borrow_mut(|cache| match cache {
        Some((k, r, m)) if *k == key && *r == revision => m.clone(),
        _ => {
            let m = Rc::new(parse(&editor.file.text.to_string()));
            *cache = Some((key, revision, m.clone()));
            m
        }
    })
}

/// How rows are drawn: the first code column shown, the number columns' width, and the colors
/// (a line's background, its changed words' background, its sign and number).
struct Palette {
    left: usize,
    digits: usize,
    removed: Color,
    removed_word: Color,
    added: Color,
    added_word: Color,
    sign_removed: Color,
    sign_added: Color,
}

fn palette(left: usize, digits: usize) -> Palette {
    if crate::theme::light() {
        Palette {
            left,
            digits,
            removed: Color::Rgb(255, 235, 233),
            removed_word: Color::Rgb(255, 192, 188),
            added: Color::Rgb(230, 255, 236),
            added_word: Color::Rgb(172, 238, 187),
            sign_removed: Color::Rgb(207, 34, 46),
            sign_added: Color::Rgb(26, 127, 55),
        }
    } else {
        Palette {
            left,
            digits,
            removed: Color::Rgb(67, 28, 30),
            removed_word: Color::Rgb(125, 42, 45),
            added: Color::Rgb(24, 58, 36),
            added_word: Color::Rgb(36, 107, 57),
            sign_removed: Color::Rgb(248, 81, 73),
            sign_added: Color::Rgb(63, 185, 80),
        }
    }
}

/// A code line's text from screen column `left`, `width` columns, in its syntax colors on
/// `bg`, its changed words on `word_bg`.
fn code_spans(model: &Model, i: usize, left: usize, width: usize, bg: Option<Color>, word_bg: Option<Color>) -> Vec<Span<'static>> {
    let text = model.lines[i].get(1..).unwrap_or("");
    let syntax = &model.syntax[i];
    let words = &model.words[i];
    let mut out: Vec<Span<'static>> = Vec::new();
    let (mut run, mut run_style) = (String::new(), Style::default());
    let mut col = 0;
    for (b, c) in text.char_indices() {
        if col >= left + width {
            break;
        }
        let mut style = syntax.iter().rfind(|s| s.0 <= b && b < s.1).map_or(Style::default(), |s| crate::syntax::style(s.2));
        let in_word = words.iter().any(|w| w.0 <= b && b < w.1);
        if let Some(bg) = if in_word { word_bg.or(bg) } else { bg } {
            style = style.bg(bg);
        }
        let w = crate::editor::char_width(c, col);
        let shown: String = if c == '\t' { " ".repeat(w) } else { c.to_string() };
        if col >= left && col + w <= left + width {
            if style != run_style && !run.is_empty() {
                out.push(Span::styled(std::mem::take(&mut run), run_style));
            }
            run_style = style;
            run.push_str(&shown);
        }
        col += w;
    }
    if !run.is_empty() {
        out.push(Span::styled(run, run_style));
    }
    // Up to the side's edge (with the background), so the other side starts in its column.
    let used: usize = out.iter().map(|s| s.width()).sum();
    if used < width {
        out.push(Span::styled(" ".repeat(width - used), bg.map_or(Style::default(), |bg| Style::default().bg(bg))));
    }
    out
}

/// One side of a split row (or the one column), `width` columns: number, sign, code.
fn side_spans(model: &Model, line: Option<usize>, new_side: bool, width: usize, here: bool, p: &Palette) -> Vec<Span<'static>> {
    let (left, digits) = (p.left, p.digits);
    let Some(i) = line else {
        // No line on this side: an empty, dim side.
        return vec![Span::styled(" ".repeat(width), Style::default().fg(Color::DarkGray).add_modifier(Modifier::DIM))];
    };
    let Info::Code { kind, old, new } = &model.info[i] else { return Vec::new() };
    let (bg, word, sign, color) = match kind {
        Kind::Removed => (Some(p.removed), Some(p.removed_word), "-", p.sign_removed),
        Kind::Added => (Some(p.added), Some(p.added_word), "+", p.sign_added),
        Kind::Context => (None, None, " ", Color::DarkGray),
    };
    let no = if new_side { new.or(*old) } else { old.or(*new) };
    let mut number = Style::default().fg(color);
    if let Some(bg) = bg {
        number = number.bg(bg);
    }
    if here {
        number = number.add_modifier(Modifier::BOLD | Modifier::REVERSED);
    }
    let gutter = digits + 3;
    let mut out = vec![
        Span::styled(format!("{:>digits$} ", no.map(|n| n.to_string()).unwrap_or_default()), number),
        Span::styled(format!("{sign} "), Style::default().fg(color).bg(bg.unwrap_or(Color::Reset))),
    ];
    if bg.is_none() {
        out[1].style = Style::default().fg(color);
    }
    out.extend(code_spans(model, i, left, width.saturating_sub(gutter), bg, word));
    out
}

/// One column: old number, new number, sign, code.
fn unified_spans(model: &Model, i: usize, width: usize, here: bool, p: &Palette) -> Vec<Span<'static>> {
    let (left, digits) = (p.left, p.digits);
    let Info::Code { kind, old, new } = &model.info[i] else { return Vec::new() };
    let (bg, word, sign, color) = match kind {
        Kind::Removed => (Some(p.removed), Some(p.removed_word), "-", p.sign_removed),
        Kind::Added => (Some(p.added), Some(p.added_word), "+", p.sign_added),
        Kind::Context => (None, None, " ", Color::DarkGray),
    };
    let num = |n: &Option<usize>| n.map(|n| n.to_string()).unwrap_or_default();
    let mut style = Style::default().fg(color);
    if let Some(bg) = bg {
        style = style.bg(bg);
    }
    let numbers = if here { style.add_modifier(Modifier::BOLD | Modifier::REVERSED) } else { style };
    let gutter = 2 * digits + 4;
    let mut out = vec![
        Span::styled(format!("{:>digits$} {:>digits$} ", num(old), num(new)), numbers),
        Span::styled(format!("{sign} "), style),
    ];
    out.extend(code_spans(model, i, left, width.saturating_sub(gutter), bg, word));
    out
}

/// A header, `@@` or note line across the whole width.
fn meta_line(model: &Model, i: usize, left: usize, width: usize, here: bool) -> Line<'static> {
    let l = &model.lines[i];
    let style = match &model.info[i] {
        Info::Meta { hunk: true } => Style::default().fg(Color::Cyan),
        _ if l.starts_with("diff ") || l.starts_with("+++") || l.starts_with("---") || l.starts_with("index ") || l.starts_with("new file") => {
            Style::default().add_modifier(Modifier::BOLD)
        }
        _ if l.starts_with('#') => Style::default().fg(Color::Gray),
        _ if l.starts_with('\\') => Style::default().add_modifier(Modifier::DIM),
        // A commit's own lines (git show): author, date, message.
        _ => Style::default(),
    };
    let text: String = crate::ui::expand_tabs(l).chars().skip(left).take(width).collect();
    let line = Line::styled(text, style);
    if here { line.style(Style::default().bg(crate::theme::row())) } else { line }
}

/// A diff as lines in one column, colored like a diff tab (a picker's preview, a hunk popup),
/// `width` columns wide.
pub fn lines(text: &str, language: Option<Language>, width: usize) -> Vec<Line<'static>> {
    let model = parse_with(text, language);
    let digits = model.widest.max(1).to_string().len().max(3);
    let p = palette(0, digits);
    model
        .unified
        .iter()
        .map(|row| match *row {
            Row::One(i) => Line::from(unified_spans(&model, i, width, false, &p)),
            Row::Meta(i) | Row::Two(Some(i), _) | Row::Two(None, Some(i)) => meta_line(&model, i, 0, width, false),
            Row::Two(None, None) => Line::raw(""),
        })
        .collect()
}

/// Draws the diff tab `editor` in `area`. Returns each screen row's text line (for clicks) and
/// where the cursor is drawn.
pub fn draw(frame: &mut Frame, editor: &mut Editor, area: Rect, split: bool, follow: bool, focused: bool) -> (Vec<(usize, usize)>, Option<Position>) {
    let model = model(editor);
    let rows = model.rows(split);
    let height = area.height as usize;
    let cursor_line = editor.line_of(editor.cursor);
    let cursor_row = model.row_of(split, cursor_line);
    // Scrolling in rows: the top row comes from the top line; the cursor's row stays on screen.
    let mut top = model.row_of(split, editor.scroll_line.min(model.lines.len().saturating_sub(1)));
    if follow {
        let margin = if height > 10 { 3 } else { 0 };
        if cursor_row < top + margin {
            top = cursor_row.saturating_sub(margin);
        } else if cursor_row + margin + 1 > top + height {
            top = (cursor_row + margin + 1).saturating_sub(height);
        }
        top = top.min(rows.len().saturating_sub(1));
        editor.scroll_line = rows.get(top).and_then(|r| r.lines().into_iter().flatten().min()).unwrap_or(0);
    }
    let digits = model.widest.max(1).to_string().len().max(3);
    let width = area.width as usize;
    // Sideways, like the editor: the cursor's column stays in the code's columns.
    if follow {
        let col = editor.screen_col(editor.cursor);
        let half = width.saturating_sub(1) / 2;
        // The columns the code gets on the cursor's row, and the cursor's column in the code.
        let (room, col) = match rows.get(cursor_row) {
            Some(Row::One(_)) => (width.saturating_sub(2 * digits + 4), col.saturating_sub(1)),
            Some(Row::Two(_, r)) => {
                let side = if r.is_some() { width.saturating_sub(half + 1) } else { half };
                (side.saturating_sub(digits + 3), col.saturating_sub(1))
            }
            _ => (width, col),
        };
        if col < room {
            editor.scroll_col = 0;
        } else if col < editor.scroll_col {
            editor.scroll_col = col.saturating_sub(8);
        } else if room > 0 && col + 1 > editor.scroll_col + room {
            editor.scroll_col = col + 1 + 8 - room.min(col + 9);
        }
    }
    let left = editor.scroll_col;
    let p = palette(left, digits);
    let mut lines = Vec::with_capacity(height);
    let mut hits = Vec::with_capacity(height);
    for (r, row) in rows.iter().enumerate().skip(top).take(height) {
        let here = r == cursor_row;
        let line = match *row {
            Row::Meta(i) => meta_line(&model, i, left, width, here),
            Row::One(i) => Line::from(unified_spans(&model, i, width, here, &p)),
            Row::Two(l, rr) => {
                let half = width.saturating_sub(1) / 2;
                let mut spans = side_spans(&model, l, false, half, here && rr.is_none(), &p);
                spans.push(Span::styled("│", Style::default().fg(Color::DarkGray)));
                spans.extend(side_spans(&model, rr, true, width.saturating_sub(half + 1), here && rr.is_some(), &p));
                Line::from(spans)
            }
        };
        lines.push(line);
        hits.push((row.line(), 0));
    }
    frame.render_widget(Paragraph::new(lines), area);
    // The terminal's cursor at the cursor's column, on the side it rests on.
    let row = rows.get(cursor_row).copied();
    let cursor = row.filter(|_| focused && cursor_row >= top && cursor_row < top + height).map(|row| {
        let col = editor.screen_col(editor.cursor);
        let x = match row {
            Row::Meta(_) => col.saturating_sub(left),
            Row::One(_) => 2 * digits + 4 + col.saturating_sub(1).saturating_sub(left),
            Row::Two(_, r) => {
                let half = width.saturating_sub(1) / 2;
                let base = if r.is_some() { half + 1 } else { 0 };
                base + digits + 3 + col.saturating_sub(1).saturating_sub(left)
            }
        };
        Position::new(area.x + (x.min(width.saturating_sub(1))) as u16, area.y + (cursor_row - top) as u16)
    });
    if let Some(c) = cursor {
        frame.set_cursor_position(c);
    }
    (hits, cursor)
}

/// Side by side, keeps the cursor on the line its row rests on (the added line of a pair), and
/// moves on to the next row when a move down stayed in the same row.
pub fn snap(editor: &mut Editor, before: usize, split: bool) {
    let model = model(editor);
    let line = editor.line_of(editor.cursor);
    let rows = model.rows(split);
    if rows.is_empty() || line >= model.lines.len() {
        return;
    }
    let mut r = model.row_of(split, line);
    let row_before = model.row_of(split, before.min(model.lines.len() - 1));
    if r == row_before && line != before && line > before {
        // j from the removed line onto the added one beside it.
        r = (r + 1).min(rows.len() - 1);
    }
    let want = rows[r].line();
    if want != line {
        let col = editor.cursor - editor.line_start(line);
        let start = editor.line_start(want);
        let len = editor.line_end(want) - start;
        editor.set_cursor(start + col.min(len));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,4 +1,5 @@\n fn main() {\n-    let x = 1;\n+    let x = 2;\n+    let y = 3;\n     x\n }\n";

    #[test]
    fn a_long_line_scrolls_sideways_to_the_cursor() {
        let long = format!("+    let s = \"{}END\";", "a".repeat(120));
        let text = format!("diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,1 +1,2 @@\n fn main() {{}}\n{long}\n");
        let mut file = crate::file::File::untitled();
        file.text = ropey::Rope::from_str(&text);
        file.language = Some(Language::Diff);
        let mut editor = Editor::new(file);
        // The cursor at the end of the long added line.
        editor.set_cursor(editor.line_end(5));
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 10)).unwrap();
        for split in [false, true] {
            editor.scroll_col = 0;
            term.draw(|f| {
                draw(f, &mut editor, f.area(), split, true, true);
            })
            .unwrap();
            let buf = term.backend().buffer().clone();
            let shown: String = (0..buf.area.height)
                .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            assert!(editor.scroll_col > 0, "split {split}");
            assert!(shown.contains("END"), "split {split}:\n{shown}");
        }
    }

    #[test]
    fn a_diff_parses_into_numbered_lines_and_pairs() {
        let m = parse(DIFF);
        assert_eq!(m.info[4], Info::Meta { hunk: true });
        assert_eq!(m.info[5], Info::Code { kind: Kind::Context, old: Some(1), new: Some(1) });
        assert_eq!(m.info[6], Info::Code { kind: Kind::Removed, old: Some(2), new: None });
        assert_eq!(m.info[7], Info::Code { kind: Kind::Added, old: None, new: Some(2) });
        assert_eq!(m.info[8], Info::Code { kind: Kind::Added, old: None, new: Some(3) });
        assert_eq!(m.info[9], Info::Code { kind: Kind::Context, old: Some(3), new: Some(4) });
        // Side by side: the removed line beside the first added one, the second alone.
        assert_eq!(m.split[6], Row::Two(Some(6), Some(7)));
        assert_eq!(m.split[7], Row::Two(None, Some(8)));
        assert_eq!(m.split.len(), m.lines.len() - 1);
        assert_eq!(m.unified.len(), m.lines.len());
        // The changed word only: "1" against "2".
        let (a, b) = (&m.words[6], &m.words[7]);
        assert_eq!(a.iter().map(|w| &m.lines[6][1..][w.0..w.1]).collect::<Vec<&str>>(), ["1"]);
        assert_eq!(b.iter().map(|w| &m.lines[7][1..][w.0..w.1]).collect::<Vec<&str>>(), ["2"]);
        // Rust colors: `let` is a keyword on both sides.
        assert!(m.syntax[6].iter().any(|s| crate::syntax::name_of(s.2) == "keyword"));
        assert!(m.syntax[7].iter().any(|s| crate::syntax::name_of(s.2) == "keyword"));
        // A line's row, and where the cursor rests in it.
        assert_eq!(m.row_of(true, 7), 6);
        assert_eq!(m.split[m.row_of(true, 6)].line(), 7);
    }

    #[test]
    fn notes_and_new_files_and_a_lone_header() {
        // A review note inside a hunk, CodeOS's header for a new file, a hunk with no old side.
        let text = "new file src/b.py\n@@ +1,2 @@\n+import os\n# ▸ note on the line above\n+print(1)\n\n# after\n";
        let m = parse(text);
        assert_eq!(m.info[2], Info::Code { kind: Kind::Added, old: None, new: Some(1) });
        assert_eq!(m.info[3], Info::Meta { hunk: false });
        assert_eq!(m.info[4], Info::Code { kind: Kind::Added, old: None, new: Some(2) });
        // The hunk is over: the blank line and the note after it are not code.
        assert_eq!(m.info[5], Info::Meta { hunk: false });
        assert!(m.syntax[2].iter().any(|s| crate::syntax::name_of(s.2) == "keyword"));
        assert_eq!(hunk_header("@@ -10 +12,0 @@ fn x"), Some((10, 1, 12, 0)));
        assert_eq!(header_path("diff --git a/x y b/x y"), Some("x y"));
    }

    #[test]
    fn typescript_lines_get_colors() {
        let m = parse("diff --git a/card.ts b/card.ts\n--- a/card.ts\n+++ b/card.ts\n@@ -1,2 +1,2 @@\n-export function a() {}\n+export function b() {}\n const x = 1;\n");
        for (i, spans) in m.syntax.iter().enumerate().skip(4) {
            assert!(spans.iter().any(|s| crate::syntax::name_of(s.2) == "keyword"), "line {i}: {spans:?}");
        }
    }

    #[test]
    fn unrelated_lines_mark_no_words() {
        let (a, b) = changed_words("let total = items.iter().sum();", "return Err(\"bad input\".into());");
        assert!(a.is_empty() && b.is_empty());
    }

    #[test]
    fn layout_by_width_and_toggle() {
        assert!(Layout::Auto.split(SPLIT_MIN_WIDTH));
        assert!(!Layout::Auto.split(SPLIT_MIN_WIDTH - 1));
        assert_eq!(Layout::Auto.toggled(true), Layout::Unified);
        assert_eq!(Layout::Unified.toggled(false), Layout::Split);
    }
}
