//! Reading view for Markdown files (Space m): headings without their #, bullets, task boxes,
//! quotes, rules, links as their text (no URL), code fences and aligned tables. Like the doc
//! comment reading mode, each line of the file is still one line on screen, so scrolling,
//! the cursor and edits work as in the text, and the cursor's line stays raw.

use std::collections::HashMap;

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::docs::inline;
use crate::theme::theme;

fn dim() -> Style {
    Style::default().fg(ratatui::style::Color::DarkGray)
}

/// Whether a line opens or closes a code fence.
fn is_fence(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("```") || t.starts_with("~~~")
}

/// Whether a line is a table row (`| a | b |`).
fn is_row(line: &str) -> bool {
    line.trim_start().starts_with('|')
}

/// The cells of a table row, trimmed, without the outer bars.
fn cells(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    t.split('|').map(|c| c.trim().to_string()).collect()
}

/// A `|---|:--:|` row under a table's header.
fn is_rule_row(line: &str) -> bool {
    is_row(line) && cells(line).iter().all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':' | ' ')))
}

fn width(spans: &[Span]) -> usize {
    spans.iter().map(|s| crate::editor::text_width(&s.content)).sum()
}

/// The rendered lines in `view` (a range of line numbers), except `cursor_line`.
pub fn render(lines: &[String], view: std::ops::Range<usize>, cursor_line: usize) -> HashMap<usize, Line<'static>> {
    let mut out = HashMap::new();
    let end = view.end.min(lines.len());
    // Fences open before the view still count.
    let mut in_fence = lines[..view.start.min(lines.len())].iter().filter(|l| is_fence(l)).count() % 2 == 1;
    let mut i = view.start;
    while i < end {
        let line = &lines[i];
        if is_fence(line) {
            let lang = line.trim_start().trim_start_matches(['`', '~']).trim();
            if i != cursor_line {
                let label = if !in_fence && !lang.is_empty() { format!("┄┄ {lang} ┄┄") } else { "┄".repeat(8) };
                out.insert(i, Line::styled(label, dim()));
            }
            in_fence = !in_fence;
            i += 1;
            continue;
        }
        if in_fence {
            if i != cursor_line {
                out.insert(i, Line::from(vec![Span::styled("  ", dim()), Span::styled(line.clone(), Style::default().fg(theme().syntax.as_ref().map_or(ratatui::style::Color::Green, |s| s.string)))]));
            }
            i += 1;
            continue;
        }
        if is_row(line) {
            // The whole table, even the part outside the view, sets the column widths.
            let mut first = i;
            while first > 0 && is_row(&lines[first - 1]) {
                first -= 1;
            }
            let mut last = i;
            while last + 1 < lines.len() && is_row(&lines[last + 1]) {
                last += 1;
            }
            let rows: Vec<Option<Vec<Vec<Span<'static>>>>> = (first..=last)
                .map(|k| (!is_rule_row(&lines[k])).then(|| cells(&lines[k]).iter().map(|c| inline(c, Style::default())).collect()))
                .collect();
            let columns = rows.iter().flatten().map(Vec::len).max().unwrap_or(0);
            let mut widths = vec![0; columns];
            for r in rows.iter().flatten() {
                for (c, cell) in r.iter().enumerate() {
                    widths[c] = widths[c].max(width(cell));
                }
            }
            for k in i..=last.min(end - 1) {
                if k == cursor_line {
                    continue;
                }
                let shown = match &rows[k - first] {
                    None => Line::styled(
                        widths.iter().enumerate().map(|(c, w)| format!("{}{}", if c > 0 { "┼" } else { "" }, "─".repeat(w + 2))).collect::<String>(),
                        dim(),
                    ),
                    Some(r) => {
                        let header = k == first;
                        let mut spans = Vec::new();
                        for (c, w) in widths.iter().enumerate() {
                            if c > 0 {
                                spans.push(Span::styled("│", dim()));
                            }
                            spans.push(Span::raw(" "));
                            let cell = r.get(c).cloned().unwrap_or_default();
                            let pad = w - width(&cell);
                            for s in cell {
                                spans.push(if header { s.patch_style(Style::default().add_modifier(Modifier::BOLD)) } else { s });
                            }
                            spans.push(Span::raw(" ".repeat(pad + 1)));
                        }
                        Line::from(spans)
                    }
                };
                out.insert(k, shown);
            }
            i = last + 1;
            continue;
        }
        if i != cursor_line
            && let Some(l) = render_line(line)
        {
            out.insert(i, l);
        }
        i += 1;
    }
    out
}

/// One line outside fences and tables; None leaves an empty line as it is.
fn render_line(line: &str) -> Option<Line<'static>> {
    let t = line.trim_start();
    let indent = &line[..line.len() - t.len()];
    if t.is_empty() {
        return None;
    }
    if let Some(h) = t.strip_prefix('#') {
        let level = 1 + h.chars().take_while(|&c| c == '#').count();
        let text = h.trim_start_matches('#').trim();
        let mut style = Style::default().fg(theme().strong).add_modifier(Modifier::BOLD);
        if level == 1 {
            style = style.add_modifier(Modifier::UNDERLINED);
        } else if level > 2 {
            style = Style::default().fg(theme().accent).add_modifier(Modifier::BOLD);
        }
        return Some(Line::from(inline(text, style)));
    }
    if t.chars().all(|c| matches!(c, '-' | '*' | '_' | ' ')) && t.chars().filter(|c| !c.is_whitespace()).count() >= 3 {
        return Some(Line::styled("─".repeat(40), dim()));
    }
    if let Some(q) = t.strip_prefix('>') {
        let mut spans = vec![Span::raw(indent.to_string()), Span::styled("▎ ", dim())];
        spans.extend(inline(q.trim_start(), Style::default().add_modifier(Modifier::ITALIC)));
        return Some(Line::from(spans));
    }
    for bullet in ["- ", "* ", "+ "] {
        if let Some(item) = t.strip_prefix(bullet) {
            let (mark, item) = if let Some(rest) = item.strip_prefix("[ ] ") {
                ("☐ ", rest)
            } else if let Some(rest) = item.strip_prefix("[x] ").or_else(|| item.strip_prefix("[X] ")) {
                ("☑ ", rest)
            } else {
                // Nested bullets alternate, so levels read apart.
                (if (indent.len() / 2).is_multiple_of(2) { "• " } else { "◦ " }, item)
            };
            let mut spans = vec![Span::raw(indent.to_string()), Span::styled(mark, Style::default().fg(theme().accent))];
            spans.extend(inline(item, Style::default()));
            return Some(Line::from(spans));
        }
    }
    // 1. or 1) items keep their number.
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && (t[digits..].starts_with(". ") || t[digits..].starts_with(") ")) {
        let mut spans = vec![Span::raw(indent.to_string()), Span::styled(t[..digits + 2].to_string(), Style::default().fg(theme().accent))];
        spans.extend(inline(&t[digits + 2..], Style::default()));
        return Some(Line::from(spans));
    }
    let mut spans = vec![Span::raw(indent.to_string())];
    spans.extend(inline(t, Style::default()));
    Some(Line::from(spans))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(src: &str, cursor: usize) -> Vec<String> {
        let lines: Vec<String> = src.lines().map(String::from).collect();
        let out = render(&lines, 0..lines.len(), cursor);
        (0..lines.len()).map(|i| out.get(&i).map_or_else(|| lines[i].clone(), |l| l.to_string())).collect()
    }

    #[test]
    fn headings_lists_and_links_read_as_text() {
        let src = "# Daily\n\n- **go-customer** ready, see [CPL-1](https://x.dev/browse/CPL-1)\n  - nested `code`\n- [x] done\n> quoted\n---\n2. second";
        assert_eq!(
            shown(src, 99),
            ["Daily", "", "• go-customer ready, see CPL-1", "  ◦ nested code", "☑ done", "▎ quoted", &"─".repeat(40), "2. second"]
        );
    }

    #[test]
    fn the_cursor_line_stays_raw() {
        assert_eq!(shown("# A\n# B", 1), ["A", "# B"]);
    }

    #[test]
    fn tables_align_and_fences_show_their_language() {
        let src = "| id | name |\n|---|---|\n| 1 | Ani Budi |\n```rust\nfn x() {}\n```";
        assert_eq!(
            shown(src, 99),
            [" id │ name     ", "────┼──────────", " 1  │ Ani Budi ", "┄┄ rust ┄┄", "  fn x() {}", "┄┄┄┄┄┄┄┄"]
        );
    }

    #[test]
    fn a_fence_opened_above_the_view_still_counts() {
        let lines: Vec<String> = "```\n# not a heading\n```".lines().map(String::from).collect();
        let out = render(&lines, 1..2, 99);
        assert_eq!(out[&1].to_string(), "  # not a heading");
    }
}
