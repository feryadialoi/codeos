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

use crate::diffhead::Head;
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
    /// A file: its index in `Model::files`, and the line the cursor rests on.
    File(usize, usize),
    /// Lines left out before a hunk: its `@@` line and how many.
    Fold(usize, usize),
    /// Before and Now over the two sides, and the empty row over a file; the cursor passes them.
    Sides(usize),
    Space(usize),
    /// One column: any code line.
    One(usize),
    /// Side by side: the old side, the new side. A context line is on both.
    Two(Option<usize>, Option<usize>),
}

impl Row {
    /// The line the cursor rests on in this row: the new side when there is one.
    pub fn line(self) -> usize {
        match self {
            Row::Meta(l) | Row::One(l) | Row::File(_, l) | Row::Fold(l, _) | Row::Sides(l) | Row::Space(l) => l,
            Row::Two(l, r) => r.or(l).unwrap_or(0),
        }
    }

    /// The first line on this row.
    fn first(self) -> usize {
        match self {
            Row::Two(l, r) => l.into_iter().chain(r).min().unwrap_or(0),
            row => row.line(),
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
    /// Whether a removed or added line has a partner: it changed, rather than came or went.
    paired: Vec<bool>,
    /// The files, in order.
    pub files: Vec<Head>,
    /// Whether every line left out between two hunks is unchanged (a review hides hunks).
    whole: bool,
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

    /// The first line of every change, over all files.
    pub fn changes(&self) -> Vec<usize> {
        self.files.iter().flat_map(|f| f.changes.iter().copied()).collect()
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
    let mut paired = vec![false; n];
    let mut files: Vec<Head> = Vec::new();
    // The new file's next line after the last hunk, to count the lines left out before one.
    let mut next = 1;
    let mut unified = Vec::with_capacity(n);
    let mut split = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        if info[i] == (Info::Meta { hunk: false })
            && let Some(head) = crate::diffhead::head(&lines, i)
        {
            next = 1;
            // The hunk that starts at the file's first line has nothing to say of its own.
            let after = head.last + 1;
            let starts = lines.get(after).and_then(|l| hunk_header(l)).is_some_and(|h| skipped(h, 1) == 0);
            let rest = if starts { after } else { head.last };
            if i > 0 && !lines[i - 1].is_empty() {
                unified.push(Row::Space(rest));
                split.push(Row::Space(rest));
            }
            unified.push(Row::File(files.len(), rest));
            split.push(Row::File(files.len(), rest));
            if lines.get(after).is_some_and(|l| hunk_header(l).is_some()) {
                split.push(Row::Sides(rest));
            }
            if starts {
                next = next_line(&lines[after], next);
            }
            files.push(head);
            i = rest + 1;
            continue;
        }
        match &info[i] {
            Info::Meta { hunk: true } => {
                let left_out = hunk_header(&lines[i]).map_or(0, |h| skipped(h, next));
                next = next_line(&lines[i], next);
                // Nothing between them (Enter opened it): the lines go on, with no row for `@@`.
                if left_out > 0 || files.is_empty() {
                    unified.push(Row::Fold(i, left_out));
                    split.push(Row::Fold(i, left_out));
                }
                i += 1;
            }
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
                if let Some(f) = files.last_mut() {
                    f.changes.push(i);
                }
                let (removed, added): (Vec<usize>, Vec<usize>) = ((i..j).collect(), (j..k).collect());
                for x in 0..removed.len().max(added.len()) {
                    let (l, r) = (removed.get(x).copied(), added.get(x).copied());
                    if let (Some(l), Some(r)) = (l, r) {
                        (paired[l], paired[r]) = (true, true);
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
        let mut t = vec![None; n];
        for (r, row) in rows.iter().enumerate() {
            match *row {
                Row::Sides(_) | Row::Space(_) => {}
                Row::File(f, rest) => t[files[f].first..=rest].fill(Some(r)),
                Row::Two(a, b) => a.into_iter().chain(b).for_each(|l| t[l] = Some(r)),
                Row::Meta(l) | Row::One(l) | Row::Fold(l, _) => t[l] = Some(r),
            }
        }
        // A line with no row of its own (a `@@` with nothing left out) is on the next one.
        let mut below = rows.len().saturating_sub(1);
        let mut on: Vec<usize> = t.into_iter().rev().map(|r| { below = r.unwrap_or(below); below }).collect();
        on.reverse();
        on
    };
    let (unified_row, split_row) = (table(&unified), table(&split));
    let whole = !lines.first().is_some_and(|l| l.starts_with("# Review: "));
    Model { lines, info, syntax, words, paired, files, whole, unified, split, unified_row, split_row, widest }
}

/// How many lines of the new file a hunk leaves out after line `next - 1`. A side with no
/// lines names the line before it.
fn skipped((_, _, start, count): (usize, usize, usize, usize), next: usize) -> usize {
    (start + usize::from(count == 0)).saturating_sub(next)
}

/// The new file's line after a hunk.
fn next_line(header: &str, next: usize) -> usize {
    hunk_header(header).map_or(next, |(_, _, start, count)| start + usize::from(count == 0) + count)
}

/// Whether `editor` is one of CodeOS's diff tabs (Source Control, a commit, a review), drawn
/// here; a .patch file opened from disk is edited as text.
pub fn is_view(editor: &Editor) -> bool {
    editor.file.language == Some(Language::Diff) && editor.file.path.is_none()
}

thread_local! {
    static CACHE: RefCell<Option<(ropey::Rope, Rc<Model>)>> = const { RefCell::new(None) };
}

pub fn model(editor: &Editor) -> Rc<Model> {
    let text = &editor.file.text;
    CACHE.with_borrow_mut(|cache| match cache {
        // The very same text: a diff tab read again has a new one under the same title.
        Some((of, m)) if of.is_instance(text) => m.clone(),
        _ => {
            let m = Rc::new(parse(&text.to_string()));
            *cache = Some((text.clone(), m.clone()));
            m
        }
    })
}

/// Opens the lines left out before the hunk whose `@@` line is `at`, or says why not: the diff
/// with those lines in that hunk as context, so it stays a patch git takes. `old` is the file
/// before the change, which has them all since they did not change.
pub fn unfold(text: &str, at: usize, count: usize, old: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let header = *lines.get(at)?;
    let (a, b, c, d) = hunk_header(header)?;
    let (a, c) = (a + usize::from(b == 0), c + usize::from(d == 0));
    let (first_old, first_new) = (a.checked_sub(count).filter(|&l| l > 0)?, c.checked_sub(count).filter(|&l| l > 0)?);
    let hidden: Vec<&str> = old.lines().skip(first_old - 1).take(count).collect();
    if hidden.len() < count {
        return None;
    }
    let scope = header.splitn(3, "@@").nth(2).unwrap_or("");
    let mut out = String::with_capacity(text.len() + hidden.len() * 40);
    for (i, l) in lines.iter().enumerate() {
        if i == at {
            out.push_str(&format!("@@ -{first_old},{} +{first_new},{} @@{scope}\n", b + count, d + count));
            hidden.iter().for_each(|h| out.push_str(&format!(" {h}\n")));
        } else {
            out.push_str(l);
            out.push('\n');
        }
    }
    Some(out)
}

/// What Enter opens at `line`: the `@@` line, how many lines, and the old file's blob in git;
/// None when the line is no row of left out lines.
pub fn fold_at(editor: &Editor, line: usize) -> Option<(usize, usize, Option<String>)> {
    let model = model(editor);
    let Row::Fold(at, count) = *model.unified.get(model.row_of(false, line))? else { return None };
    let head = model.files.iter().rev().find(|f| f.first < at)?;
    let blob = model.lines[head.first..=head.last].iter().find_map(|l| l.strip_prefix("index ")?.split("..").next().map(String::from));
    Some((at, count, blob.filter(|_| model.whole)))
}

/// How rows are drawn: the first code column shown, the number columns' width, whether changed
/// lines also get a sign, and the backgrounds, as JetBrains has them: green for lines that came,
/// blue for lines that changed (their changed words brighter), gray for lines that went.
struct Palette {
    left: usize,
    digits: usize,
    signs: bool,
    added: Color,
    changed: Color,
    changed_word: Color,
    deleted: Color,
    deleted_word: Color,
}

fn palette(left: usize, digits: usize) -> Palette {
    let signs = signs();
    if crate::theme::light() {
        Palette {
            left,
            digits,
            signs,
            added: Color::Rgb(213, 240, 213),
            changed: Color::Rgb(221, 233, 248),
            changed_word: Color::Rgb(170, 203, 240),
            deleted: Color::Rgb(226, 226, 226),
            deleted_word: Color::Rgb(200, 200, 200),
        }
    } else {
        Palette {
            left,
            digits,
            signs,
            added: Color::Rgb(36, 66, 46),
            changed: Color::Rgb(35, 54, 80),
            changed_word: Color::Rgb(54, 92, 140),
            deleted: Color::Rgb(62, 64, 68),
            deleted_word: Color::Rgb(92, 95, 101),
        }
    }
}

/// Whether changed lines also get `-` and `+`: in a terminal that does not say it shows true
/// color, where the backgrounds may not be told apart.
fn signs() -> bool {
    static SIGNS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    !cfg!(test) && *SIGNS.get_or_init(|| !std::env::var("COLORTERM").is_ok_and(|v| v == "truecolor" || v == "24bit"))
}

/// The columns around the code on every side: the line number, its spaces and a sign's place.
fn gutter(digits: usize) -> usize {
    digits + 4
}

/// A code line's background and its changed words'. In one column the old line of a pair is
/// gray and the new one blue, so which is which needs no sign; side by side both are blue.
fn backgrounds(model: &Model, i: usize, split: bool, p: &Palette) -> (Option<Color>, Option<Color>) {
    let Info::Code { kind, .. } = &model.info[i] else { return (None, None) };
    match (kind, model.paired[i]) {
        (Kind::Context, _) => (None, None),
        (Kind::Added, false) => (Some(p.added), None),
        (Kind::Removed, false) => (Some(p.deleted), None),
        (Kind::Removed, true) if !split => (Some(p.deleted), Some(p.deleted_word)),
        (_, true) => (Some(p.changed), Some(p.changed_word)),
    }
}

/// A line's number, and its sign where signs are drawn.
fn number(model: &Model, i: usize, new_side: bool, here: bool, p: &Palette) -> (String, &'static str, Style) {
    let digits = p.digits;
    let Info::Code { kind, old, new } = &model.info[i] else { return (" ".repeat(digits), " ", Style::default()) };
    let no = if new_side { new.or(*old) } else { old.or(*new) };
    let sign = match kind {
        Kind::Removed if p.signs => "-",
        Kind::Added if p.signs => "+",
        _ => " ",
    };
    let style = if here { Style::default().fg(crate::theme::theme().strong).add_modifier(Modifier::BOLD) } else { Style::default().fg(Color::DarkGray) };
    (format!("{:>digits$}", no.map(|n| n.to_string()).unwrap_or_default()), sign, style)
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

/// One side of a split row, `width` columns. The numbers of both sides meet in the middle: the
/// old side is code then number, the new side number then code.
fn side_spans(model: &Model, line: Option<usize>, new_side: bool, width: usize, here: bool, p: &Palette) -> Vec<Span<'static>> {
    let Some(i) = line else {
        // No line on this side.
        return vec![Span::raw(" ".repeat(width))];
    };
    let (bg, word) = backgrounds(model, i, true, p);
    let (no, sign, mut style) = number(model, i, new_side, here, p);
    if let Some(bg) = bg {
        style = style.bg(bg);
    }
    let code = code_spans(model, i, p.left, width.saturating_sub(gutter(p.digits)), bg, word);
    let mut out = Vec::with_capacity(code.len() + 2);
    if new_side {
        out.push(Span::styled(format!(" {no} {sign} "), style));
        out.extend(code);
    } else {
        out.push(Span::styled(format!("{sign} "), style));
        out.extend(code);
        out.push(Span::styled(format!(" {no} "), style));
    }
    out
}

/// One column: the line's number (a removed line's old one), code.
fn unified_spans(model: &Model, i: usize, width: usize, here: bool, p: &Palette) -> Vec<Span<'static>> {
    let (bg, word) = backgrounds(model, i, false, p);
    let (no, sign, mut style) = number(model, i, true, here, p);
    if let Some(bg) = bg {
        style = style.bg(bg);
    }
    let mut out = vec![Span::styled(format!(" {no} {sign} "), style)];
    out.extend(code_spans(model, i, p.left, width.saturating_sub(gutter(p.digits)), bg, word));
    out
}

/// A file's row, across the whole width: its path, what happened to it, and at the right how
/// many changes it has, or which one the cursor is in.
fn file_line(model: &Model, f: usize, cursor: Option<usize>, width: usize, here: bool) -> Line<'static> {
    let head = &model.files[f];
    let end = model.files.get(f + 1).map_or(model.lines.len(), |n| n.first);
    let at = cursor.filter(|c| (head.first..end).contains(c)).map_or(0, |c| head.changes.iter().filter(|&&s| s <= c).count());
    let count = match (at, head.changes.len()) {
        (_, 0) => String::new(),
        (0, 1) => "1 change ".into(),
        (0, n) => format!("{n} changes "),
        (at, n) => format!("change {at} of {n} "),
    };
    let dim = Style::default().fg(Color::Gray);
    let status = format!("   {}", head.status);
    let room = width.saturating_sub(1 + status.chars().count() + 2 + count.len());
    let path = crate::ui::cut_to(&head.path, room.max(8));
    let used = 1 + crate::editor::text_width(&path) + crate::editor::text_width(&status);
    let mut name = Style::default().fg(crate::theme::theme().strong).add_modifier(Modifier::BOLD);
    if here {
        name = name.fg(crate::theme::theme().accent);
    }
    Line::from(vec![
        Span::raw(" "),
        Span::styled(path, name),
        Span::styled(status, dim),
        Span::raw(" ".repeat(width.saturating_sub(used + count.len()))),
        Span::styled(count, dim),
    ])
    .style(Style::default().bg(crate::theme::row()))
}

/// The quiet row between two changes.
/// It starts `pad` columns in, where the code does.
fn fold_line(model: &Model, i: usize, count: usize, width: usize, here: bool, pad: usize) -> Line<'static> {
    let text = crate::diffhead::between(count, &model.lines[i], model.whole);
    let color = if here { crate::theme::theme().accent } else { Color::DarkGray };
    Line::styled(format!("{}{}", " ".repeat(pad), crate::ui::cut_to(&text, width.saturating_sub(pad))), Style::default().fg(color))
}

/// Before and Now, over the code of each side.
fn sides_line(width: usize, digits: usize) -> Line<'static> {
    let half = width.saturating_sub(1) / 2;
    let before = format!("{:<half$}", "  Before");
    Line::styled(format!("{before}│{}Now", " ".repeat(gutter(digits))), Style::default().fg(Color::DarkGray))
}

/// The column a commit's files start at, after what happened to them.
const NOTE_PATH: usize = 17;

/// What a note line shows: the text after its `#`, a commit's file with its status in words.
fn note(line: &str) -> String {
    let Some(rest) = line.strip_prefix('#') else { return crate::ui::expand_tabs(line) };
    if crate::gitview::file_row(line).is_some() {
        let mut row = rest.trim_start().chars();
        let status = crate::diffhead::word(row.next().unwrap_or(' '));
        return format!("   {status:<14}{}", row.as_str().trim_start());
    }
    crate::ui::expand_tabs(rest)
}

/// A note, or a line of git's that no file row stands for, across the whole width.
fn meta_line(model: &Model, i: usize, left: usize, width: usize, here: bool) -> Line<'static> {
    let l = &model.lines[i];
    let style = match l.chars().next() {
        // The first line says what this is: a commit, a review.
        Some('#') if i == 0 => Style::default().fg(crate::theme::theme().strong).add_modifier(Modifier::BOLD),
        Some('#') => Style::default().fg(Color::Gray),
        Some('\\') => Style::default().fg(Color::DarkGray),
        _ => Style::default(),
    };
    let text: String = note(l).chars().skip(left).take(width).collect();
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
        // A lone hunk: nothing is known of the lines before it.
        .filter(|row| !matches!(row, Row::Fold(..)) || !model.files.is_empty())
        .map(|row| match *row {
            Row::One(i) => Line::from(unified_spans(&model, i, width, false, &p)),
            Row::File(f, _) => file_line(&model, f, None, width, false),
            Row::Fold(i, count) => fold_line(&model, i, count, width, false, gutter(digits)),
            Row::Meta(i) => meta_line(&model, i, 0, width, false),
            Row::Space(_) | Row::Sides(_) | Row::Two(..) => Line::raw(""),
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
        editor.scroll_line = rows.get(top).map_or(0, |r| r.first());
    }
    let digits = model.widest.max(1).to_string().len().max(3);
    let width = area.width as usize;
    let half = width.saturating_sub(1) / 2;
    // The cursor's row: where its code starts, how many columns the code gets, and how many
    // characters of the text are not drawn (the diff's own first one, a note's `#`).
    let (start, room, hidden) = match rows.get(cursor_row) {
        Some(Row::One(_)) => (gutter(digits), width.saturating_sub(gutter(digits)), 1),
        Some(Row::Two(_, Some(_))) => (half + 1 + gutter(digits), width.saturating_sub(half + 1 + gutter(digits)), 1),
        Some(Row::Two(..)) => (2, half.saturating_sub(gutter(digits)), 1),
        Some(Row::Meta(i)) => (0, width, usize::from(model.lines[*i].starts_with('#'))),
        _ => (0, width, 0),
    };
    let whole_row = matches!(rows.get(cursor_row), Some(Row::File(..) | Row::Fold(..)));
    let mut col = if whole_row { 0 } else { editor.screen_col(editor.cursor).saturating_sub(hidden) };
    if let Some(Row::Meta(i)) = rows.get(cursor_row)
        && crate::gitview::file_row(&model.lines[*i]).is_some()
    {
        // `#   M  path` is drawn with the status in words: the path moves, the rest is the word.
        col = if col >= 6 { col + NOTE_PATH - 6 } else { col.min(3) };
    }
    // Sideways, like the editor: the cursor's column stays in the code's columns.
    if follow {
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
            Row::File(f, _) => file_line(&model, f, Some(cursor_line), width, here),
            // Side by side it stays on the left side.
            Row::Fold(i, count) if split => fold_line(&model, i, count, half, here, 2),
            Row::Fold(i, count) => fold_line(&model, i, count, width, here, gutter(digits)),
            Row::Sides(_) => sides_line(width, digits),
            Row::Space(_) => Line::raw(""),
            Row::One(i) => Line::from(unified_spans(&model, i, width, here, &p)),
            Row::Two(l, rr) => {
                let mut spans = side_spans(&model, l, false, half, here, &p);
                spans.push(Span::styled("│", Style::default().fg(Color::DarkGray)));
                spans.extend(side_spans(&model, rr, true, width.saturating_sub(half + 1), here, &p));
                Line::from(spans)
            }
        };
        lines.push(line);
        hits.push((row.line(), 0));
    }
    frame.render_widget(Paragraph::new(lines), area);
    // The terminal's cursor at the cursor's column, on the side it rests on.
    let shown = focused && !rows.is_empty() && cursor_row >= top && cursor_row < top + height;
    let cursor = shown.then(|| {
        let x = start + col.saturating_sub(left);
        Position::new(area.x + (x.min(width.saturating_sub(1))) as u16, area.y + (cursor_row - top) as u16)
    });
    if let Some(c) = cursor {
        frame.set_cursor_position(c);
    }
    (hits, cursor)
}

/// Keeps the cursor on the line its row rests on: a row can stand for several lines of the text
/// (a file's header, a changed line and what it became). A move by one line is a move by one
/// row, past the rows that no line rests on.
pub fn snap(editor: &mut Editor, before: Option<usize>, split: bool) {
    let model = model(editor);
    let line = editor.line_of(editor.cursor);
    let rows = model.rows(split);
    if rows.is_empty() || line >= model.lines.len() || Some(line) == before {
        return;
    }
    let mut r = model.row_of(split, line);
    if let Some(before) = before {
        let from = model.row_of(split, before.min(model.lines.len() - 1));
        let rests = |r: usize| !matches!(rows[r], Row::Sides(_) | Row::Space(_));
        if line == before + 1 {
            r = (from + 1..rows.len()).find(|&r| rests(r)).unwrap_or(from);
        } else if line + 1 == before {
            r = (0..from).rev().find(|&r| rests(r)).unwrap_or(from);
        }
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
        // The four header lines and the first `@@` are one row; side by side Before and Now
        // follow it, then the removed line beside the first added one, the second alone.
        assert_eq!(m.unified[..2], [Row::File(0, 4), Row::One(5)]);
        assert_eq!(m.split[..5], [Row::File(0, 4), Row::Sides(4), Row::Two(Some(5), Some(5)), Row::Two(Some(6), Some(7)), Row::Two(None, Some(8))]);
        assert_eq!((m.unified.len(), m.split.len()), (7, 7));
        assert_eq!((m.files[0].changes.as_slice(), &m.paired[6..9]), ([6].as_slice(), [true, true, false].as_slice()));
        // The changed word only: "1" against "2".
        let (a, b) = (&m.words[6], &m.words[7]);
        assert_eq!(a.iter().map(|w| &m.lines[6][1..][w.0..w.1]).collect::<Vec<&str>>(), ["1"]);
        assert_eq!(b.iter().map(|w| &m.lines[7][1..][w.0..w.1]).collect::<Vec<&str>>(), ["2"]);
        // Rust colors: `let` is a keyword on both sides.
        assert!(m.syntax[6].iter().any(|s| crate::syntax::name_of(s.2) == "keyword"));
        assert!(m.syntax[7].iter().any(|s| crate::syntax::name_of(s.2) == "keyword"));
        // A line's row, and where the cursor rests in it.
        assert_eq!(m.row_of(true, 7), 3);
        assert_eq!(m.split[m.row_of(true, 6)].line(), 7);
    }

    /// Two hunks of a ten-line file: line 2 changes, line 9 goes and a line comes after 10.
    const TWO: &str = "diff --git a/a.rs b/a.rs\nindex 1..2 100644\n--- a/a.rs\n+++ b/a.rs\n@@ -1,3 +1,3 @@\n l1\n-l2\n+L2\n l3\n@@ -8,3 +8,3 @@ fn f() {\n l8\n-l9\n l10\n+l11\n";

    fn drawn(text: &str, split: bool) -> (Vec<String>, ratatui::buffer::Buffer) {
        let mut editor = Editor::new(crate::file::File::view("d".into(), ropey::Rope::from_str(text), Some(Language::Diff)));
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 24)).unwrap();
        term.draw(|f| {
            draw(f, &mut editor, f.area(), split, true, true);
        })
        .unwrap();
        let buf = term.backend().buffer().clone();
        let rows = (0..24).map(|y| (0..90).map(|x| buf[(x, y)].symbol()).collect::<String>().trim_end().to_string()).collect();
        (rows, buf)
    }

    #[test]
    fn a_drawn_diff_has_words_and_no_git_symbols() {
        // spec: diff-view.AC-003
        for split in [false, true] {
            let (rows, _) = drawn(TWO, split);
            let all = rows.join("\n");
            for sign in ["diff --git", "index ", "@@", "+++", "---", "+L2", "-l2", "+ L2", "- l2"] {
                assert!(!all.contains(sign), "{sign} in\n{all}");
            }
            assert!(rows[0].starts_with(" a.rs   Modified") && rows[0].ends_with("3 changes"), "{all}");
            assert!(all.contains("4 unchanged lines, in fn f()"), "{all}");
            assert_eq!(split, rows[1].contains("Before") && rows[1].contains("Now"), "{all}");
        }
    }

    #[test]
    fn came_changed_and_went_have_their_own_colors() {
        // spec: diff-view.AC-004
        let p = palette(0, 3);
        let (rows, buf) = drawn(TWO, true);
        let y = |s: &str| rows.iter().position(|r| r.contains(s)).unwrap() as u16;
        let (changed, went, came) = (y("L2"), y("l9"), y("l11"));
        assert_eq!((buf[(20, changed)].bg, buf[(80, changed)].bg), (p.changed, p.changed));
        assert_eq!((buf[(20, went)].bg, buf[(80, went)].bg), (p.deleted, Color::Reset));
        assert_eq!((buf[(20, came)].bg, buf[(80, came)].bg), (Color::Reset, p.added));
        // One column: the old line gray, the new one under it blue.
        let (rows, buf) = drawn(TWO, false);
        let y = |s: &str| rows.iter().position(|r| r.contains(s)).unwrap() as u16;
        assert_eq!((buf[(40, y("l2"))].bg, buf[(40, y("L2"))].bg), (p.deleted, p.changed));
    }

    #[test]
    fn unfolding_keeps_a_patch_git_takes() {
        let old: String = (1..=10).map(|i| format!("l{i}\n")).collect();
        let open = unfold(TWO, 9, 4, &old).unwrap();
        assert!(open.contains("@@ -4,7 +4,7 @@ fn f() {\n l4\n l5\n l6\n l7\n l8\n-l9\n"), "{open}");
        let m = parse(&open);
        assert!(!m.unified.iter().any(|r| matches!(r, Row::Fold(..))), "{:?}", m.unified);
        assert_eq!(m.row_of(false, 9), m.row_of(false, 10), "the @@ line is on the row after it");
        // A file that does not have those lines opens nothing.
        assert_eq!(unfold(TWO, 9, 4, "l1\n"), None);
    }

    #[test]
    fn a_review_does_not_call_hidden_lines_unchanged() {
        let review = format!("# Review: w (worktree), since abc\n\n{TWO}");
        let all = drawn(&review, false).0.join("\n");
        assert!(all.contains("4 lines not shown, in fn f()") && !all.contains("unchanged"), "{all}");
        assert!(all.starts_with(" Review: w"), "{all}");
    }

    #[test]
    fn a_commit_lists_its_files_in_words_with_the_cursor_on_the_path() {
        // spec: diff-view.AC-010
        let text = "# Commit a1: Fix\n#\n# 1 files changed. hint\n#   M  a.rs\n\n";
        let mut editor = Editor::new(crate::file::File::view("c".into(), ropey::Rope::from_str(&format!("{text}{TWO}")), Some(Language::Diff)));
        editor.set_cursor(text.find("a.rs").unwrap());
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 24)).unwrap();
        let mut at = None;
        term.draw(|f| at = draw(f, &mut editor, f.area(), false, true, true).1).unwrap();
        let at = at.unwrap();
        let buf = term.backend().buffer();
        let row: String = (0..90).map(|x| buf[(x, at.y)].symbol()).collect();
        assert_eq!(row.trim_end(), "   Modified      a.rs");
        assert_eq!(buf[(at.x, at.y)].symbol(), "a");
        let all: String = buf.content().iter().map(|c| c.symbol()).collect();
        assert!(!all.contains('#'), "{all}");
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
