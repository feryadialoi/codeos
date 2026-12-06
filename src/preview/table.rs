//! Markdown tables in a box: columns aligned as the rule row says, and cells wrapped when
//! the table is wider than the split.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::canvas::{spans_width, width as text_width};
use super::{dim, wrap};
use crate::theme::theme;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// The cells of a row, trimmed, without the outer bars; `\|` and bars inside `code` stay text.
pub fn cells(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let mut out = vec![String::new()];
    let mut code = false;
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                out.last_mut().unwrap().push('|');
                chars.next();
            }
            '`' => {
                code = !code;
                out.last_mut().unwrap().push(c);
            }
            '|' if !code => out.push(String::new()),
            _ => out.last_mut().unwrap().push(c),
        }
    }
    // The bar that closes the row leaves an empty last cell.
    if out.len() > 1 && out.last().is_some_and(|c| c.trim().is_empty()) && t.trim_end().ends_with('|') {
        out.pop();
    }
    out.into_iter().map(|c| c.trim().to_string()).collect()
}

/// The table drawn at most `width` columns wide. With no header it is a quiet table of keys
/// and values (front matter).
pub fn render(header: &[String], align: &[Align], rows: &[Vec<String>], width: usize, quiet: bool) -> Vec<Line<'static>> {
    let columns = rows.iter().map(Vec::len).chain([header.len()]).max().unwrap_or(0);
    if columns == 0 {
        return Vec::new();
    }
    let strong = Style::default().fg(theme().strong).add_modifier(Modifier::BOLD);
    let base = if quiet { dim() } else { Style::default() };
    let styled = |row: &[String], style: Style| -> Vec<Vec<Span<'static>>> {
        (0..columns).map(|c| crate::docs::inline(row.get(c).map_or("", String::as_str), style)).collect()
    };
    let head = (!header.is_empty()).then(|| styled(header, strong));
    let body: Vec<Vec<Vec<Span<'static>>>> = rows.iter().map(|r| styled(r, base)).collect();
    let all = || head.iter().chain(body.iter());
    // Each column's widest cell, and its longest word: the narrowest it wraps to.
    let mut natural = vec![1; columns];
    let mut least = vec![1; columns];
    for row in all() {
        for (c, cell) in row.iter().enumerate() {
            natural[c] = natural[c].max(spans_width(cell));
            let text: String = cell.iter().map(|s| s.content.as_ref()).collect();
            let word = text.split(' ').map(text_width).max().unwrap_or(0);
            least[c] = least[c].max(word.min(16));
        }
    }
    let frame = 3 * columns + 1;
    let room = width.saturating_sub(frame);
    let widths: Vec<usize> = if natural.iter().sum::<usize>() <= room {
        natural.clone()
    } else {
        // Every column gets its narrowest, the rest goes to the columns that want more, in
        // proportion to how much more.
        let floor: usize = least.iter().sum();
        let spare = room.saturating_sub(floor);
        let want: usize = natural.iter().zip(&least).map(|(n, l)| n - l.min(n)).sum::<usize>().max(1);
        natural.iter().zip(&least).map(|(n, l)| (l + (n - l.min(n)) * spare / want).min(*n).max(*l)).collect()
    };
    let border = |left: &str, mid: &str, right: &str| {
        let mut s = String::from(left);
        for (c, w) in widths.iter().enumerate() {
            if c > 0 {
                s.push_str(mid);
            }
            s.push_str(&"─".repeat(w + 2));
        }
        s.push_str(right);
        Line::styled(s, dim())
    };
    let draw_row = |row: &Vec<Vec<Span<'static>>>, out: &mut Vec<Line<'static>>| {
        let cells: Vec<Vec<Vec<Span<'static>>>> = row.iter().enumerate().map(|(c, cell)| wrap(cell, widths[c])).collect();
        let height = cells.iter().map(Vec::len).max().unwrap_or(1);
        for k in 0..height {
            let mut spans = vec![Span::styled("│", dim())];
            for (c, w) in widths.iter().enumerate() {
                let piece = cells[c].get(k).cloned().unwrap_or_default();
                let pad = w.saturating_sub(spans_width(&piece));
                let (before, after) = match align.get(c).copied().unwrap_or(Align::Left) {
                    Align::Left => (0, pad),
                    Align::Right => (pad, 0),
                    Align::Center => (pad / 2, pad - pad / 2),
                };
                spans.push(Span::raw(" ".repeat(before + 1)));
                spans.extend(piece);
                spans.push(Span::raw(" ".repeat(after + 1)));
                spans.push(Span::styled("│", dim()));
            }
            out.push(Line::from(spans));
        }
        height
    };
    let mut out = vec![border("┌", "┬", "┐")];
    if let Some(head) = &head {
        draw_row(head, &mut out);
        out.push(border("├", "┼", "┤"));
    }
    // Rows that wrap get a line between them, so each reads as one.
    let tall = body.iter().any(|r| r.iter().enumerate().any(|(c, cell)| spans_width(cell) > widths[c]));
    for (k, row) in body.iter().enumerate() {
        if k > 0 && tall {
            out.push(border("├", "┼", "┤"));
        }
        draw_row(row, &mut out);
    }
    out.push(border("└", "┴", "┘"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(lines: Vec<Line>) -> Vec<String> {
        lines.iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn columns_align_as_the_rule_row_says() {
        let rows = vec![vec!["1".to_string(), "Ani".to_string()], vec!["22".to_string(), "Budi Santoso".to_string()]];
        let header = cells("| id | name |");
        assert_eq!(
            plain(render(&header, &[Align::Right, Align::Center], &rows, 80, false)),
            [
                "┌────┬──────────────┐",
                "│ id │     name     │",
                "├────┼──────────────┤",
                "│  1 │     Ani      │",
                "│ 22 │ Budi Santoso │",
                "└────┴──────────────┘",
            ]
        );
    }

    #[test]
    fn a_wide_table_wraps_its_cells() {
        let rows = vec![vec!["a".to_string(), "one two three four five".to_string()], vec!["b".to_string(), "six".to_string()]];
        let lines = plain(render(&cells("|k|v|"), &[Align::Left, Align::Left], &rows, 20, false));
        assert!(lines.iter().all(|l| text_width(l) <= 20), "{lines:#?}");
        assert_eq!(lines[3..7], ["│ a │ one two      │", "│   │ three four   │", "│   │ five         │", "├───┼──────────────┤"]);
    }

    #[test]
    fn bars_in_code_and_escaped_bars_stay_in_the_cell() {
        assert_eq!(cells("| `a|b` | c \\| d |"), ["`a|b`", "c | d"]);
    }
}
