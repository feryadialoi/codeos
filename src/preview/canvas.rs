//! A grid of terminal cells that diagrams draw on. Lines are kept as the directions they
//! leave each cell in (up, right, down, left), so two lines that meet or cross become the
//! right box character (├ ┬ ┼ ...) whatever order they were drawn in. Text and arrow heads are
//! fixed characters that lines pass under.

use ratatui::style::Style;
use ratatui::text::{Line, Span};

pub const UP: u8 = 1;
pub const RIGHT: u8 = 2;
pub const DOWN: u8 = 4;
pub const LEFT: u8 = 8;

/// How a line is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Stroke {
    #[default]
    Light,
    Heavy,
    Double,
    /// ╌ and ┆, with light corners.
    Dashed,
}

#[derive(Clone, Copy)]
struct Cell {
    ch: char,
    style: Style,
    /// Directions lines leave this cell in, when it holds no fixed character.
    mask: u8,
    stroke: Stroke,
    round: bool,
    /// Text or an arrow head: lines drawn later keep away.
    fixed: bool,
    /// The right half of a wide character drawn in the cell before.
    tail: bool,
}

impl Default for Cell {
    fn default() -> Cell {
        Cell { ch: ' ', style: Style::default(), mask: 0, stroke: Stroke::Light, round: false, fixed: false, tail: false }
    }
}

#[derive(Default)]
pub struct Canvas {
    rows: Vec<Vec<Cell>>,
}

/// Screen columns `s` takes.
pub fn width(s: &str) -> usize {
    crate::editor::text_width(s)
}

/// Screen columns the spans take.
pub fn spans_width(spans: &[Span]) -> usize {
    spans.iter().map(|s| width(&s.content)).sum()
}

impl Canvas {
    pub fn new() -> Canvas {
        Canvas::default()
    }

    pub fn height(&self) -> usize {
        self.rows.len()
    }

    /// The columns used: the last cell that is not empty, plus one.
    pub fn width(&self) -> usize {
        self.rows.iter().map(|r| r.iter().rposition(|c| c.ch != ' ' || c.mask != 0).map_or(0, |p| p + 1)).max().unwrap_or(0)
    }

    fn cell(&mut self, x: usize, y: usize) -> &mut Cell {
        if self.rows.len() <= y {
            self.rows.resize_with(y + 1, Vec::new);
        }
        let row = &mut self.rows[y];
        if row.len() <= x {
            row.resize(x + 1, Cell::default());
        }
        &mut row[x]
    }

    /// Whether the cell holds text or a line.
    pub fn used(&self, x: usize, y: usize) -> bool {
        self.rows.get(y).and_then(|r| r.get(x)).is_some_and(|c| c.fixed || c.mask != 0 || c.tail)
    }

    /// A fixed character: text or an arrow head.
    pub fn set(&mut self, x: usize, y: usize, ch: char, style: Style) {
        let w = width(ch.encode_utf8(&mut [0; 4])).max(1);
        let c = self.cell(x, y);
        *c = Cell { ch, style, fixed: true, ..Cell::default() };
        if w == 2 {
            *self.cell(x + 1, y) = Cell { ch: ' ', style, fixed: true, tail: true, ..Cell::default() };
        }
    }

    /// Text from (x, y); returns the column after it.
    pub fn text(&mut self, x: usize, y: usize, s: &str, style: Style) -> usize {
        let mut at = x;
        for ch in s.chars() {
            let w = width(ch.encode_utf8(&mut [0; 4]));
            if w == 0 {
                continue;
            }
            self.set(at, y, ch, style);
            at += w;
        }
        at
    }

    /// Styled spans from (x, y); returns the column after them.
    pub fn spans(&mut self, x: usize, y: usize, spans: &[Span], base: Style) -> usize {
        let mut at = x;
        for s in spans {
            at = self.text(at, y, &s.content, base.patch(s.style));
        }
        at
    }

    /// A colored area with nothing in it yet, so no line is drawn there later (a box's inside).
    pub fn clear(&mut self, x: usize, y: usize, w: usize, h: usize) {
        for yy in y..y + h {
            for xx in x..x + w {
                *self.cell(xx, yy) = Cell { fixed: true, ..Cell::default() };
            }
        }
    }

    fn join(&mut self, x: usize, y: usize, bits: u8, stroke: Stroke, round: bool, style: Style) {
        let c = self.cell(x, y);
        if c.fixed {
            return;
        }
        if c.mask == 0 {
            c.stroke = stroke;
            c.round = round;
            c.style = style;
        } else if stroke != Stroke::Dashed && c.stroke == Stroke::Dashed {
            // A solid line wins over a dashed one where they meet.
            c.stroke = stroke;
        }
        c.mask |= bits;
    }

    /// A straight line from (x0, y0) to (x1, y1); one of the two must be the same.
    pub fn line(&mut self, (x0, y0): (usize, usize), (x1, y1): (usize, usize), stroke: Stroke, round: bool, style: Style) {
        if y0 == y1 {
            let (a, b) = (x0.min(x1), x0.max(x1));
            for x in a..=b {
                let bits = if x > a { LEFT } else { 0 } | if x < b { RIGHT } else { 0 };
                self.join(x, y0, bits, stroke, round, style);
            }
        } else if x0 == x1 {
            let (a, b) = (y0.min(y1), y0.max(y1));
            for y in a..=b {
                let bits = if y > a { UP } else { 0 } | if y < b { DOWN } else { 0 };
                self.join(x0, y, bits, stroke, round, style);
            }
        }
    }

    /// Straight lines through the points in turn; bends get round corners when `round`.
    pub fn path(&mut self, points: &[(usize, usize)], stroke: Stroke, round: bool, style: Style) {
        for w in points.windows(2) {
            self.line(w[0], w[1], stroke, round, style);
        }
    }

    /// A box with its corners at (x, y) and (x + w - 1, y + h - 1).
    pub fn rect(&mut self, x: usize, y: usize, w: usize, h: usize, stroke: Stroke, round: bool, style: Style) {
        if w < 2 || h < 2 {
            return;
        }
        let (r, b) = (x + w - 1, y + h - 1);
        self.path(&[(x, y), (r, y), (r, b), (x, b), (x, y)], stroke, round, style);
    }

    /// The lines of the canvas, trailing spaces removed.
    pub fn lines(&self) -> Vec<Line<'static>> {
        self.rows
            .iter()
            .map(|row| {
                let end = row.iter().rposition(|c| c.ch != ' ' || c.mask != 0).map_or(0, |p| p + 1);
                let mut spans: Vec<Span<'static>> = Vec::new();
                let mut run = String::new();
                let mut style = Style::default();
                for c in &row[..end] {
                    if c.tail {
                        continue;
                    }
                    let ch = if c.mask != 0 && !c.fixed { glyph(c.mask, c.stroke, c.round) } else { c.ch };
                    if c.style != style && !run.is_empty() {
                        spans.push(Span::styled(std::mem::take(&mut run), style));
                    }
                    style = c.style;
                    run.push(ch);
                }
                if !run.is_empty() {
                    spans.push(Span::styled(run, style));
                }
                Line::from(spans)
            })
            .collect()
    }

    /// The text alone, one string per row: for tests.
    #[cfg(test)]
    pub fn plain(&self) -> Vec<String> {
        self.lines().iter().map(|l| l.to_string()).collect()
    }
}

/// The box character for lines leaving a cell in the directions of `mask`.
fn glyph(mask: u8, stroke: Stroke, round: bool) -> char {
    // A line end alone is drawn as the whole line through it.
    let mask = match mask {
        UP | DOWN => UP | DOWN,
        LEFT | RIGHT => LEFT | RIGHT,
        m => m,
    };
    let set: [char; 11] = match stroke {
        //    │    ─    ┌    ┐    └    ┘    ├    ┤    ┬    ┴    ┼
        Stroke::Light => ['│', '─', '┌', '┐', '└', '┘', '├', '┤', '┬', '┴', '┼'],
        Stroke::Heavy => ['┃', '━', '┏', '┓', '┗', '┛', '┣', '┫', '┳', '┻', '╋'],
        Stroke::Double => ['║', '═', '╔', '╗', '╚', '╝', '╠', '╣', '╦', '╩', '╬'],
        Stroke::Dashed => ['┆', '╌', '┌', '┐', '└', '┘', '├', '┤', '┬', '┴', '┼'],
    };
    let rounded = round && matches!(stroke, Stroke::Light | Stroke::Dashed);
    match mask {
        m if m == UP | DOWN => set[0],
        m if m == LEFT | RIGHT => set[1],
        m if m == RIGHT | DOWN => if rounded { '╭' } else { set[2] },
        m if m == LEFT | DOWN => if rounded { '╮' } else { set[3] },
        m if m == UP | RIGHT => if rounded { '╰' } else { set[4] },
        m if m == UP | LEFT => if rounded { '╯' } else { set[5] },
        m if m == UP | DOWN | RIGHT => set[6],
        m if m == UP | DOWN | LEFT => set[7],
        m if m == LEFT | RIGHT | DOWN => set[8],
        m if m == LEFT | RIGHT | UP => set[9],
        _ => set[10],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_that_meet_join_into_one_character() {
        let mut c = Canvas::new();
        c.rect(0, 0, 5, 3, Stroke::Light, false, Style::default());
        c.line((2, 2), (2, 4), Stroke::Light, false, Style::default());
        c.text(1, 1, "abc", Style::default());
        assert_eq!(c.plain(), ["┌───┐", "│abc│", "└─┬─┘", "  │", "  │"]);
    }

    #[test]
    fn round_corners_and_crossings() {
        let mut c = Canvas::new();
        c.path(&[(0, 0), (4, 0), (4, 2)], Stroke::Light, true, Style::default());
        c.line((2, 1), (6, 1), Stroke::Dashed, false, Style::default());
        assert_eq!(c.plain(), ["────╮", "  ╌╌┼╌╌", "    │"]);
    }

    #[test]
    fn wide_characters_take_two_cells() {
        let mut c = Canvas::new();
        let end = c.text(0, 0, "評論x", Style::default());
        assert_eq!(end, 5);
        assert_eq!(c.plain(), ["評論x"]);
    }
}
