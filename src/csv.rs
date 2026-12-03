//! CSV and TSV files: each column in its own color in the text, and a table view (Space m)
//! with the columns aligned and the header row pinned.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::syntax::{Language, Span as Run};

/// The separator of a language's records, if it is CSV or TSV.
pub fn separator(language: Language) -> Option<u8> {
    match language {
        Language::Csv => Some(b','),
        Language::Tsv => Some(b'\t'),
        _ => None,
    }
}

/// The highlight names the columns cycle through (indices into `syntax::NAMES` are found by
/// name, so the colors follow the theme).
const COLUMN_COLORS: &[&str] = &["function", "string", "type", "keyword", "number", "property"];

/// Colored runs for each field: column `i` gets `COLUMN_COLORS[i % len]`. Separators and
/// line ends are left plain. Quoted fields may hold separators, quotes ("") and newlines.
pub fn spans(source: &[u8], sep: u8) -> Vec<Run> {
    let ids: Vec<u16> = COLUMN_COLORS.iter().filter_map(|n| crate::syntax::highlight_id(n)).collect();
    if ids.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut column = 0;
    let mut start = 0;
    let mut quoted = false;
    let mut push = |start: usize, end: usize, column: usize| {
        if end > start {
            out.push(Run { start, end, highlight: ids[column % ids.len()] });
        }
    };
    let mut i = 0;
    while i < source.len() {
        let b = source[i];
        if quoted {
            if b == b'"' {
                if source.get(i + 1) == Some(&b'"') {
                    i += 2;
                    continue;
                }
                quoted = false;
            } else if b == b'\n' {
                // A newline inside quotes: color up to it, carry on with the same field.
                push(start, i, column);
                start = i + 1;
            }
        } else if b == b'"' {
            quoted = true;
        } else if b == sep {
            push(start, i, column);
            column += 1;
            start = i + 1;
        } else if b == b'\n' {
            let end = if i > start && source[i - 1] == b'\r' { i - 1 } else { i };
            push(start, end, column);
            column = 0;
            start = i + 1;
        }
        i += 1;
    }
    push(start, source.len(), column);
    out
}

/// The records of a file: each one's fields (quotes removed) and the line it starts on.
pub struct Table {
    pub rows: Vec<Vec<String>>,
    pub starts: Vec<usize>,
    /// Display width of each column, capped at `MAX_WIDTH`.
    pub widths: Vec<usize>,
}

/// A cell wider than this is cut with an ellipsis.
const MAX_WIDTH: usize = 40;

pub fn parse(text: &str, sep: u8) -> Table {
    let sep = sep as char;
    let mut rows = Vec::new();
    let mut starts = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut line = 0;
    let mut row_start = 0;
    let mut chars = text.chars().peekable();
    let mut any = false;
    while let Some(c) = chars.next() {
        any = true;
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                '\n' => {
                    line += 1;
                    field.push(' ');
                }
                c => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            c if c == sep => row.push(std::mem::take(&mut field)),
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
                starts.push(row_start);
                line += 1;
                row_start = line;
                any = false;
            }
            c => field.push(c),
        }
    }
    if any {
        row.push(field);
        rows.push(row);
        starts.push(row_start);
    }
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut widths = vec![0; columns];
    for r in &rows {
        for (i, f) in r.iter().enumerate() {
            widths[i] = widths[i].max(crate::editor::text_width(f).min(MAX_WIDTH));
        }
    }
    Table { rows, starts, widths }
}

impl Table {
    /// The record a text line belongs to.
    pub fn row_of(&self, line: usize) -> usize {
        self.starts.partition_point(|&s| s <= line).saturating_sub(1)
    }
}

/// The field of `line` that byte column `col` is in (0 for the first), counting only
/// separators outside quotes on that line.
pub fn column_at(line: &str, col: usize, sep: u8) -> usize {
    let mut quoted = false;
    let mut column = 0;
    for (i, b) in line.bytes().enumerate() {
        if i >= col {
            break;
        }
        if b == b'"' {
            quoted = !quoted;
        } else if b == sep && !quoted {
            column += 1;
        }
    }
    column
}

/// Cuts `s` to `width` columns, with … when it is longer, and pads it; numbers go right.
fn cell(s: &str, width: usize) -> String {
    let w = crate::editor::text_width(s);
    let text = if w > width {
        let mut out = String::new();
        for ch in s.chars() {
            if crate::editor::text_width(&out) + crate::editor::text_width(&ch.to_string()) + 1 > width {
                break;
            }
            out.push(ch);
        }
        out.push('…');
        out
    } else {
        s.to_string()
    };
    let pad = width.saturating_sub(crate::editor::text_width(&text));
    let numeric = !s.is_empty() && s.trim().parse::<f64>().is_ok();
    if numeric { format!("{}{text}", " ".repeat(pad)) } else { format!("{text}{}", " ".repeat(pad)) }
}

/// The table's screen lines: the header (row 0) and a rule, then rows from `first`, with
/// columns from `first_column` that fit in `width`. The cursor's row and cell stand out.
#[allow(clippy::too_many_arguments)]
pub fn render(
    table: &Table,
    first: usize,
    height: usize,
    width: usize,
    first_column: usize,
    cursor: (usize, usize),
    header: Style,
    rule: Style,
    current: Style,
) -> Vec<Line<'static>> {
    let mut columns = Vec::new();
    let mut used = 0;
    for (c, width_c) in table.widths.iter().enumerate().skip(first_column) {
        let w = width_c + 3;
        if used + w > width && !columns.is_empty() {
            break;
        }
        columns.push(c);
        used += w;
    }
    let line_of = |row: usize, style: Style, current_row: bool| -> Line<'static> {
        let mut spans = Vec::new();
        for (k, &c) in columns.iter().enumerate() {
            if k > 0 {
                spans.push(Span::styled(" │ ", rule));
            } else {
                spans.push(Span::raw(" "));
            }
            let text = cell(table.rows[row].get(c).map_or("", String::as_str), table.widths[c]);
            let mut s = style;
            if current_row && c == cursor.1 {
                s = s.add_modifier(Modifier::REVERSED);
            }
            spans.push(Span::styled(text, s));
        }
        let mut l = Line::from(spans);
        if current_row {
            l = l.patch_style(current);
        }
        l
    };
    let mut out = Vec::new();
    if table.rows.is_empty() || height == 0 {
        return out;
    }
    out.push(line_of(0, header, cursor.0 == 0));
    if height > 1 {
        let rule_text: String = columns
            .iter()
            .enumerate()
            .map(|(k, &c)| format!("{}{}", if k > 0 { "┼" } else { "" }, "─".repeat(table.widths[c] + if k + 1 == columns.len() { 1 } else { 2 })))
            .collect();
        out.push(Line::styled(rule_text, rule));
    }
    for row in first.max(1)..table.rows.len() {
        if out.len() >= height {
            break;
        }
        out.push(line_of(row, Style::default(), row == cursor.0));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_fields_keep_separators_quotes_and_newlines() {
        let t = parse("id,name,note\n1,\"Ani, B\",\"said \"\"hi\"\"\"\n2,Budi,\"two\nlines\"\n3,Cici,x", b',');
        assert_eq!(t.rows[1], ["1", "Ani, B", "said \"hi\""]);
        assert_eq!(t.rows[2], ["2", "Budi", "two lines"]);
        assert_eq!(t.starts, [0, 1, 2, 4]);
        assert_eq!(t.row_of(3), 2);
        assert_eq!(t.row_of(4), 3);
        assert_eq!(t.widths, [2, 6, 9]);
    }

    #[test]
    fn columns_cycle_colors_and_skip_separators() {
        let src = b"a,bb,\"c,c\"\r\nd,e,f\n";
        let runs: Vec<(usize, usize)> = spans(src, b',').iter().map(|r| (r.start, r.end)).collect();
        assert_eq!(runs, [(0, 1), (2, 4), (5, 10), (12, 13), (14, 15), (16, 17)]);
        let colors: Vec<u16> = spans(src, b',').iter().map(|r| r.highlight).collect();
        assert_eq!(colors[0], colors[3]);
        assert_ne!(colors[0], colors[1]);
    }

    #[test]
    fn the_cursor_column_counts_separators_outside_quotes() {
        assert_eq!(column_at("1,\"a,b\",c", 0, b','), 0);
        assert_eq!(column_at("1,\"a,b\",c", 5, b','), 1);
        assert_eq!(column_at("1,\"a,b\",c", 8, b','), 2);
    }

    #[test]
    fn the_rule_crosses_where_the_bars_are() {
        let t = parse("id,name\n1,Ani\n", b',');
        let s = Style::default();
        let text: Vec<String> = render(&t, 1, 5, 80, 0, (1, 0), s, s, s).iter().map(|l| l.to_string()).collect();
        assert_eq!(text, [" id │ name", "────┼─────", "  1 │ Ani "]);
    }

    #[test]
    fn numbers_align_right_and_long_text_is_cut() {
        assert_eq!(cell("42", 5), "   42");
        assert_eq!(cell("abc", 5), "abc  ");
        assert_eq!(cell("abcdefgh", 5), "abcd…");
    }
}
