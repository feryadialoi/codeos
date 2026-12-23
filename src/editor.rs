//! An Editor shows one File: the cursor, the selection, scrolling and every edit.

use unicode_width::UnicodeWidthChar;

use crate::file::{File, Indent};

/// Columns a tab character takes on screen.
pub const TAB_WIDTH: usize = 4;

/// What the last change was, so a run of typing undoes as one step.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    None,
    Typing,
    Deleting,
    Other,
}

/// One more cursor, with its own selection, besides the main one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cursor {
    pub cursor: usize,
    pub anchor: Option<usize>,
    want_col: Option<usize>,
}

impl Cursor {
    /// A cursor with an optional selection from `anchor`.
    pub fn at(cursor: usize, anchor: Option<usize>) -> Cursor {
        Cursor { cursor, anchor, want_col: None }
    }

    fn start(&self) -> usize {
        self.anchor.map_or(self.cursor, |a| a.min(self.cursor))
    }
}

pub struct Editor {
    pub file: File,
    /// Character index of the main cursor.
    pub cursor: usize,
    /// The other end of the main selection, when there is one.
    pub anchor: Option<usize>,
    /// Screen column that up and down try to keep.
    want_col: Option<usize>,
    /// The other cursors, when there are several (⌘D, add cursor above or below).
    pub extra: Vec<Cursor>,
    pub scroll_line: usize,
    pub scroll_col: usize,
    last_change: Change,
    /// Set while one step runs for each of several cursors: only the first one records undo.
    in_batch: bool,
    /// Set during a vim change with its insert: everything undoes as one step.
    grouping: bool,
    /// Where to draw the cursor when it differs from `cursor` (vim visual mode, whose
    /// selection includes the character under the cursor).
    pub display_cursor: Option<usize>,
    /// Folded line ranges: the first line stays shown, the rest up to the last are hidden.
    pub folds: Vec<(usize, usize)>,
    /// Inlay hints from the language server: text drawn before the character at `pos`.
    pub inlay: Vec<(usize, String)>,
    /// Other uses of the symbol under the cursor (see highlight.rs): start, end, is a write.
    pub refs: Vec<(usize, usize, bool)>,
    /// Vim marks (m a): character positions, moved by edits before them.
    pub marks: std::collections::HashMap<char, usize>,
    /// Line starts :g marked before acting, moved by edits like marks; usize::MAX once the
    /// line is gone.
    pub tracked: Vec<usize>,
    /// Word wrap's width in columns, set when the view draws; None without wrap.
    pub wrap_width: Option<usize>,
    /// Selections before each Expand Selection, so Shrink Selection can step back.
    expansions: Vec<(usize, Option<usize>)>,
    /// The inserted snippet whose tabstops Tab walks, moved by every edit.
    pub snippet: Option<crate::snippet::Session>,
    /// Colors over the syntax colors (TODO comments ...), for the current revision.
    pub deco: crate::decorate::Cache,
    /// Misspelled words on the lines on screen, set as the view draws (spell.rs).
    pub misspelled: Vec<(usize, usize)>,
}

/// The on-screen width of a character at screen column `col`.
pub fn char_width(c: char, col: usize) -> usize {
    match c {
        '\t' => TAB_WIDTH - col % TAB_WIDTH,
        '\n' | '\r' => 0,
        c => c.width().unwrap_or(0),
    }
}

/// The grapheme clusters of a line, as (char offset, char count, screen width) from
/// screen column 0. An emoji with a skin tone, a ZWJ family or ❤️ (U+2764 U+FE0F) is one
/// cluster, drawn in two cells.
pub fn clusters(line: &str) -> Vec<(usize, usize, usize)> {
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width::UnicodeWidthStr;
    let mut out = Vec::new();
    let (mut at, mut col) = (0, 0);
    for g in line.graphemes(true) {
        let n = g.chars().count();
        let first = g.chars().next().unwrap_or(' ');
        let w = if n == 1 || matches!(first, '\t' | '\n' | '\r') { char_width(first, col) } else { g.width() };
        out.push((at, n, w));
        at += n;
        col += w;
    }
    out
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Editor {
    pub fn new(file: File) -> Editor {
        Editor {
            file,
            cursor: 0,
            anchor: None,
            want_col: None,
            extra: Vec::new(),
            scroll_line: 0,
            scroll_col: 0,
            last_change: Change::None,
            in_batch: false,
            grouping: false,
            display_cursor: None,
            folds: Vec::new(),
            wrap_width: None,
            inlay: Vec::new(),
            refs: Vec::new(),
            marks: std::collections::HashMap::new(),
            tracked: Vec::new(),
            expansions: Vec::new(),
            snippet: None,
            deco: Default::default(),
            misspelled: Vec::new(),
        }
    }

    // ---- several cursors -------------------------------------------------------------

    /// Runs `step` once for every cursor, from the last in the file to the first, so an edit
    /// never moves a cursor that has not had its turn. Cursors already done move by however
    /// much the text grew or shrank. The whole run undoes as one step.
    pub fn each(&mut self, mut step: impl FnMut(&mut Editor)) {
        self.each_indexed(|e, _| step(e));
    }

    /// `each`, telling `step` which cursor it runs for: 0 for the first in the file.
    pub fn each_indexed(&mut self, mut step: impl FnMut(&mut Editor, usize)) {
        if self.extra.is_empty() {
            step(self, 0);
            return;
        }
        let count = self.extra.len() + 1;
        let main = Cursor { cursor: self.cursor, anchor: self.anchor, want_col: self.want_col };
        let mut all: Vec<(Cursor, bool)> = self.extra.drain(..).map(|c| (c, false)).collect();
        all.push((main, true));
        all.sort_by_key(|(c, _)| std::cmp::Reverse(c.start()));
        let mut done: Vec<(Cursor, bool)> = Vec::with_capacity(all.len());
        for (i, (c, is_main)) in all.into_iter().enumerate() {
            self.cursor = c.cursor;
            self.anchor = c.anchor;
            self.want_col = c.want_col;
            self.in_batch = i > 0;
            let before = self.len() as isize;
            step(self, count - 1 - i);
            let delta = self.len() as isize - before;
            if delta != 0 {
                let shift = |x: usize| (x as isize + delta).max(0) as usize;
                for (d, _) in done.iter_mut() {
                    d.cursor = shift(d.cursor);
                    d.anchor = d.anchor.map(shift);
                }
            }
            done.push((Cursor { cursor: self.cursor, anchor: self.anchor, want_col: self.want_col }, is_main));
        }
        self.in_batch = false;
        // Cursors that landed on the same spot become one.
        done.sort_by_key(|(c, is_main)| (c.cursor, !*is_main));
        let mut seen = std::collections::HashSet::new();
        for (c, is_main) in done {
            if !seen.insert(c.cursor) && !is_main {
                continue;
            }
            if is_main {
                self.cursor = c.cursor;
                self.anchor = c.anchor;
                self.want_col = c.want_col;
            } else {
                self.extra.push(c);
            }
        }
        self.extra.retain(|c| c.cursor != self.cursor);
    }

    /// Back to one cursor.
    pub fn single_cursor(&mut self) {
        self.extra.clear();
    }

    /// Every selection, the main one included, as ordered ranges.
    pub fn selections(&self) -> Vec<(usize, usize)> {
        let mut out: Vec<(usize, usize)> = self
            .extra
            .iter()
            .filter_map(|c| c.anchor.filter(|a| *a != c.cursor).map(|a| (a.min(c.cursor), a.max(c.cursor))))
            .collect();
        out.extend(self.selection());
        out.sort();
        out
    }

    /// ⌘D: selects the word at the cursor, then adds a cursor at each next match of the
    /// selection. Returns false when there is nothing more to add.
    pub fn add_next_match(&mut self) -> bool {
        let Some((a, b)) = self.selection() else {
            let (start, end) = self.word_at(self.cursor);
            if start == end {
                return false;
            }
            self.anchor = Some(start);
            self.cursor = end;
            self.last_change = Change::None;
            return true;
        };
        let needle = self.file.text.slice(a..b).to_string();
        let taken: Vec<usize> = self.selections().iter().map(|s| s.0).collect();
        let matches = self.find_all_with(&needle, false);
        let next = matches
            .iter()
            .find(|m| m.0 >= b && !taken.contains(&m.0))
            .or_else(|| matches.iter().find(|m| !taken.contains(&m.0)));
        let Some(&(start, end)) = next else { return false };
        self.extra.push(Cursor { cursor: self.cursor, anchor: self.anchor, want_col: None });
        self.anchor = Some(start);
        self.cursor = end;
        self.want_col = None;
        self.last_change = Change::None;
        true
    }

    /// A column (block) selection from `from` to `to`, as Alt+drag makes it: on every line
    /// between them, the same columns selected, each its own cursor. Lines too short to
    /// reach the left column are left out. The main cursor is on `to`'s line.
    pub fn column_select(&mut self, from: usize, to: usize) {
        let col = |e: &Editor, p: usize| p - e.line_start(e.line_of(p));
        let (from_col, to_col) = (col(self, from), col(self, to));
        let (left, right) = (from_col.min(to_col), from_col.max(to_col));
        let (first, last) = (self.line_of(from.min(to)), self.line_of(from.max(to)));
        let main_line = self.line_of(to);
        self.extra.clear();
        for line in first..=last {
            let (start, end) = (self.line_start(line), self.line_end(line));
            if line != main_line && end - start < left {
                continue;
            }
            let (a, b) = (start + left.min(end - start), start + right.min(end - start));
            // The cursor is on the side the pointer moved to.
            let (anchor, cursor) = if to_col >= from_col { (a, b) } else { (b, a) };
            if line == main_line {
                self.anchor = Some(anchor);
                self.cursor = cursor;
            } else {
                self.extra.push(Cursor { cursor, anchor: Some(anchor), want_col: None });
            }
        }
        self.last_change = Change::None;
    }

    /// Adds a cursor on the line above or below the main one.
    pub fn add_cursor_vertical(&mut self, up: bool) {
        let old = Cursor { cursor: self.cursor, anchor: None, want_col: self.want_col };
        let line = self.line_of(self.cursor);
        if (up && line == 0) || (!up && line + 1 >= self.line_count()) {
            return;
        }
        self.vertical(if up { -1 } else { 1 }, false);
        if !self.extra.iter().any(|c| c.cursor == old.cursor) {
            self.extra.push(old);
        }
        self.extra.retain(|c| c.cursor != self.cursor);
    }

    /// The word around `pos`, or an empty range when there is none.
    pub fn word_at(&self, pos: usize) -> (usize, usize) {
        let text = &self.file.text;
        let len = self.len();
        let mut start = pos;
        while start > 0 && is_word(text.char(start - 1)) {
            start -= 1;
        }
        let mut end = pos;
        while end < len && is_word(text.char(end)) {
            end += 1;
        }
        (start, end)
    }

    // ---- syntax selection ------------------------------------------------------------

    /// ⌥↑: grows the selection to the next larger piece of syntax (word, expression, block,
    /// function). Without a grammar: word, line, then the whole file.
    pub fn expand_selection(&mut self) {
        self.single_cursor();
        let (a, b) = self.selection().unwrap_or((self.cursor, self.cursor));
        let Some((na, nb)) = self.syntax_parent(a, b).or_else(|| self.plain_parent(a, b)) else { return };
        if (na, nb) == (a, b) {
            return;
        }
        self.expansions.push((self.cursor, self.anchor));
        self.anchor = Some(na);
        self.cursor = nb;
        self.want_col = None;
        self.last_change = Change::None;
    }

    /// ⌥↓: steps back to the selection before the last Expand Selection.
    pub fn shrink_selection(&mut self) {
        if let Some((cursor, anchor)) = self.expansions.pop() {
            self.cursor = cursor;
            self.anchor = anchor;
            self.want_col = None;
        }
    }

    /// The smallest named syntax node that holds more than `a..b`, as characters.
    fn syntax_parent(&mut self, a: usize, b: usize) -> Option<(usize, usize)> {
        let (ba, bb) = (self.file.text.char_to_byte(a), self.file.text.char_to_byte(b));
        let range = {
            let tree = self.file.tree()?;
            let mut node = tree.root_node().named_descendant_for_byte_range(ba, bb)?;
            loop {
                let r = node.byte_range();
                if r.start <= ba && r.end >= bb && (r.start < ba || r.end > bb) {
                    break r;
                }
                node = node.parent()?;
            }
        };
        let text = &self.file.text;
        let (mut start, mut end) = (text.byte_to_char(range.start), text.byte_to_char(range.end));
        // A node ending with its line break (Python, Shell) selects without the break.
        while end > start && matches!(text.char(end - 1), '\n' | '\r') && end > b {
            end -= 1;
        }
        if start > a {
            start = a;
        }
        Some((start, end))
    }

    fn plain_parent(&self, a: usize, b: usize) -> Option<(usize, usize)> {
        let word = self.word_at(a);
        if a == b && word.0 != word.1 {
            return Some(word);
        }
        let (first, last) = (self.line_of(a), self.line_of(b));
        let line = (self.line_start(first), self.line_end(last));
        if line != (a, b) && line.0 <= a && line.1 >= b {
            return Some(line);
        }
        Some((0, self.len()))
    }

    // ---- positions -------------------------------------------------------------------

    pub fn len(&self) -> usize {
        self.file.text.len_chars()
    }

    pub fn line_count(&self) -> usize {
        self.file.text.len_lines()
    }

    pub fn line_of(&self, pos: usize) -> usize {
        self.file.text.char_to_line(pos.min(self.len()))
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.file.text.line_to_char(line.min(self.line_count() - 1))
    }

    /// Where the line's text ends, before its line break.
    pub fn line_end(&self, line: usize) -> usize {
        let line = line.min(self.line_count() - 1);
        let start = self.line_start(line);
        let slice = self.file.text.line(line);
        let mut len = slice.len_chars();
        while len > 0 && matches!(slice.char(len - 1), '\n' | '\r') {
            len -= 1;
        }
        start + len
    }

    /// The line's text without its line break.
    pub fn line_text(&self, line: usize) -> String {
        self.file.text.slice(self.line_start(line)..self.line_end(line)).to_string()
    }

    /// (line, column in characters) of a position.
    pub fn line_col(&self, pos: usize) -> (usize, usize) {
        let line = self.line_of(pos);
        (line, pos - self.line_start(line))
    }

    /// Screen column of a position, counting tabs and wide characters.
    pub fn screen_col(&self, pos: usize) -> usize {
        let line = self.line_of(pos);
        let start = self.line_start(line);
        let text = self.file.text.slice(start..self.line_end(line)).to_string();
        clusters(&text).into_iter().take_while(|(at, _, _)| start + at < pos).map(|(_, _, w)| w).sum()
    }

    /// The cluster boundary before `pos` (one char across a line break).
    pub fn prev_boundary(&self, pos: usize) -> usize {
        let line = self.line_of(pos);
        let start = self.line_start(line);
        if pos <= start {
            return pos.saturating_sub(1);
        }
        let text = self.file.text.slice(start..pos).to_string();
        clusters(&text).last().map_or(pos - 1, |(at, _, _)| start + at)
    }

    /// The cluster boundary after `pos`.
    pub fn next_boundary(&self, pos: usize) -> usize {
        let line = self.line_of(pos);
        let end = self.line_end(line);
        if pos >= end {
            return (pos + 1).min(self.len());
        }
        let text = self.file.text.slice(pos..end).to_string();
        clusters(&text).first().map_or(pos + 1, |(_, n, _)| pos + n)
    }

    /// The position on `line` closest to screen column `col`.
    pub fn pos_at_screen_col(&self, line: usize, col: usize) -> usize {
        let start = self.line_start(line);
        let end = self.line_end(line);
        let text = self.file.text.slice(start..end).to_string();
        let mut x = 0;
        for (i, _, w) in clusters(&text) {
            if x + w / 2 >= col && w > 0 || x >= col {
                return start + i;
            }
            x += w;
        }
        end
    }

    /// The selection as an ordered range, when it is not empty.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let anchor = self.anchor?;
        (anchor != self.cursor).then(|| (anchor.min(self.cursor), anchor.max(self.cursor)))
    }

    pub fn selected_text(&self) -> Option<String> {
        self.selection().map(|(a, b)| self.file.text.slice(a..b).to_string())
    }

    /// First and last line touched by the selection, or the cursor's line.
    fn selected_lines(&self) -> (usize, usize) {
        match self.selection() {
            Some((a, b)) => {
                let last = self.line_of(b);
                // A selection ending at the start of a line does not include that line.
                let last = if b == self.line_start(last) && last > self.line_of(a) { last - 1 } else { last };
                (self.line_of(a), last)
            }
            None => {
                let l = self.line_of(self.cursor);
                (l, l)
            }
        }
    }

    // ---- moving ----------------------------------------------------------------------

    fn move_to(&mut self, pos: usize, select: bool) {
        if select {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = pos.min(self.len());
        self.last_change = Change::None;
        self.expansions.clear();
    }

    pub fn left(&mut self, select: bool) {
        self.want_col = None;
        match self.selection() {
            Some((a, _)) if !select => self.move_to(a, false),
            _ => self.move_to(self.prev_boundary(self.cursor), select),
        }
    }

    pub fn right(&mut self, select: bool) {
        self.want_col = None;
        match self.selection() {
            Some((_, b)) if !select => self.move_to(b, false),
            _ => self.move_to(self.next_boundary(self.cursor), select),
        }
    }

    fn vertical(&mut self, lines: isize, select: bool) {
        let pos = self.vertical_target(lines);
        let want = self.want_col;
        self.move_to(pos, select);
        self.want_col = want;
    }

    /// Where moving `lines` up (negative) or down would put the cursor, keeping its screen
    /// column. Remembers that column for the next vertical move.
    pub fn vertical_target(&mut self, lines: isize) -> usize {
        if let Some(w) = self.wrap_width.filter(|w| *w > 0) {
            return self.vertical_wrapped(lines, w);
        }
        let want = *self.want_col.get_or_insert(self.screen_col(self.cursor));
        let here = self.line_of(self.cursor);
        // Folded lines are stepped over.
        let line = if lines < 0 {
            let n = lines.unsigned_abs();
            if self.shown_above(here) < n {
                return 0;
            }
            self.back(here, n)
        } else {
            let n = lines as usize;
            if self.visible_between(here, self.line_count()) < n {
                return self.len();
            }
            self.advance(here, n)
        };
        self.pos_at_screen_col(line, want)
    }

    /// Screen rows a line takes: one, or more when wrapped. A cursor after the last
    /// character always has room, so a line of exactly the width takes one more row.
    pub fn rows_of(&self, line: usize) -> usize {
        match self.wrap_width.filter(|w| *w > 0) {
            Some(w) => self.screen_col(self.line_end(line)) / w + 1,
            None => 1,
        }
    }

    /// Up and down by screen row when wrapped, keeping the column within the row.
    fn vertical_wrapped(&mut self, lines: isize, w: usize) -> usize {
        let col = self.screen_col(self.cursor);
        let want = *self.want_col.get_or_insert(col % w);
        let (mut line, mut row) = (self.line_of(self.cursor), col / w);
        for _ in 0..lines.unsigned_abs() {
            if lines > 0 {
                if row + 1 < self.rows_of(line) {
                    row += 1;
                } else if self.visible_between(line, self.line_count()) == 0 {
                    return self.len();
                } else {
                    line = self.advance(line, 1);
                    row = 0;
                }
            } else if row > 0 {
                row -= 1;
            } else if self.shown_above(line) == 0 {
                return 0;
            } else {
                line = self.back(line, 1);
                row = self.rows_of(line) - 1;
            }
        }
        self.pos_at_screen_col(line, row * w + want)
    }

    /// Inlay hints on `line`: offset in the line and text, in order.
    pub fn line_hints(&self, line: usize) -> Vec<(usize, &str)> {
        let (s, e) = (self.line_start(line), self.line_end(line));
        let mut v: Vec<(usize, &str)> = self.inlay.iter().filter(|h| h.0 >= s && h.0 <= e).map(|h| (h.0 - s, h.1.as_str())).collect();
        v.sort_by_key(|h| h.0);
        v
    }

    /// Columns the hints before `pos` (and at it) add on its line.
    pub fn hint_shift(&self, pos: usize) -> usize {
        let line = self.line_of(pos);
        let at = pos - self.line_start(line);
        self.line_hints(line).iter().filter(|h| h.0 <= at).map(|h| crate::editor::text_width(h.1)).sum()
    }

    /// The text column under screen column `x` of `line`, with its hints drawn.
    pub fn col_without_hints(&self, line: usize, x: usize) -> usize {
        let start = self.line_start(line);
        let mut shift = 0;
        for (at, text) in self.line_hints(line) {
            let col = self.screen_col(start + at);
            if x < col + shift {
                break;
            }
            let w = text_width(text);
            if x < col + shift + w {
                return col;
            }
            shift += w;
        }
        x - shift
    }

    // ---- folding -----------------------------------------------------------------------

    /// Hidden inside a fold.
    pub fn is_hidden(&self, line: usize) -> bool {
        self.folds.iter().any(|&(s, e)| line > s && line <= e)
    }

    /// The fold starting on `line`, if it is folded.
    pub fn fold_at(&self, line: usize) -> Option<(usize, usize)> {
        self.folds.iter().copied().find(|f| f.0 == line)
    }

    /// How many shown lines are above `line`.
    fn shown_above(&self, line: usize) -> usize {
        if line == 0 { 0 } else { 1 + self.visible_between(0, line) - usize::from(self.is_hidden(0)) }
    }

    /// Lines shown from `from` (exclusive) up to `to` (exclusive).
    fn visible_between(&self, from: usize, to: usize) -> usize {
        (from + 1..to.min(self.line_count())).filter(|l| !self.is_hidden(*l)).count()
    }

    /// The shown line `n` shown lines below `line`, or the last shown line.
    pub fn advance(&self, line: usize, n: usize) -> usize {
        let mut l = line;
        let mut left = n;
        let mut next = line + 1;
        while left > 0 && next < self.line_count() {
            if !self.is_hidden(next) {
                l = next;
                left -= 1;
            }
            next += 1;
        }
        l
    }

    /// The shown line `n` shown lines above `line`, or the first.
    pub fn back(&self, line: usize, n: usize) -> usize {
        let mut l = line;
        let mut left = n;
        while left > 0 && l > 0 {
            l -= 1;
            if !self.is_hidden(l) {
                left -= 1;
            }
        }
        while l > 0 && self.is_hidden(l) {
            l -= 1;
        }
        l
    }

    /// The lines on screen from the top of the view, `height` of them at most.
    pub fn view_lines(&self, height: usize) -> Vec<usize> {
        let mut first = self.scroll_line.min(self.line_count().saturating_sub(1));
        while first > 0 && self.is_hidden(first) {
            first -= 1;
        }
        let mut out = Vec::with_capacity(height);
        let mut l = first;
        while out.len() < height && l < self.line_count() {
            if !self.is_hidden(l) {
                out.push(l);
            }
            l += 1;
        }
        out
    }

    fn indent_of(&self, line: usize) -> Option<usize> {
        let mut width = 0;
        for c in self.file.text.line(line).chars() {
            match c {
                ' ' => width += 1,
                '\t' => width += TAB_WIDTH,
                '\n' | '\r' => return None,
                _ => return Some(width),
            }
        }
        None
    }

    /// The lines that fold under `line`: the more indented ones after it, by indentation.
    pub fn foldable(&self, line: usize) -> Option<(usize, usize)> {
        let indent = self.indent_of(line)?;
        let mut end = line;
        let mut l = line + 1;
        while l < self.line_count() {
            match self.indent_of(l) {
                Some(i) if i <= indent => break,
                Some(_) => end = l,
                None => {}
            }
            l += 1;
        }
        (end > line).then_some((line, end))
    }

    /// The innermost foldable range holding `line`.
    fn enclosing(&self, line: usize) -> Option<(usize, usize)> {
        (0..=line).rev().find_map(|l| self.foldable(l).filter(|r| r.1 >= line))
    }

    /// Folds the region the cursor is in; the cursor moves to its first line.
    pub fn fold(&mut self) {
        let line = self.line_of(self.cursor);
        // On a line that opens a region, fold that one; else the one around the cursor.
        let range = self.foldable(line).filter(|_| self.fold_at(line).is_none()).or_else(|| {
            let mut r = self.enclosing(line)?;
            // Already folded here: fold the next one out.
            while self.fold_at(r.0).is_some() && r.0 > 0 {
                r = self.enclosing(r.0 - 1)?;
            }
            Some(r)
        });
        if let Some(r) = range {
            if !self.folds.contains(&r) {
                self.folds.push(r);
            }
            if self.line_of(self.cursor) != r.0 {
                self.anchor = None;
                self.cursor = self.line_start(r.0) + self.indent_of(r.0).unwrap_or(0).min(self.line_end(r.0) - self.line_start(r.0));
            }
        }
    }

    /// Opens the fold on the cursor's line, or the one around it.
    pub fn unfold(&mut self) {
        let line = self.line_of(self.cursor);
        self.folds.retain(|&(s, e)| !(line >= s && line <= e));
    }

    pub fn toggle_fold(&mut self) {
        let line = self.line_of(self.cursor);
        if self.fold_at(line).is_some() {
            self.unfold();
        } else {
            self.fold();
        }
    }

    /// Folds or unfolds the region that starts on `line`, as a click on its gutter arrow does.
    /// A cursor the fold would hide moves to the fold's first line.
    pub fn toggle_fold_at(&mut self, line: usize) {
        if self.fold_at(line).is_some() {
            self.folds.retain(|f| f.0 != line);
        } else if let Some(r) = self.foldable(line) {
            self.folds.push(r);
            if self.is_hidden(self.line_of(self.cursor)) {
                self.anchor = None;
                self.cursor = self.line_start(line) + self.indent_of(line).unwrap_or(0).min(self.line_end(line) - self.line_start(line));
            }
        }
    }

    pub fn fold_all(&mut self) {
        self.folds = (0..self.line_count()).filter_map(|l| self.foldable(l)).collect();
        let line = self.line_of(self.cursor);
        if self.is_hidden(line) {
            let top = self.folds.iter().filter(|f| line > f.0 && line <= f.1).map(|f| f.0).min().unwrap_or(0);
            self.cursor = self.line_start(top);
            self.anchor = None;
        }
    }

    /// Opens the folds that hide `line`.
    pub fn reveal_line(&mut self, line: usize) {
        self.folds.retain(|&(s, e)| !(line > s && line <= e));
    }

    /// Moves the cursor without touching the selection or the remembered column, for vim
    /// motions that manage those themselves.
    pub fn set_cursor(&mut self, pos: usize) {
        self.cursor = pos.min(self.len());
        self.last_change = Change::None;
    }

    pub fn char_at(&self, pos: usize) -> Option<char> {
        (pos < self.len()).then(|| self.file.text.char(pos))
    }

    pub fn forget_column(&mut self) {
        self.want_col = None;
    }

    // ---- undo groups (vim) -----------------------------------------------------------

    /// Starts one undo step that lasts until `end_group`, like a vim change with its insert.
    pub fn begin_group(&mut self) {
        if !self.grouping {
            self.file.checkpoint(self.cursor, self.anchor);
            self.grouping = true;
        }
    }

    pub fn end_group(&mut self) {
        self.grouping = false;
        self.last_change = Change::None;
    }

    /// Deletes a range as one edit.
    pub fn delete_range(&mut self, start: usize, end: usize) {
        let end = end.min(self.len());
        if end <= start {
            return;
        }
        self.begin(Change::Other);
        self.replace(start, end, "");
        self.cursor = start;
        self.anchor = None;
    }

    /// Inserts text at a position as one edit; the cursor ends after it.
    pub fn insert_at(&mut self, pos: usize, text: &str) {
        self.begin(Change::Other);
        let pos = pos.min(self.len());
        self.replace(pos, pos, text);
        self.cursor = pos + text.chars().count();
        self.anchor = None;
    }

    /// Replaces a range with text as one edit; the cursor ends at the range start.
    /// Reads the file from disk again as one undoable change, keeping the cursor's line
    /// and column where it can.
    pub fn reload(&mut self) -> std::io::Result<()> {
        let Some(path) = self.file.path.clone() else { return Ok(()) };
        let text = std::fs::read_to_string(&path)?;
        if self.file.text != text.as_str() {
            let (line, col) = (self.line_of(self.cursor), self.cursor - self.line_start(self.line_of(self.cursor)));
            let scroll = self.scroll_line;
            self.replace_range(0, self.len(), &text);
            let line = line.min(self.line_count().saturating_sub(1));
            let pos = (self.line_start(line) + col).min(self.line_end(line));
            self.set_cursor(pos);
            self.scroll_line = scroll.min(self.line_count().saturating_sub(1));
            self.last_change = Change::None;
        }
        self.file.mark_saved();
        Ok(())
    }

    /// Before a save: the text as .editorconfig asks (trailing blanks, line breaks, the final
    /// line break), as one undo step. Only the part that differs is replaced, and the cursor
    /// keeps its line and column where it can.
    pub fn fix_for_save(&mut self) {
        if self.file.editorconfig.is_empty() {
            return;
        }
        let old = self.file.text.to_string();
        let Some(new) = crate::editorconfig::fix(&old, &self.file.editorconfig) else { return };
        let (a, b): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
        let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
        let suffix = a[prefix..].iter().rev().zip(b[prefix..].iter().rev()).take_while(|(x, y)| x == y).count();
        let (line, col) = (self.line_of(self.cursor), self.cursor - self.line_start(self.line_of(self.cursor)));
        let middle: String = b[prefix..b.len() - suffix].iter().collect();
        self.replace_range(prefix, a.len() - suffix, &middle);
        let line = line.min(self.line_count().saturating_sub(1));
        let pos = (self.line_start(line) + col).min(self.line_end(line));
        self.set_cursor(pos);
        self.last_change = Change::None;
    }

    pub fn replace_range(&mut self, start: usize, end: usize, text: &str) {
        self.begin(Change::Other);
        self.replace(start, end.min(self.len()), text);
        self.cursor = start;
        self.anchor = None;
    }

    pub fn up(&mut self, select: bool) {
        self.vertical(-1, select);
    }

    pub fn down(&mut self, select: bool) {
        self.vertical(1, select);
    }

    pub fn page_up(&mut self, height: usize, select: bool) {
        self.scroll_line = self.back(self.scroll_line, height);
        self.vertical(-(height.max(1) as isize), select);
    }

    pub fn page_down(&mut self, height: usize, select: bool) {
        self.scroll_line = self.advance(self.scroll_line, height);
        self.vertical(height.max(1) as isize, select);
    }

    pub fn word_left(&mut self, select: bool) {
        self.want_col = None;
        let text = &self.file.text;
        let mut pos = self.cursor;
        while pos > 0 && text.char(pos - 1).is_whitespace() {
            pos -= 1;
        }
        if pos > 0 {
            let word = is_word(text.char(pos - 1));
            while pos > 0 && is_word(text.char(pos - 1)) == word && !text.char(pos - 1).is_whitespace() {
                pos -= 1;
            }
        }
        self.move_to(pos, select);
    }

    pub fn word_right(&mut self, select: bool) {
        self.want_col = None;
        let text = &self.file.text;
        let len = self.len();
        let mut pos = self.cursor;
        while pos < len && text.char(pos).is_whitespace() {
            pos += 1;
        }
        if pos < len {
            let word = is_word(text.char(pos));
            while pos < len && is_word(text.char(pos)) == word && !text.char(pos).is_whitespace() {
                pos += 1;
            }
        }
        self.move_to(pos, select);
    }

    /// Home goes to the first non-blank character, then to the start of the line.
    pub fn line_home(&mut self, select: bool) {
        self.want_col = None;
        let line = self.line_of(self.cursor);
        let start = self.line_start(line);
        let indent = self.line_text(line).chars().take_while(|c| c.is_whitespace()).count();
        let target = if self.cursor == start + indent { start } else { start + indent };
        self.move_to(target, select);
    }

    pub fn line_end_move(&mut self, select: bool) {
        self.want_col = None;
        let end = self.line_end(self.line_of(self.cursor));
        self.move_to(end, select);
    }

    pub fn top(&mut self, select: bool) {
        self.want_col = None;
        self.move_to(0, select);
    }

    pub fn bottom(&mut self, select: bool) {
        self.want_col = None;
        self.move_to(self.len(), select);
    }

    pub fn select_all(&mut self) {
        self.single_cursor();
        self.anchor = Some(0);
        self.cursor = self.len();
        self.last_change = Change::None;
    }

    pub fn select(&mut self, start: usize, end: usize) {
        self.single_cursor();
        self.anchor = Some(start);
        self.cursor = end;
        self.want_col = None;
        self.last_change = Change::None;
    }

    /// Puts the cursor somewhere, as a mouse click does.
    pub fn place(&mut self, pos: usize, select: bool) {
        self.single_cursor();
        self.want_col = None;
        self.move_to(pos, select);
    }

    pub fn go_to_line(&mut self, line: usize, col: usize) {
        let line = line.min(self.line_count() - 1);
        let pos = (self.line_start(line) + col).min(self.line_end(line));
        self.place(pos, false);
    }

    // ---- editing ---------------------------------------------------------------------

    fn begin(&mut self, change: Change) {
        // In a run over several cursors, the first cursor already recorded the undo step.
        if !self.in_batch && !self.grouping && (change == Change::Other || change != self.last_change) {
            self.file.checkpoint(self.cursor, self.anchor);
        }
        self.last_change = change;
        self.want_col = None;
        self.expansions.clear();
    }

    fn replace(&mut self, start: usize, end: usize, text: &str) {
        // Marks after the edit move with the text; ones inside it go to its start.
        if !self.marks.is_empty() {
            let added = text.chars().count() as isize - (end - start) as isize;
            for m in self.marks.values_mut() {
                if *m >= end {
                    *m = (*m as isize + added) as usize;
                } else if *m > start {
                    *m = start;
                }
            }
        }
        // :g's marked lines move too; one whose line is deleted is dropped.
        if !self.tracked.is_empty() {
            let added = text.chars().count() as isize - (end - start) as isize;
            let mut tracked = std::mem::take(&mut self.tracked);
            for m in tracked.iter_mut().filter(|m| **m != usize::MAX) {
                if *m >= end {
                    *m = (*m as isize + added) as usize;
                } else if *m >= start && end > start {
                    if text.is_empty() && (*m > start || end > self.line_end(self.line_of(*m))) {
                        *m = usize::MAX;
                    } else {
                        *m = start;
                    }
                }
            }
            self.tracked = tracked;
        }
        // Inlay hints after the edit move with the text; ones inside it go.
        if !self.inlay.is_empty() {
            let added = text.chars().count() as isize - (end - start) as isize;
            self.inlay.retain(|h| h.0 <= start || h.0 >= end);
            for h in self.inlay.iter_mut().filter(|h| h.0 >= end) {
                h.0 = (h.0 as isize + added) as usize;
            }
        }
        // Folds below move with the lines; an edit inside a fold opens it.
        if !self.folds.is_empty() {
            let first = self.line_of(start);
            let last = self.line_of(end.min(self.len()));
            let removed = last - first;
            let added = text.matches('\n').count();
            let delta = added as isize - removed as isize;
            // Whole lines put in before a fold's first line push it down.
            let before = |f: (usize, usize)| start == self.line_start(f.0) && end == start && text.ends_with('\n');
            let mut kept = Vec::new();
            for f in self.folds.clone() {
                if last < f.0 || before(f) {
                    kept.push(((f.0 as isize + delta) as usize, (f.1 as isize + delta) as usize));
                } else if first > f.1 {
                    kept.push(f);
                } else if first == f.0 && last == f.0 && delta == 0 {
                    // Typing on the shown first line keeps the fold.
                    kept.push(f);
                }
                // Anything touching the hidden lines opens the fold.
            }
            self.folds = kept;
        }
        if let Some(snippet) = self.snippet.as_mut() {
            snippet.edited(start, end, text.chars().count());
        }
        if end > start {
            self.file.text.remove(start..end);
        }
        if !text.is_empty() {
            self.file.text.insert(start, text);
        }
        self.file.changed();
    }

    fn delete_selection(&mut self) -> bool {
        match self.selection() {
            Some((a, b)) => {
                self.replace(a, b, "");
                self.cursor = a;
                self.anchor = None;
                true
            }
            None => {
                self.anchor = None;
                false
            }
        }
    }

    pub fn insert_char(&mut self, c: char) {
        let typing = c != '\n' && self.selection().is_none();
        self.begin(if typing { Change::Typing } else { Change::Other });
        self.delete_selection();
        let mut buf = [0; 4];
        self.replace(self.cursor, self.cursor, c.encode_utf8(&mut buf));
        self.cursor += 1;
        if c != '\n' {
            // Typing over a selection starts a run of typing: what follows undoes with it.
            self.last_change = Change::Typing;
        }
    }

    /// A typed character, with brackets and quotes closed: `(` adds `)`, a closer that is
    /// already next is stepped over, and an opener typed over a selection wraps it.
    pub fn type_char(&mut self, c: char) {
        let close = match c {
            '(' => Some(')'),
            '[' => Some(']'),
            '{' => Some('}'),
            '"' | '`' => Some(c),
            // Rust's ' starts lifetimes as often as chars.
            '\'' if self.file.language != Some(crate::syntax::Language::Rust) => Some(c),
            _ => None,
        };
        let quote = matches!(c, '"' | '`' | '\'');
        if let (Some(close), Some((a, b))) = (close, self.selection()) {
            self.begin(Change::Other);
            let mut buf = [0; 4];
            self.replace(b, b, close.encode_utf8(&mut buf));
            self.replace(a, a, c.encode_utf8(&mut buf));
            self.anchor = Some(a + 1);
            self.cursor = b + 1;
            return;
        }
        let next = (self.cursor < self.len()).then(|| self.file.text.char(self.cursor));
        let prev = (self.cursor > 0).then(|| self.file.text.char(self.cursor - 1));
        if self.selection().is_none() && next == Some(c) && (matches!(c, ')' | ']' | '}') || quote) {
            self.begin(Change::Typing);
            self.cursor += 1;
            self.last_change = Change::Typing;
            return;
        }
        if let Some(close) = close {
            let room = next.is_none_or(|n| n.is_whitespace() || matches!(n, ')' | ']' | '}' | ',' | ';' | '.' | ':'));
            let after_word = prev.is_some_and(|p| p.is_alphanumeric() || p == '_' || p == c);
            if room && !(quote && after_word) {
                self.insert_char(c);
                let mut buf = [0; 4];
                self.replace(self.cursor, self.cursor, close.encode_utf8(&mut buf));
                return;
            }
        }
        self.insert_char(c);
    }

    pub fn insert_text(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n");
        self.begin(Change::Other);
        self.delete_selection();
        self.replace(self.cursor, self.cursor, &text);
        self.cursor += text.chars().count();
    }

    /// Enter: a new line indented like this one, one level deeper after an opening bracket.
    pub fn newline(&mut self) {
        self.begin(Change::Other);
        self.delete_selection();
        let line = self.line_of(self.cursor);
        let start = self.line_start(line);
        let before: String = self.file.text.slice(start..self.cursor).to_string();
        let mut indent: String = before.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let opens = before.trim_end().chars().last().is_some_and(|c| matches!(c, '{' | '(' | '[' | ':'));
        let next = (self.cursor < self.len()).then(|| self.file.text.char(self.cursor));
        let closes = matches!(next, Some('}' | ')' | ']'));
        // Drop spaces the cursor sits in front of, so the new line starts at its indent.
        let mut end = self.cursor;
        while end < self.line_end(line) && matches!(self.file.text.char(end), ' ' | '\t') {
            end += 1;
        }
        let mut text = format!("\n{indent}");
        if opens {
            indent.push_str(&self.file.indent.unit());
            text = format!("\n{indent}");
            if closes {
                // Between brackets: the closing one goes on its own line below.
                let outer: String = before.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
                let cursor = self.cursor + text.chars().count();
                text.push_str(&format!("\n{outer}"));
                self.replace(self.cursor, end, &text);
                self.cursor = cursor;
                return;
            }
        }
        self.replace(self.cursor, end, &text);
        self.cursor += text.chars().count();
    }

    /// Tab: indents the selected lines, or inserts one indent at the cursor.
    pub fn indent(&mut self) {
        if let Some((a, b)) = self.selection()
            && self.line_of(a) != self.line_of(b)
        {
            let unit = self.file.indent.unit();
            self.edit_lines(|line| if line.trim().is_empty() { line.to_string() } else { format!("{unit}{line}") });
            return;
        }
        self.begin(Change::Other);
        self.delete_selection();
        let text = match self.file.indent {
            Indent::Tabs => "\t".to_string(),
            Indent::Spaces(n) => " ".repeat(n - self.screen_col(self.cursor) % n),
        };
        self.replace(self.cursor, self.cursor, &text);
        self.cursor += text.chars().count();
    }

    /// Shift+Tab: removes one indent from the selected lines.
    pub fn outdent(&mut self) {
        let width = self.file.indent.width();
        self.edit_lines(|line| {
            let strip = if line.starts_with('\t') {
                1
            } else {
                line.chars().take(width).take_while(|c| *c == ' ').count()
            };
            line[strip..].to_string()
        });
    }

    /// Rewrites each selected line with `f`, keeping the cursor and selection on their lines.
    /// Applies a language server's edits as one undo step. The cursor stays on its text.
    pub fn apply_lsp_edits(&mut self, edits: &[crate::lsp::TextEdit], utf8: bool) {
        if edits.is_empty() {
            return;
        }
        self.single_cursor();
        self.begin(Change::Other);
        let applied = crate::lsp::apply_edits(&mut self.file.text, edits, utf8);
        self.file.changed();
        self.cursor = crate::lsp::shift_position(self.cursor, &applied).min(self.len());
        self.anchor = None;
    }

    /// Indents (`right`) or outdents the lines `first..=last`, whatever is selected.
    pub fn shift_lines(&mut self, first: usize, last: usize, right: bool) {
        self.anchor = Some(self.line_start(first));
        self.cursor = self.line_end(last);
        if right {
            let unit = self.file.indent.unit();
            self.edit_lines(|line| if line.trim().is_empty() { line.to_string() } else { format!("{unit}{line}") });
        } else {
            self.outdent();
        }
        self.anchor = None;
    }

    fn edit_lines(&mut self, f: impl Fn(&str) -> String) {
        self.begin(Change::Other);
        let (first, last) = self.selected_lines();
        let (cl, cc) = self.line_col(self.cursor);
        let anchor = self.anchor.map(|a| self.line_col(a));
        let old: Vec<String> = (first..=last).map(|l| self.line_text(l)).collect();
        let new: Vec<String> = old.iter().map(|l| f(l)).collect();
        let start = self.line_start(first);
        let end = self.line_end(last);
        self.replace(start, end, &new.join("\n"));
        let shift = |(line, col): (usize, usize)| -> usize {
            if line < first || line > last {
                return self.line_start(line) + col;
            }
            let i = line - first;
            let delta = new[i].chars().count() as isize - old[i].chars().count() as isize;
            let col = if col == 0 && delta > 0 { 0 } else { (col as isize + delta).max(0) as usize };
            (self.line_start(line) + col).min(self.line_end(line))
        };
        let cursor = shift((cl, cc));
        let anchor = anchor.map(shift);
        self.cursor = cursor;
        self.anchor = anchor;
    }

    pub fn backspace(&mut self) {
        if self.selection().is_some() {
            self.begin(Change::Other);
            self.delete_selection();
            return;
        }
        if self.cursor == 0 {
            return;
        }
        // Inside an empty pair, both go.
        if self.cursor < self.len() {
            let pair = (self.file.text.char(self.cursor - 1), self.file.text.char(self.cursor));
            if matches!(pair, ('(', ')') | ('[', ']') | ('{', '}') | ('"', '"') | ('`', '`') | ('\'', '\'')) {
                self.begin(Change::Deleting);
                self.replace(self.cursor - 1, self.cursor + 1, "");
                self.cursor -= 1;
                return;
            }
        }
        self.begin(Change::Deleting);
        let line = self.line_of(self.cursor);
        let start = self.line_start(line);
        let before = self.file.text.slice(start..self.cursor).to_string();
        let mut from = self.prev_boundary(self.cursor);
        if let Indent::Spaces(n) = self.file.indent
            && !before.is_empty()
            && before.chars().all(|c| c == ' ')
        {
            // In leading spaces, delete back to the previous indent stop.
            let col = before.chars().count();
            from = self.cursor - (col - (col - 1) / n * n);
        } else if before.is_empty() && from > 0 && self.file.text.char(from) == '\n' && self.file.text.char(from - 1) == '\r'
        {
            from -= 1;
        }
        self.replace(from, self.cursor, "");
        self.cursor = from;
    }

    pub fn delete_forward(&mut self) {
        if self.selection().is_some() {
            self.begin(Change::Other);
            self.delete_selection();
            return;
        }
        if self.cursor >= self.len() {
            return;
        }
        self.begin(Change::Deleting);
        let mut to = self.next_boundary(self.cursor);
        if self.file.text.char(self.cursor) == '\r' && to < self.len() && self.file.text.char(to) == '\n' {
            to += 1;
        }
        self.replace(self.cursor, to, "");
    }

    pub fn delete_word_left(&mut self) {
        if self.selection().is_none() {
            self.word_left(true);
        }
        self.begin(Change::Other);
        self.delete_selection();
    }

    pub fn delete_to_line_start(&mut self) {
        if self.selection().is_none() {
            let start = self.line_start(self.line_of(self.cursor));
            if start == self.cursor {
                self.backspace();
                return;
            }
            self.anchor = Some(start);
        }
        self.begin(Change::Other);
        self.delete_selection();
    }

    /// Moves the selected lines up or down by one line.
    pub fn move_lines(&mut self, up: bool) {
        let (first, last) = self.selected_lines();
        if (up && first == 0) || (!up && last + 1 >= self.line_count()) {
            return;
        }
        self.begin(Change::Other);
        let (a, b) = if up { (first - 1, last) } else { (first, last + 1) };
        let mut lines: Vec<String> = (a..=b).map(|l| self.line_text(l)).collect();
        let moved_by = if up {
            let above = lines.remove(0);
            let n = above.chars().count() + 1;
            lines.push(above);
            -(n as isize)
        } else {
            let below = lines.pop().unwrap_or_default();
            let n = below.chars().count() + 1;
            lines.insert(0, below);
            n as isize
        };
        let start = self.line_start(a);
        let end = self.line_end(b);
        self.replace(start, end, &lines.join("\n"));
        self.cursor = (self.cursor as isize + moved_by) as usize;
        self.anchor = self.anchor.map(|x| (x as isize + moved_by) as usize);
    }

    /// Copies the selected lines below themselves.
    pub fn duplicate_lines(&mut self) {
        self.begin(Change::Other);
        let (first, last) = self.selected_lines();
        let block = self.file.text.slice(self.line_start(first)..self.line_end(last)).to_string();
        let end = self.line_end(last);
        let shift = block.chars().count() + 1;
        self.replace(end, end, &format!("\n{block}"));
        self.cursor += shift;
        self.anchor = self.anchor.map(|x| x + shift);
    }

    pub fn delete_lines(&mut self) {
        self.begin(Change::Other);
        let (first, last) = self.selected_lines();
        let start = self.line_start(first);
        let (from, to) = if last + 1 < self.line_count() {
            (start, self.line_start(last + 1))
        } else if first > 0 {
            (self.line_end(first - 1), self.len())
        } else {
            (start, self.len())
        };
        self.replace(from, to, "");
        self.anchor = None;
        self.cursor = self.line_start(self.line_of(from.min(self.len())));
    }

    /// Comments the selected lines out, or back in when all of them are comments.
    pub fn toggle_comment(&mut self) -> bool {
        let Some(prefix) = self.file.language.and_then(|l| l.line_comment()) else {
            return false;
        };
        let (first, last) = self.selected_lines();
        let lines: Vec<String> = (first..=last).map(|l| self.line_text(l)).collect();
        let filled: Vec<&String> = lines.iter().filter(|l| !l.trim().is_empty()).collect();
        let all = !filled.is_empty() && filled.iter().all(|l| l.trim_start().starts_with(prefix));
        let indent =
            filled.iter().map(|l| l.chars().take_while(|c| c.is_whitespace()).count()).min().unwrap_or(0);
        self.edit_lines(|line| {
            if line.trim().is_empty() {
                return line.to_string();
            }
            if all {
                let at = line.len() - line.trim_start().len();
                let rest = &line[at + prefix.len()..];
                let rest = rest.strip_prefix(' ').unwrap_or(rest);
                format!("{}{rest}", &line[..at])
            } else {
                let at: usize = line.chars().take(indent).map(char::len_utf8).sum();
                format!("{}{prefix} {}", &line[..at], &line[at..])
            }
        });
        true
    }

    /// The text for Copy: the selection, or the whole line (with `true`) when nothing is
    /// selected.
    pub fn copy_text(&self) -> (String, bool) {
        if !self.extra.is_empty() {
            // Several cursors: every selection, in file order, one per line.
            let parts: Vec<String> =
                self.selections().iter().map(|(a, b)| self.file.text.slice(*a..*b).to_string()).collect();
            if !parts.is_empty() {
                return (parts.join("\n"), false);
            }
        }
        match self.selected_text() {
            Some(text) => (text, false),
            None => {
                let line = self.line_of(self.cursor);
                (format!("{}\n", self.line_text(line)), true)
            }
        }
    }

    pub fn cut(&mut self) -> (String, bool) {
        let copied = self.copy_text();
        if !self.extra.is_empty() {
            self.each(|e| {
                if e.selection().is_some() {
                    e.begin(Change::Other);
                    e.delete_selection();
                }
            });
        } else if copied.1 {
            self.delete_lines();
        } else {
            self.begin(Change::Other);
            self.delete_selection();
        }
        copied
    }

    /// Pastes text; a whole line copied without a selection goes above the cursor's line.
    /// The clipboard's text split one part per cursor, when there are several cursors and
    /// as many lines as cursors (what copying several selections gives): None otherwise.
    pub fn parts_for_cursors(&self, text: &str) -> Option<Vec<String>> {
        if self.extra.is_empty() {
            return None;
        }
        let text = text.replace("\r\n", "\n");
        let parts: Vec<String> = text.strip_suffix('\n').unwrap_or(&text).split('\n').map(String::from).collect();
        (parts.len() == self.extra.len() + 1).then_some(parts)
    }

    /// Paste at every cursor: each cursor gets its own line when the text has one line per
    /// cursor, else every cursor gets all of it.
    pub fn paste_each(&mut self, text: &str, whole_line: bool) {
        match self.parts_for_cursors(text) {
            Some(parts) => self.each_indexed(|e, i| {
                let part = if whole_line { format!("{}\n", parts[i]) } else { parts[i].clone() };
                e.paste(&part, whole_line);
            }),
            None => self.each(|e| e.paste(text, whole_line)),
        }
    }

    pub fn paste(&mut self, text: &str, whole_line: bool) {
        if whole_line && self.selection().is_none() {
            self.begin(Change::Other);
            let start = self.line_start(self.line_of(self.cursor));
            let text = text.replace("\r\n", "\n");
            self.replace(start, start, &text);
            self.cursor += text.chars().count();
            return;
        }
        self.insert_text(text);
    }

    pub fn undo(&mut self) -> bool {
        self.single_cursor();
        self.folds.clear();
        // Inlay hints belong to the text before; the server sends new ones for this text.
        self.inlay.clear();
        let Some(s) = self.file.undo(self.cursor, self.anchor) else { return false };
        self.cursor = s.cursor.min(self.len());
        self.anchor = s.anchor.map(|a| a.min(self.len()));
        self.last_change = Change::None;
        true
    }

    /// Puts the text in another state of the undo tree.
    pub fn go_to_state(&mut self, to: usize) -> bool {
        self.single_cursor();
        self.folds.clear();
        self.inlay.clear();
        let Some(s) = self.file.go_to_state(to, self.cursor, self.anchor) else { return false };
        self.cursor = s.cursor.min(self.len());
        self.anchor = s.anchor.map(|a| a.min(self.len()));
        self.last_change = Change::None;
        true
    }

    pub fn redo(&mut self) -> bool {
        self.single_cursor();
        self.folds.clear();
        self.inlay.clear();
        let Some(s) = self.file.redo(self.cursor, self.anchor) else { return false };
        self.cursor = s.cursor.min(self.len());
        self.anchor = s.anchor.map(|a| a.min(self.len()));
        self.last_change = Change::None;
        true
    }

    // ---- find ------------------------------------------------------------------------

    /// Every match of `query` as character ranges. Lowercase queries ignore case.
    pub fn find_all(&self, query: &str) -> Vec<(usize, usize)> {
        self.find_all_with(query, !query.chars().any(char::is_uppercase))
    }

    /// Every match of `query` as character ranges.
    pub fn find_all_with(&self, query: &str, ignore_case: bool) -> Vec<(usize, usize)> {
        if query.is_empty() {
            return Vec::new();
        }
        let text = self.file.text.to_string();
        let (hay, needle) = if ignore_case {
            (text.to_lowercase(), query.to_lowercase())
        } else {
            (text.clone(), query.to_string())
        };
        // Lowercasing can change byte lengths; fall back to an exact search when it does.
        let (hay, needle) = if hay.len() == text.len() { (hay, needle) } else { (text.clone(), query.to_string()) };
        let qlen = needle.chars().count();
        let mut out = Vec::new();
        let mut from = 0;
        while let Some(i) = hay[from..].find(&needle) {
            let byte = from + i;
            let start = self.file.text.byte_to_char(byte);
            out.push((start, start + qlen));
            from = byte + needle.len().max(1);
            if out.len() >= 10_000 {
                break;
            }
        }
        out
    }

    // ---- view ------------------------------------------------------------------------

    /// Scrolls so the cursor is inside a view of `height` lines and `width` columns.
    pub fn reveal_cursor(&mut self, height: usize, width: usize) {
        let line = self.line_of(self.cursor);
        // A cursor inside a fold (search, Go to) opens it.
        self.reveal_line(line);
        let margin = if height > 10 { 3 } else { 0 };
        if let Some(w) = self.wrap_width.filter(|w| *w > 0) {
            // Wrapped: count screen rows; nothing scrolls sideways.
            self.scroll_col = 0;
            let top = self.view_lines(1).first().copied().unwrap_or(0);
            if line < top {
                self.scroll_line = self.back(line, margin);
                return;
            }
            // Screen rows from the top line down to the cursor's row.
            let rows_to = |e: &Editor, top: usize| {
                let mut rows = 0;
                let mut l = top;
                while l < line {
                    rows += e.rows_of(l);
                    let next = e.advance(l, 1);
                    if next == l {
                        break;
                    }
                    l = next;
                }
                rows + e.screen_col(e.cursor) / w
            };
            let mut top = top;
            if rows_to(self, top) < margin && top > 0 {
                top = self.back(line, margin);
            }
            while top < line && rows_to(self, top) + margin + 1 > height {
                top = self.advance(top, 1);
            }
            self.scroll_line = top;
            return;
        }
        let top = self.view_lines(1).first().copied().unwrap_or(0);
        // The cursor's row in the view, counting only shown lines.
        let row = if line <= top { 0 } else { 1 + self.visible_between(top, line) };
        if line < top || row < margin {
            self.scroll_line = self.back(line, margin);
        } else if row + margin + 1 > height {
            self.scroll_line = self.back(line, height.saturating_sub(margin + 1));
        }
        let col = self.screen_col(self.cursor);
        // Unscrolled, the line is drawn with its inlay hints, which push the cursor right.
        if col + self.hint_shift(self.cursor) < width {
            // The cursor fits without scrolling sideways, so don't.
            self.scroll_col = 0;
        } else if col < self.scroll_col {
            self.scroll_col = col.saturating_sub(8);
        } else if width > 0 && (self.scroll_col == 0 || col + 1 > self.scroll_col + width) {
            // Scrolled even one column, the line is drawn without hints, so the text alone counts.
            self.scroll_col = (col + 1 + 8 - width.min(col + 9)).max(1);
        }
    }

    /// Scrolls `cols` columns sideways in a view of `height` lines and about `width` columns,
    /// no further than shows the end of the longest line in view. Wrapped text has nothing
    /// to the side.
    pub fn scroll_sideways(&mut self, cols: isize, height: usize, width: usize) {
        if self.wrap_width.is_some() {
            return;
        }
        let longest = self.view_lines(height).into_iter().map(|l| self.screen_col(self.line_end(l))).max().unwrap_or(0);
        let max = (longest + 1).saturating_sub(width / 2);
        let moved = self.scroll_col.saturating_add_signed(cols);
        // To the right it stops at `max`, or where it already was when further.
        self.scroll_col = if cols > 0 { moved.min(max.max(self.scroll_col)) } else { moved };
    }

    pub fn scroll_by(&mut self, lines: isize) {
        self.scroll_line = if lines < 0 {
            self.back(self.scroll_line, lines.unsigned_abs())
        } else {
            self.advance(self.scroll_line, lines as usize)
        };
    }
}

/// Screen columns `s` takes.
pub fn text_width(s: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolls_sideways_up_to_the_longest_line_in_view() {
        let mut e = editor(&format!("short\n{}\n", "x".repeat(100)));
        e.scroll_sideways(40, 10, 40);
        assert_eq!(e.scroll_col, 40);
        // It stops where the longest line's end is half the view in: 101 - 20.
        e.scroll_sideways(400, 10, 40);
        assert_eq!(e.scroll_col, 81);
        e.scroll_sideways(-100, 10, 40);
        assert_eq!(e.scroll_col, 0);
        // Wrapped text has nothing to the side.
        e.wrap_width = Some(40);
        e.scroll_sideways(10, 10, 40);
        assert_eq!(e.scroll_col, 0);
    }

    #[test]
    fn brackets_and_quotes_close() {
        let typed = |text: &str, at: usize, keys: &str| {
            let mut e = editor(text);
            e.set_cursor(at);
            for c in keys.chars() {
                if c == '<' {
                    e.backspace();
                } else {
                    e.type_char(c);
                }
            }
            (e.file.text.to_string(), e.cursor)
        };
        // ( adds ), and typing ) steps over it.
        assert_eq!(typed("f", 1, "(x)"), ("f(x)".into(), 4));
        // Before a word, no closer.
        assert_eq!(typed("abc", 0, "("), ("(abc".into(), 1));
        // Backspace in an empty pair takes both.
        assert_eq!(typed("", 0, "[<"), ("".into(), 0));
        // Quotes pair, but not after a letter; Rust's ' never pairs.
        assert_eq!(typed("", 0, "\"hi\""), ("\"hi\"".into(), 4));
        assert_eq!(typed("don", 3, "\""), ("don\"".into(), 4));
        assert_eq!(typed("&", 1, "'a"), ("&'a".into(), 3));
        // An opener over a selection wraps it.
        let mut e = editor("one two");
        e.select(4, 7);
        e.type_char('(');
        assert_eq!(e.file.text.to_string(), "one (two)");
        assert_eq!(e.selection(), Some((5, 8)));
        // One undo step for the pair.
        let mut e = editor("");
        e.type_char('{');
        e.undo();
        assert_eq!(e.file.text.to_string(), "");
    }

    #[test]
    fn emoji_are_one_unit() {
        let line = "a❤️👍🏽👨‍👩‍👧🇮🇩b";
        let widths: Vec<usize> = clusters(line).iter().map(|c| c.2).collect();
        assert_eq!(widths, [1, 2, 2, 2, 2, 1]);
        let mut e = editor(line);
        e.set_cursor(line.chars().count());
        e.left(false);
        e.left(false);
        assert_eq!(e.screen_col(e.cursor), 7);
        e.backspace();
        assert_eq!(e.file.text.to_string(), "a❤️👍🏽🇮🇩b");
        assert_eq!(e.screen_col(e.cursor), 5);
    }
    use crate::syntax::Language;
    use ropey::Rope;

    fn editor(text: &str) -> Editor {
        let mut file = File::untitled();
        file.text = Rope::from_str(text);
        file.language = Some(Language::Rust);
        file.indent = Indent::Spaces(4);
        Editor::new(file)
    }

    fn text(e: &Editor) -> String {
        e.file.text.to_string()
    }

    #[test]
    fn typing_undoes_as_one_step() {
        let mut e = editor("");
        for c in "hello".chars() {
            e.insert_char(c);
        }
        assert_eq!(text(&e), "hello");
        e.undo();
        assert_eq!(text(&e), "");
        e.redo();
        assert_eq!(text(&e), "hello");
    }

    #[test]
    fn newline_keeps_indent_and_opens_blocks() {
        let mut e = editor("    fn a() {}");
        e.cursor = 12; // between { and }
        e.newline();
        assert_eq!(text(&e), "    fn a() {\n        \n    }");
        assert_eq!(e.line_col(e.cursor), (1, 8));
    }

    #[test]
    fn backspace_removes_one_indent_level() {
        let mut e = editor("        x");
        e.cursor = 8;
        e.backspace();
        assert_eq!(text(&e), "    x");
    }

    #[test]
    fn move_line_up_and_down() {
        let mut e = editor("a\nb\nc");
        e.cursor = 2; // on b
        e.move_lines(true);
        assert_eq!(text(&e), "b\na\nc");
        assert_eq!(e.cursor, 0);
        e.move_lines(false);
        e.move_lines(false);
        assert_eq!(text(&e), "a\nc\nb");
        assert_eq!(e.line_col(e.cursor), (2, 0));
    }

    #[test]
    fn toggle_comment_both_ways() {
        let mut e = editor("    a\n    b\n");
        e.select(0, 9);
        e.toggle_comment();
        assert_eq!(text(&e), "    // a\n    // b\n");
        e.toggle_comment();
        assert_eq!(text(&e), "    a\n    b\n");
    }

    #[test]
    fn copy_and_paste_whole_line() {
        let mut e = editor("one\ntwo\n");
        e.cursor = 5;
        let (copied, whole) = e.copy_text();
        assert_eq!((copied.as_str(), whole), ("two\n", true));
        e.paste(&copied, whole);
        assert_eq!(text(&e), "one\ntwo\ntwo\n");
    }

    #[test]
    fn cut_line_without_selection() {
        let mut e = editor("one\ntwo\nthree");
        e.cursor = 5;
        e.cut();
        assert_eq!(text(&e), "one\nthree");
    }

    #[test]
    fn indent_and_outdent_selection() {
        let mut e = editor("a\nb");
        e.select(0, 3);
        e.indent();
        assert_eq!(text(&e), "    a\n    b");
        e.outdent();
        assert_eq!(text(&e), "a\nb");
    }

    #[test]
    fn find_ignores_case_for_lowercase_queries() {
        let e = editor("Foo foo FOO");
        assert_eq!(e.find_all("foo").len(), 3);
        assert_eq!(e.find_all("Foo").len(), 1);
    }

    #[test]
    fn word_movement() {
        let mut e = editor("let foo_bar = 1;");
        e.word_right(false);
        assert_eq!(e.cursor, 3);
        e.word_right(false);
        assert_eq!(e.cursor, 11);
        e.word_left(false);
        assert_eq!(e.cursor, 4);
    }

    #[test]
    fn add_next_match_then_type_everywhere_and_undo_once() {
        let mut e = editor("let foo = foo + foo;");
        e.cursor = 5; // inside the first foo
        assert!(e.add_next_match()); // selects the word
        assert!(e.add_next_match());
        assert!(e.add_next_match());
        assert!(!e.add_next_match()); // all three taken
        assert_eq!(e.selections().len(), 3);
        for c in "bar".chars() {
            e.each(|e| e.insert_char(c));
        }
        assert_eq!(text(&e), "let bar = bar + bar;");
        e.undo();
        assert_eq!(text(&e), "let foo = foo + foo;");
    }

    #[test]
    fn cursors_above_and_below_backspace_together() {
        let mut e = editor("ab\ncd\nef");
        e.cursor = 2; // end of "ab"
        e.add_cursor_vertical(false);
        e.add_cursor_vertical(false);
        assert_eq!(e.extra.len(), 2);
        e.each(|e| e.backspace());
        assert_eq!(text(&e), "a\nc\ne");
        e.single_cursor();
        assert!(e.extra.is_empty());
    }

    #[test]
    fn cursors_that_meet_become_one() {
        let mut e = editor("ab");
        e.cursor = 1;
        e.extra.push(Cursor { cursor: 2, anchor: None, want_col: None });
        e.each(|e| e.line_end_move(false));
        assert!(e.extra.is_empty());
        assert_eq!(e.cursor, 2);
    }

    #[test]
    fn copy_with_several_cursors_joins_selections() {
        let mut e = editor("a1 a2");
        e.select(0, 2);
        e.extra.push(Cursor { cursor: 5, anchor: Some(3), want_col: None });
        assert_eq!(e.copy_text(), ("a1\na2".to_string(), false));
    }

    #[test]
    fn expand_selection_grows_by_syntax_and_shrinks_back() {
        let mut e = editor("fn main() {\n    let x = foo(1, 2);\n}\n");
        e.cursor = 25; // inside "foo"
        e.expand_selection();
        assert_eq!(e.selected_text().unwrap(), "foo");
        e.expand_selection();
        assert_eq!(e.selected_text().unwrap(), "foo(1, 2)");
        e.expand_selection();
        assert_eq!(e.selected_text().unwrap(), "let x = foo(1, 2);");
        e.shrink_selection();
        assert_eq!(e.selected_text().unwrap(), "foo(1, 2)");
        e.shrink_selection();
        e.shrink_selection();
        assert_eq!(e.selection(), None);
    }

    #[test]
    fn expand_selection_without_grammar() {
        let mut e = editor("hello world\nnext");
        e.file.language = None;
        e.cursor = 2;
        e.expand_selection();
        assert_eq!(e.selected_text().unwrap(), "hello");
        e.expand_selection();
        assert_eq!(e.selected_text().unwrap(), "hello world");
        e.expand_selection();
        assert_eq!(e.selected_text().unwrap(), "hello world\nnext");
    }

    #[test]
    fn up_down_keep_column_across_tabs() {
        let mut e = editor("\tab\nabcdef");
        e.cursor = 2; // after "\ta", screen column 5
        e.down(false);
        assert_eq!(e.cursor, 4 + 5);
    }
}
