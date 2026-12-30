//! Drawing: Explorer, Tabs, Editor, Status Bar and the Command Palette.

use crate::theme::theme;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Margin, Position, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState};
use unicode_width::UnicodeWidthStr;

use crate::app::{App, Focus};
use crate::editor::Editor;
use crate::keymap::Action;
use crate::palette::Mode;
use crate::syntax;

pub(crate) const DIM: Color = Color::DarkGray;
/// The first column of a row that shows an AI suggestion's later line, not the file: past
/// any real column, so the cursor is never placed on it and a click there lands at the end
/// of its line.
const GHOST_ROW: usize = usize::MAX / 4;

/// A panel: a bordered card, or in the rich UI a surface of the same size, its title in the
/// accent color when it has the focus.
pub(crate) fn card<'a>(title: Line<'a>, focused: bool) -> Block<'a> {
    if let Some(surface) = crate::theme::surface() {
        return Block::bordered()
            .border_set(ratatui::symbols::border::EMPTY)
            .style(Style::default().bg(surface))
            .title_style(Style::default().fg(if focused { theme().accent } else { DIM }))
            .title(title);
    }
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(if focused { theme().accent } else { DIM }))
        .title(title)
}

/// Draws a frame that the terminal shows in one step, with the cursor hidden until it is at
/// its place. Changed cells are written by moving the cursor to them, and a terminal that
/// shows those moves makes it jump over the screen (Rex's Blaze effect draws a trail to each).
pub fn draw_at_once<W: std::io::Write>(
    term: &mut ratatui::Terminal<ratatui::backend::CrosstermBackend<W>>,
    render: impl FnOnce(&mut Frame),
) -> std::io::Result<()> {
    use ratatui::crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
    use ratatui::crossterm::{execute, queue};
    queue!(term.backend_mut(), BeginSynchronizedUpdate)?;
    term.hide_cursor()?;
    let drawn = term.draw(render).map(|_| ());
    // Also after a failed frame, so the terminal does not wait for the rest of it.
    execute!(term.backend_mut(), EndSynchronizedUpdate)?;
    drawn
}

/// A pop-up: a card with the focus, in the rich UI in a shade of its own.
fn popup_card<'a>(title: Line<'a>) -> Block<'a> {
    let block = card(title, true);
    match crate::theme::raised() {
        Some(raised) => block.style(Style::default().bg(raised)),
        None => block,
    }
}

/// A plain column at each side of a pop-up in the rich UI, so that text it covers in part
/// does not run into it.
fn margins(frame: &mut Frame, rect: Rect) {
    if crate::theme::surface().is_none() {
        return;
    }
    let area = frame.area();
    for x in [rect.left().checked_sub(1), Some(rect.right())].into_iter().flatten() {
        frame.render_widget(Clear, Rect::new(x, rect.y, 1, rect.height).intersection(area));
    }
}

/// A card that is no panel in the rich UI (a picker's preview, the welcome screen): it has
/// the plain background there.
fn inset<'a>(title: Line<'a>) -> Block<'a> {
    let block = card(title, false);
    if crate::theme::surface().is_some() { block.style(Style::default().bg(Color::Reset)) } else { block }
}

/// The gaps between a side or bottom panel and what is beside it in `body` in the rich UI:
/// half a row under it and a column at its right stay plain, so two panels that touch do not
/// read as one. An edge of `body` has nothing beside it and gets no gap.
fn edges(frame: &mut Frame, rect: Rect, body: Rect) {
    let Some(surface) = crate::theme::surface() else { return };
    if rect.is_empty() {
        return;
    }
    let buf = frame.buffer_mut();
    if rect.bottom() < body.bottom() {
        for x in rect.left()..rect.right() {
            if let Some(cell) = buf.cell_mut((x, rect.bottom() - 1)) {
                cell.set_symbol("▀").set_fg(surface).set_bg(Color::Reset);
            }
        }
    }
    if rect.right() < body.right() {
        for y in rect.top()..rect.bottom() {
            if let Some(cell) = buf.cell_mut((rect.right() - 1, y)) {
                cell.set_bg(Color::Reset);
                if cell.symbol() == "▀" {
                    cell.set_symbol(" ");
                }
            }
        }
    }
}

/// The lower edge of a pop-up in the rich UI: the accent color, fading to the right.
fn glow(frame: &mut Frame, rect: Rect) {
    let Some(y) = rect.bottom().checked_sub(1) else { return };
    for x in rect.left()..rect.right() {
        let at = (x - rect.x) as f32 / rect.width as f32;
        let Some(color) = crate::theme::glow(1.0 - at * 1.6) else { return };
        if let Some(cell) = frame.buffer_mut().cell_mut((x, y)) {
            cell.set_symbol("▄").set_fg(color);
        }
    }
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    app.zen_check();
    // Zen mode: no status bar, Explorer or tabs.
    let zen = app.zen;
    let [body, status] = if zen { [frame.area(), Rect::default()] } else { Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(frame.area()) };
    app.layout.tabs.clear();
    app.layout.tab_close.clear();
    app.layout.explorer = Rect::default();
    app.layout.explorer_edge = Rect::default();
    app.layout.text = Rect::default();
    app.layout.sticky = Rect::default();
    app.layout.palette_list = Rect::default();
    app.layout.cursor = None;
    app.layout.lens.clear();
    app.layout.crumbs.clear();
    app.layout.outline = Rect::default();

    let main = if app.show_explorer && body.width > 40 && !zen {
        // Dragged or set wider by the user, it still leaves the editor 20 columns.
        let width = app.explorer_width.unwrap_or((body.width / 4).clamp(24, 40)).clamp(crate::app::EXPLORER_MIN, body.width - 20);
        let [left, right] = Layout::horizontal([Constraint::Length(width), Constraint::Min(1)]).areas(body);
        if app.show_scm {
            draw_scm(frame, app, left);
        } else {
            draw_explorer(frame, app, left);
        }
        edges(frame, left, body);
        app.layout.explorer_edge = Rect::new(left.right() - 1, left.y, 1, left.height);
        right
    } else {
        body
    };
    app.layout.terminal = Rect::default();
    app.layout.terminal_tabs.clear();
    let main = if app.terminal_open && main.height > 10 {
        let size = (main.height * 2 / 5).clamp(6, 24);
        let [top, panel] = Layout::vertical([Constraint::Min(1), Constraint::Length(size)]).areas(main);
        draw_terminal(frame, app, panel);
        edges(frame, panel, body);
        top
    } else {
        main
    };
    if app.tabs.is_empty() {
        draw_welcome(frame, main);
    } else {
        let [tabs, editor] = if zen { [Rect::default(), main] } else { Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(main) };
        if !zen {
            draw_tabs(frame, app, tabs);
        }
        app.layout.frames.clear();
        app.layout.test = Rect::default();
        app.layout.debug = [Rect::default(); 3];
        let editor = if (app.test.is_some() || app.debug.is_some()) && editor.height > 12 {
            let size = (editor.height * 2 / 5).clamp(6, 16);
            let [top, panel] = Layout::vertical([Constraint::Min(1), Constraint::Length(size)]).areas(editor);
            if app.debug.is_some() {
                draw_debug(frame, app, panel);
            } else {
                draw_test_results(frame, app, panel);
            }
            edges(frame, panel, body);
            top
        } else {
            editor
        };
        // :copen's quickfix list, under the editors.
        app.layout.quickfix = Rect::default();
        let editor = if app.quickfix.open && editor.height > 8 {
            let size = (app.quickfix.entries.len() as u16 + 2).clamp(3, 12).min(editor.height / 2);
            let [top, panel] = Layout::vertical([Constraint::Min(1), Constraint::Length(size)]).areas(editor);
            crate::quickfix::draw(frame, app, panel);
            edges(frame, panel, body);
            top
        } else {
            editor
        };
        // Space E's Outline, beside the editors.
        let editor = if app.outline.open && editor.width > 60 {
            let size = (editor.width / 4).clamp(24, 40);
            let [left, panel] = Layout::horizontal([Constraint::Min(1), Constraint::Length(size)]).areas(editor);
            crate::outline::draw(frame, app, panel);
            edges(frame, panel, body);
            left
        } else {
            editor
        };
        draw_editors(frame, app, editor);
    }
    if !zen {
        draw_status(frame, app, status);
    }
    // Click feedback: what was clicked lights up briefly.
    if let Some((rect, at)) = app.flash
        && at.elapsed() < FLASH
    {
        let rect = rect.intersection(frame.area());
        frame.buffer_mut().set_style(rect, Style::default().bg(theme().accent).fg(Color::Black));
    }
    if app.palette.is_some() {
        draw_palette(frame, app, main);
    }
    app.layout.popup = Rect::default();
    if app.popup.is_some() {
        draw_popup(frame, app, main);
    }
    if app.signature.is_some() && app.palette.is_none() {
        draw_signature(frame, app, main);
    }
    if app.completion.is_some() && app.palette.is_none() {
        draw_completion(frame, app, main);
    }
    if app.spell.popup.is_some() && app.palette.is_none() {
        draw_spell(frame, app, main);
    }
    if app.undo_tree.is_some() {
        draw_undo_tree(frame, app, main);
    }
    if let Some((key, keys)) = crate::script::follow_ups(app) {
        draw_follow_ups(frame, &key, &keys, main);
    }
    if app.help.is_some() {
        draw_help(frame, app, body);
    }
    if app.gitv.float.is_some() {
        draw_float(frame, app);
    }
    // A bundled theme: the whole screen through its palette, as a terminal theme would.
    if let Some(p) = &theme().palette {
        for cell in frame.buffer_mut().content.iter_mut() {
            cell.fg = crate::theme::through(p, cell.fg, false);
            cell.bg = crate::theme::through(p, cell.bg, true);
        }
    }
}

/// Hover text in a card under the cursor (above it near the bottom).
fn draw_popup(frame: &mut Frame, app: &mut App, area: Rect) {
    let Some(popup) = &app.popup else { return };
    let Some(at) = app.layout.cursor else { return };
    let width = 80.min(area.width.saturating_sub(2)).max(20);
    let inner_width = width.saturating_sub(2) as usize;
    let language = app.current().and_then(|e| e.file.language);
    let lines = if popup.diff {
        crate::diffview::lines(&popup.text, language, inner_width)
    } else {
        markdown_lines(&popup.text, language)
    };
    // Rows once wrapped (code is not expected to wrap, prose may).
    let rows: usize = lines.iter().map(|l| l.width().max(1).div_ceil(inner_width.max(1))).sum();
    let below = area.bottom().saturating_sub(at.y + 1);
    let above = at.y.saturating_sub(area.y);
    let wanted = rows as u16 + 2;
    let (y, height) = if below >= wanted.min(12) || below >= above {
        (at.y + 1, wanted.min(below).max(3))
    } else {
        let h = wanted.min(above).max(3);
        (at.y - h, h)
    };
    let x = at.x.min(area.right().saturating_sub(width)).max(area.x);
    let rect = Rect::new(x, y, width, height);
    frame.render_widget(Clear, rect);
    let more = rows > height.saturating_sub(2) as usize;
    let hint = if more { " wheel scrolls · Esc " } else { " Esc " };
    let block = popup_card(Line::from(format!(" {} ", popup.title))).title(Line::from(hint).right_aligned().fg(DIM));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    glow(frame, rect);
    // Long docs scroll with the wheel, down to where the last row reaches the bottom.
    let scroll = popup.scroll.min(rows.saturating_sub(inner.height as usize));
    frame.render_widget(Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: false }).scroll((scroll as u16, 0)), inner);
    if let Some(p) = app.popup.as_mut() {
        p.scroll = scroll;
    }
    app.layout.popup = rect;
}

/// A language server's Markdown as styled lines: code fences highlighted in their language
/// (or the file's, when the fence names none) without the ``` lines, `---` as a rule,
/// headings bold, and inline `code`, **bold**, *italic* and links as the docs view draws them.
fn markdown_lines(text: &str, file_language: Option<crate::syntax::Language>) -> Vec<Line<'static>> {
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut fence: Option<(Option<crate::syntax::Language>, Vec<String>)> = None;
    for raw in text.lines() {
        // A terminal cell has no width for a tab, so Go's tab indents would vanish.
        let raw = expand_tabs(raw.trim_end());
        let raw = raw.as_str();
        if let Some(info) = raw.trim_start().strip_prefix("```") {
            match fence.take() {
                Some((lang, code)) => out.extend(code_lines(&code, lang)),
                None => {
                    let name = info.trim();
                    let lang = match name {
                        "" => file_language,
                        "text" | "plaintext" | "txt" => None,
                        _ => fence_language(name).or(file_language),
                    };
                    fence = Some((lang, Vec::new()));
                }
            }
            continue;
        }
        if let Some((_, code)) = fence.as_mut() {
            code.push(raw.to_string());
            continue;
        }
        let t = raw.trim();
        if t == "---" || t == "***" || t == "___" {
            out.push(Line::styled("─".repeat(40), Style::default().fg(DIM)));
        } else if let Some(h) = t.strip_prefix('#') {
            out.push(Line::styled(h.trim_start_matches('#').trim().to_string(), Style::default().fg(theme().strong).bold()));
        } else {
            out.push(Line::from(crate::docs::inline(raw, Style::default().fg(Color::Gray))));
        }
    }
    if let Some((lang, code)) = fence {
        out.extend(code_lines(&code, lang));
    }
    // No blank lines at either end.
    while out.last().is_some_and(|l| l.width() == 0) {
        out.pop();
    }
    while out.first().is_some_and(|l| l.width() == 0) {
        out.remove(0);
    }
    out
}

/// Whether a line of test output reports a failure: a fail, panic or error word, unless it is
/// a count of none ("0 failed", "0 errors" in a passing summary).
fn reports_failure(lower: &str) -> bool {
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    words.iter().enumerate().any(|(i, w)| {
        (w.starts_with("fail") || w.starts_with("panic") || w.starts_with("error")) && (i == 0 || words[i - 1] != "0")
    })
}

/// Tabs as spaces up to the next stop of 4 columns.
pub(crate) fn expand_tabs(line: &str) -> String {
    if !line.contains('\t') {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len() + 8);
    let mut column = 0;
    for c in line.chars() {
        if c == '\t' {
            let n = 4 - column % 4;
            out.extend(std::iter::repeat_n(' ', n));
            column += n;
        } else {
            out.push(c);
            column += crate::editor::text_width(c.encode_utf8(&mut [0; 4]));
        }
    }
    out
}

/// A fence's language name (rust, ts, python, ...) as a grammar.
pub(crate) fn fence_language(name: &str) -> Option<crate::syntax::Language> {
    let ext = match name.to_ascii_lowercase().as_str() {
        "rust" => "rs".to_string(),
        "python" => "py".into(),
        "javascript" => "js".into(),
        "typescript" => "ts".into(),
        "golang" => "go".into(),
        "bash" | "shell" | "zsh" => "sh".into(),
        "yaml" => "yml".into(),
        "c++" => "cpp".into(),
        other => other.to_string(),
    };
    crate::syntax::Language::detect(std::path::Path::new(&format!("x.{ext}")))
}

/// Code lines, highlighted when the language has a grammar.
pub(crate) fn code_lines(code: &[String], language: Option<crate::syntax::Language>) -> Vec<Line<'static>> {
    let source = code.join("\n");
    let spans = language.and_then(|l| crate::syntax::highlight(l, source.as_bytes()));
    let mut out = Vec::with_capacity(code.len());
    let mut offset = 0;
    for line in code {
        let (start, end) = (offset, offset + line.len());
        offset = end + 1;
        let Some(spans) = &spans else {
            out.push(Line::styled(line.clone(), Style::default().fg(Color::Gray)));
            continue;
        };
        let mut parts: Vec<Span<'static>> = Vec::new();
        let mut at = start;
        for sp in spans.iter().filter(|s| s.end > start && s.start < end) {
            let (s, e) = (sp.start.max(start), sp.end.min(end));
            if s > at {
                parts.push(Span::raw(source[at..s].to_string()));
            }
            parts.push(Span::styled(source[s..e].to_string(), syntax::style(sp.highlight)));
            at = e;
        }
        if at < end {
            parts.push(Span::raw(source[at..end].to_string()));
        }
        out.push(Line::from(parts));
    }
    out
}

// ---- Explorer ----------------------------------------------------------------------------

/// The side panel's sideways scroll for this draw. When the selection moved (or the panel
/// changed) it follows the selected row, so a name cut off at the edge shows whole; zh, zl and
/// a sideways wheel move it in between. Kept within the widest row.
fn side_left(app: &mut App, scm: bool, selected: usize, selected_width: usize, widest: usize, width: usize) -> u16 {
    if app.side_followed != Some((scm, selected)) {
        app.side_followed = Some((scm, selected));
        app.side_left = selected_width.saturating_sub(width);
    }
    app.side_left = app.side_left.min(widest.saturating_sub(width));
    app.side_left.min(u16::MAX as usize) as u16
}

fn draw_explorer(frame: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == Focus::Explorer && app.palette.is_none();
    let root = app.root.file_name().map(|n| n.to_string_lossy().to_uppercase()).unwrap_or_else(|| "/".into());
    let block = card(Line::from(format!(" {root} ")).bold(), focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.layout.explorer = inner;

    let height = inner.height as usize;
    app.explorer.reveal_selected(if focused { height } else { 0 });
    let active = app.current().and_then(|e| e.file.path.clone());
    let mut lines = Vec::with_capacity(height);
    let mut selected_width = 0;
    for (i, row) in app.explorer.rows.iter().enumerate().skip(app.explorer.scroll).take(height) {
        let icon = if row.dir { app.icons.folder(app.explorer.is_open(&row.path)) } else { app.icons.file(&row.path) };
        let is_active = active.as_deref() == Some(row.path.as_path());
        let dirty = is_active && app.current().is_some_and(|e| e.file.is_dirty());
        let git = app.git.status(&row.path, row.dir);
        let git_color = git.map(|s| match s {
            crate::git::Status::Untracked | crate::git::Status::Added => Color::Green,
            crate::git::Status::Modified => Color::Yellow,
            crate::git::Status::Deleted | crate::git::Status::Conflict => Color::Red,
        });
        let mut name = Style::default().fg(git_color.unwrap_or(if row.dir { Color::Reset } else { Color::Gray }));
        if is_active {
            name = name.add_modifier(Modifier::BOLD);
            if git_color.is_none() {
                name = name.fg(theme().strong);
            }
        }
        let mut spans = vec![
            Span::raw(" ".repeat(1 + row.depth * 2)),
            Span::styled(icon.glyph, Style::default().fg(icon.color)),
            Span::raw(" "),
            Span::styled(row.name.clone(), name),
        ];
        if dirty {
            spans.push(Span::styled(" ●", Style::default().fg(Color::Yellow)));
        }
        if let (Some(s), Some(c), false) = (git, git_color, row.dir) {
            spans.push(Span::styled(format!(" {}", s.letter()), Style::default().fg(c)));
        }
        let line = Line::from(spans);
        if i == app.explorer.selected {
            selected_width = line.width();
        }
        lines.push(line);
    }
    let widest = lines.iter().map(Line::width).max().unwrap_or(0);
    let selected = app.explorer.selected;
    let left = side_left(app, false, selected, selected_width, widest, inner.width as usize);
    frame.render_widget(Paragraph::new(lines).scroll((0, left)), inner);
    // The selected row is filled across the whole panel, in the selection color, so it reads
    // at a glance.
    if focused && selected >= app.explorer.scroll && selected - app.explorer.scroll < height {
        let y = inner.y + (selected - app.explorer.scroll) as u16;
        frame.buffer_mut().set_style(Rect::new(inner.x, y, inner.width, 1), Style::default().bg(theme().selection));
    }
}

fn draw_scm(frame: &mut Frame, app: &mut App, area: Rect) {
    use crate::scm::Row;
    let focused = app.focus == Focus::SourceControl && app.palette.is_none();
    let mut branch = app.branch.clone().map(|b| format!(" · {b}")).unwrap_or_default();
    if let Some((ahead, behind)) = app.scm.ahead_behind {
        if ahead > 0 {
            branch.push_str(&format!(" ↑{ahead}"));
        }
        if behind > 0 {
            branch.push_str(&format!(" ↓{behind}"));
        }
    }
    if let Some((what, _)) = &app.scm.job {
        branch.push_str(&format!(" · {}…", what.to_lowercase()));
    }
    let block = card(Line::from(format!(" SOURCE CONTROL{branch} ")).bold(), focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.layout.explorer = inner;
    let height = inner.height.saturating_sub(1) as usize;
    let scm = &mut app.scm;
    follow(&mut scm.scroll, &mut scm.shown, scm.selected, height);
    let mut lines = Vec::with_capacity(height + 1);
    let mut selected_width = 0;
    for (i, row) in scm.rows.iter().enumerate().skip(scm.scroll).take(height) {
        let mut line = match row {
            Row::Header { staged, count } => Line::from(vec![Span::styled(
                format!(" {} ({count})", if *staged { "STAGED" } else { "CHANGES" }),
                Style::default().fg(DIM).bold(),
            )]),
            Row::Merge { count } => Line::from(vec![Span::styled(format!(" MERGE CHANGES ({count})"), Style::default().fg(Color::Red).bold())]),
            Row::Folder { name, depth, open, .. } => Line::from(vec![
                Span::raw(format!("   {}", "  ".repeat(*depth))),
                Span::styled(if *open { "▾ " } else { "▸ " }, Style::default().fg(DIM)),
                Span::styled(name.clone(), Style::default().fg(theme().strong)),
            ]),
            Row::File { rel, status, depth, .. } => {
                let color = match status {
                    'A' | 'U' => Color::Green,
                    'D' | '!' => Color::Red,
                    'R' | 'C' => Color::Cyan,
                    _ => Color::Yellow,
                };
                let path = std::path::Path::new(rel);
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                // The tree shows the folder above the file; the list after its name.
                let dir = if scm.list { path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default() } else { String::new() };
                let icon = app.icons.file(path);
                let mut line = Line::from(vec![
                    Span::raw(format!("   {}", "  ".repeat(*depth))),
                    Span::styled(icon.glyph, Style::default().fg(icon.color)),
                    Span::raw(" "),
                    Span::styled(name, Style::default().fg(color)),
                    Span::styled(if dir.is_empty() { String::new() } else { format!("  {dir}") }, Style::default().fg(DIM)),
                ]);
                // What happened to it, when the whole word fits; its color says it too.
                let word = format!("  {}", crate::diffhead::word(*status));
                if line.width() + word.len() <= inner.width as usize {
                    line.push_span(Span::styled(word, Style::default().fg(DIM)));
                }
                line
            }
        };
        if i == scm.selected {
            selected_width = line.width();
            if focused {
                line = line.style(Style::default().bg(crate::theme::selected()));
            }
        }
        lines.push(line);
    }
    if scm.rows.len() <= 1 {
        lines.push(Line::styled("   Nothing changed", Style::default().fg(DIM)));
    }
    let widest = lines.iter().map(Line::width).max().unwrap_or(0);
    let selected = scm.selected;
    let left = side_left(app, true, selected, selected_width, widest, inner.width as usize);
    frame.render_widget(Paragraph::new(lines).scroll((0, left)), inner);
    // The keys, on the last row.
    if inner.height > 2 {
        let hint = Rect { y: inner.y + inner.height - 1, height: 1, ..inner };
        frame.render_widget(Paragraph::new(Line::styled(" ⏎ diff  s stage  d discard  c commit  p/P pull/push", Style::default().fg(DIM))), hint);
    }
}

// ---- Tabs --------------------------------------------------------------------------------

fn draw_tabs(frame: &mut Frame, app: &mut App, area: Rect) {
    let labels: Vec<(Vec<Span>, u16)> = app
        .tabs
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let active = i == app.active;
            let icon = match &e.file.path {
                Some(p) => app.icons.file(p),
                None => app.icons.file(std::path::Path::new("untitled.txt")),
            };
            let name_style = if active {
                Style::default().fg(theme().strong).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(DIM)
            };
            // The last cell is ● for unsaved changes, else × to close (dim unless active).
            let (mark, mark_style) = if e.file.is_dirty() {
                ("●", Style::default().fg(Color::Yellow))
            } else {
                (app.icons.close(), Style::default().fg(if active { Color::Gray } else { DIM }))
            };
            let spans = vec![
                Span::raw(" "),
                Span::styled(icon.glyph, Style::default().fg(if active { icon.color } else { DIM })),
                Span::raw(" "),
                Span::styled(e.file.name(), name_style),
                Span::raw(" "),
                Span::styled(mark, mark_style),
                Span::raw(" "),
            ];
            let width = spans.iter().map(|s| s.content.width() as u16).sum();
            (spans, width)
        })
        .collect();

    // Leave out tabs on the left until the active one fits.
    let mut first = 0;
    while first < app.active {
        let used: u16 = labels[first..=app.active].iter().map(|(_, w)| w + 1).sum();
        if used <= area.width {
            break;
        }
        first += 1;
    }
    let mut spans = Vec::new();
    let mut x = area.x;
    for (i, (label, width)) in labels.into_iter().enumerate().skip(first) {
        if x >= area.right() {
            break;
        }
        app.layout.tabs.push((Rect::new(x, area.y, width.min(area.right() - x), 1), i));
        // The mark sits two cells before the tab's end; clicking it (● or ×) closes the tab.
        let mark_x = x + width.saturating_sub(2);
        if mark_x < area.right() {
            app.layout.tab_close.push((Rect::new(mark_x, area.y, 1, 1), i));
        }
        spans.extend(label);
        let between = if crate::theme::surface().is_some() { " " } else { "│" };
        spans.push(Span::styled(between, Style::default().fg(DIM)));
        x += width + 1;
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// How long a clicked area stays lit.
pub const FLASH: std::time::Duration = std::time::Duration::from_millis(160);

// ---- Editor ------------------------------------------------------------------------------

/// The Editors side by side, one per split.
fn draw_editors(frame: &mut Frame, app: &mut App, area: Rect) {
    app.sync_panes();
    // Maximized or in zen, only the focused split; the others are kept for later.
    let shown = app.shown_panes();
    let area = if app.zen { crate::zen::centered(area, app.zen_width, if app.relative_numbers { 6 } else { 0 }) } else { area };
    let constraints = vec![Constraint::Ratio(1, shown.len() as u32); shown.len()];
    let areas = Layout::horizontal(constraints).split(area);
    app.layout.panes.clear();
    for (&k, &rect) in shown.iter().zip(areas.iter()) {
        let tab = app.panes[k];
        app.layout.panes.push((rect, k));
        // Without frames (the rich UI), a line of the pop-ups' shade stands between two splits.
        let line = crate::theme::raised().filter(|_| rect.right() < area.right() && rect.width > 1);
        let text = Rect { width: rect.width - line.is_some() as u16, ..rect };
        if let Some(color) = line {
            let column = Rect { x: text.right(), width: 1, ..rect };
            frame.render_widget(Block::default().style(Style::default().bg(color)), column);
        }
        draw_editor(frame, app, text, tab, k);
    }
}

/// A CSV or TSV file as a table: the header row pinned, the cursor's row and cell marked,
/// scrolled to keep them in view.
fn draw_table(frame: &mut Frame, editor: &mut Editor, area: Rect, follow: bool) {
    let Some(sep) = editor.file.language.and_then(crate::csv::separator) else { return };
    let height = area.height as usize;
    if follow {
        editor.reveal_cursor(height, area.width as usize);
    }
    // Parsed once per revision of the file, not on every frame.
    type Cached = (Option<std::path::PathBuf>, u64, std::rc::Rc<crate::csv::Table>);
    thread_local! {
        static TABLE: std::cell::RefCell<Option<Cached>> = const { std::cell::RefCell::new(None) };
    }
    // A view (a query's result) has no path: its title, which numbers each run, stands in.
    let key = (editor.file.path.clone().or_else(|| editor.file.title.clone().map(std::path::PathBuf::from)), editor.file.revision());
    let table = TABLE.with_borrow_mut(|cache| match cache {
        Some((p, r, t)) if *p == key.0 && *r == key.1 => t.clone(),
        _ => {
            let t = std::rc::Rc::new(crate::csv::parse(&editor.file.text.to_string(), sep));
            *cache = Some((key.0, key.1, t.clone()));
            t
        }
    });
    let cursor_line = editor.line_of(editor.cursor);
    let row = table.row_of(cursor_line);
    let line_start = editor.line_start(cursor_line);
    let line_text = editor.file.text.line(cursor_line).to_string();
    let byte_col = line_text.char_indices().nth(editor.cursor - line_start).map_or(line_text.len(), |(b, _)| b);
    // In a quoted field that spans lines the column is counted on its first line only.
    let column = if table.starts.get(row) == Some(&cursor_line) { crate::csv::column_at(&line_text, byte_col, sep) } else { 0 };
    // Rows under the header and its rule; the cursor's row stays among them.
    let body = height.saturating_sub(2).max(1);
    let mut first = table.row_of(editor.scroll_line).max(1);
    if row >= 1 && row < first {
        first = row;
    } else if row >= first + body {
        first = row + 1 - body;
    }
    // Columns from the first one that still leaves the cursor's column on screen.
    let width = area.width as usize;
    let mut first_column = 0;
    while first_column < column
        && table.widths[first_column..=column.min(table.widths.len().saturating_sub(1))].iter().map(|w| w + 3).sum::<usize>() > width
    {
        first_column += 1;
    }
    let lines = crate::csv::render(
        &table,
        first,
        height,
        width,
        first_column,
        (row, column),
        Style::default().fg(theme().strong).add_modifier(Modifier::BOLD),
        Style::default().fg(DIM),
        Style::default().bg(crate::theme::row()),
    );
    frame.render_widget(Paragraph::new(lines), area);
}

fn draw_editor(frame: &mut Frame, app: &mut App, area: Rect, tab: usize, pane: usize) {
    let is_focused_pane = pane == app.pane;
    let focused = is_focused_pane && app.focus == Focus::Editor && app.palette.is_none() && app.help.is_none();
    let diags = app.tab_diagnostics(tab);
    let follow = app.follow_cursor && is_focused_pane;
    let blame = if is_focused_pane { app.blame_here() } else { None };
    let read_docs = app.read_docs;
    // A Markdown Preview tab is drawn already fitted to the split: no wrap, no line numbers.
    let preview = app.tabs.get(tab).is_some_and(|e| e.file.preview.is_some());
    let wrap = app.wrap && !preview;
    let inline_on = app.inline_diagnostics;
    let sticky_on = app.sticky_scroll;
    let lens_marks = app.lens_marks(tab);
    let notes = app.annotations_shown(tab);
    let mut lens_pieces: Vec<Vec<crate::lens::Piece>> = lens_marks.iter().map(|m| app.lens_pieces(tab, m)).collect();
    let mut lens_hits: Vec<(Rect, usize, crate::lens::Click)> = Vec::new();
    // Breakpoints and the line the debugger stopped on, for this tab's file.
    let tab_path = app.tabs.get(tab).and_then(|e| e.file.path.clone());
    let ghost = if is_focused_pane { app.ai_ghost(tab).map(|(p, t)| (p, t.to_string())) } else { None };
    let look = app.look;
    let marks = tab_path.as_ref().and_then(|p| app.breakpoints.get(p).cloned()).unwrap_or_default();
    let exec_line = app.debug.as_ref().and_then(|d| d.exec()).filter(|(p, _)| Some(p) == tab_path.as_ref()).map(|(_, l)| l);
    // Lines changed since the last commit.
    let git_marks: Vec<Option<crate::git::Mark>> = match (tab_path.as_ref(), app.tabs.get(tab)) {
        (Some(p), Some(e)) => app.git.marks(p, e.file.revision(), &e.file.text).map(<[_]>::to_vec).unwrap_or_default(),
        _ => Vec::new(),
    };
    let crumbs = match app.tabs.get(tab).and_then(|e| e.file.path.clone()) {
        Some(path) => app.relative(&path),
        None => app.tabs.get(tab).map(|e| e.file.name()).unwrap_or_default(),
    };
    let mut title = vec![Span::raw(" ")];
    // With breadcrumbs on, the bar under the title shows the path, so the title is the name.
    let crumbs = if app.breadcrumbs { crumbs.rsplit('/').next().unwrap_or_default().to_string() } else { crumbs };
    let parts: Vec<&str> = crumbs.split('/').collect();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            title.push(Span::styled(" › ", Style::default().fg(DIM)));
        }
        let last = i + 1 == parts.len();
        title.push(Span::styled(
            part.to_string(),
            if last { Style::default().fg(theme().strong) } else { Style::default().fg(Color::Gray) },
        ));
    }
    title.push(Span::raw(" "));
    if app.maximized && app.panes.len() > 1 {
        title.push(Span::styled(format!("maximized, {} of {} splits ", pane + 1, app.panes.len()), Style::default().fg(DIM)));
    }
    // Zen: no border and no breadcrumbs.
    let zen = app.zen;
    // The rich UI has no frame around the text: a title only when the breadcrumbs do not say
    // it, and the last column for the scrollbar.
    let plain = !zen && crate::theme::surface().is_some();
    let block = match (zen, plain) {
        (true, _) => Block::default(),
        (_, true) if app.breadcrumbs && !app.maximized => Block::default().padding(Padding::right(1)),
        (_, true) => Block::default().title(Line::from(title)).padding(Padding::right(1)),
        _ => card(Line::from(title), focused),
    };
    let inner = block.inner(area);
    frame.render_widget(block, area);
    // Breadcrumbs take the first row; the text (and sticky scroll's headers) start under it.
    // A preview has no symbols: under a title the bar would only say that title again.
    let repeats = preview && (!plain || app.maximized);
    let inner = if app.breadcrumbs && inner.height > 3 && !repeats {
        let bar = Rect { height: 1, ..inner };
        crate::outline::draw_bar(frame, app, bar, tab);
        // Without a frame, the split with the focus is the one whose bar is not dim.
        if plain && app.panes.len() > 1 && !is_focused_pane {
            frame.buffer_mut().set_style(bar, Style::default().fg(DIM));
        }
        Rect { y: inner.y + 1, height: inner.height - 1, ..inner }
    } else {
        inner
    };

    // A CSV file in table view (Space m) until an edit or Insert mode.
    let table_view = (app.csv_table.as_ref().is_some_and(|(p, rev)| {
        Some(p) == tab_path.as_ref() && app.tabs.get(tab).is_some_and(|e| e.file.revision() == *rev)
    }) || app.tabs.get(tab).is_some_and(crate::db::is_result_table))
        && app.vim.as_ref().is_none_or(|v| v.mode != crate::vim::Mode::Insert);
    if table_view && let Some(editor) = app.tabs.get_mut(tab) {
        draw_table(frame, editor, inner, follow);
        return;
    }

    // A diff: drawn for reading, side by side when wide enough (diffview.rs).
    if app.tabs.get(tab).is_some_and(crate::diffview::is_view) {
        let split = app.diff_layout.split(inner.width);
        let Some(editor) = app.tabs.get_mut(tab) else { return };
        editor.wrap_width = None;
        let (rows, cursor) = crate::diffview::draw(frame, editor, inner, split, follow, focused);
        if is_focused_pane {
            app.diff_split_shown = split;
            app.layout.text = inner;
            app.layout.gutter = Rect { width: 0, ..inner };
            app.layout.rows = rows;
            app.layout.sticky = Rect { height: 0, ..inner };
            app.layout.lens = Vec::new();
            if focused {
                app.layout.cursor = cursor;
            }
        }
        return;
    }

    // Jump labels (s) show in the split with focus.
    let flash: Vec<(usize, usize, String)> =
        if is_focused_pane { app.vim.as_ref().and_then(|v| v.flash.as_ref()).map(|f| f.matches.clone()).unwrap_or_default() } else { Vec::new() };
    if preview {
        crate::preview::tab::sync(app, tab, inner.width.saturating_sub(1) as usize, inner.height as usize);
    }
    let spell = &mut app.spell;
    let Some(editor) = app.tabs.get_mut(tab) else { return };
    editor.file.update_highlights();
    editor.update_decorations(look);
    let digits = editor.line_count().to_string().len().max(3) as u16;
    // Zen keeps line numbers only when they are relative.
    // Fold arrow and a space, the number, a space, the sign and the git bar.
    let gutter = if (zen && !app.relative_numbers) || preview { 0 } else { digits + 5 };
    let text = Rect { x: inner.x + gutter, width: inner.width.saturating_sub(gutter), ..inner };
    editor.wrap_width = wrap.then_some(text.width as usize);
    if follow {
        editor.reveal_cursor(text.height as usize, text.width as usize);
    }
    let pinned = if sticky_on { pinned_headers(editor, text.height as usize, text.width as usize, follow) } else { Vec::new() };
    let shown_lines = editor.view_lines(text.height as usize);
    editor.misspelled = spell.marks(editor, &shown_lines);
    let editor = &*editor;
    // Vim's Visual mode draws its cursor on the last selected character.
    let shown_cursor = editor.display_cursor.unwrap_or(editor.cursor);
    let cursor_line = editor.line_of(shown_cursor);
    let height = inner.height as usize;
    // Reading mode: rendered doc comments for the visible lines, except the cursor's block.
    let mut rendered: std::collections::HashMap<usize, Line<'static>> = std::collections::HashMap::new();
    if let Some(shown) = &editor.file.preview {
        for line in editor.scroll_line..editor.scroll_line + height {
            if let Some(l) = shown.doc.lines.get(line) {
                rendered.insert(line, l.clone());
            }
        }
    } else if read_docs && editor.file.language == Some(crate::syntax::Language::Markdown) {
        // A Markdown file reads rendered, line for line, the cursor's line raw.
        let all: Vec<String> = editor.file.text.lines().map(|l| l.to_string().trim_end_matches(['\n', '\r']).to_string()).collect();
        rendered = crate::markdown::render(&all, editor.scroll_line..editor.scroll_line + height, cursor_line);
    } else if read_docs && let Some(language) = editor.file.language {
        let all: Vec<String> = editor.file.text.lines().map(|l| l.to_string().trim_end_matches(['\n', '\r']).to_string()).collect();
        let view = editor.scroll_line..editor.scroll_line + height;
        for block in crate::docs::blocks(language, &all) {
            if block.contains(cursor_line) || block.last < view.start || block.first >= view.end {
                continue;
            }
            for (k, line) in crate::docs::render(&block, &all).into_iter().enumerate() {
                rendered.insert(block.first + k, line);
            }
        }
    }

    let mut numbers = Vec::with_capacity(height);
    let mut lines = Vec::with_capacity(height);
    // Each screen row: its line and the first column it shows.
    let mut rows: Vec<(usize, usize)> = Vec::with_capacity(height);
    let w = text.width as usize;
    let conflicts = crate::conflict::find(&editor.file.text);
    let cursor_conflict = conflicts.iter().find(|c| c.contains(cursor_line)).copied();
    // The most severe diagnostic of each line, for its end.
    let mut inline: std::collections::HashMap<usize, (u8, &str)> = std::collections::HashMap::new();
    if inline_on {
        for d in &diags {
            let line = editor.line_of(d.0);
            if inline.get(&line).is_none_or(|(sev, _)| d.2 < *sev) {
                inline.insert(line, (d.2, d.3.as_str()));
            }
        }
    }
    for line in editor.view_lines(height) {
        if rows.len() >= height {
            break;
        }
        let (ls, le) = (editor.line_start(line), editor.line_end(line));
        let worst = diags.iter().filter(|d| d.0 >= ls && d.0 <= le).map(|d| d.2).min();
        let style = match worst {
            Some(sev) => Style::default().fg(severity_color(sev)),
            None if line == cursor_line => Style::default().fg(theme().strong),
            None => Style::default().fg(DIM),
        };
        let folded = editor.fold_at(line);
        // A conflict's rows: a background per part, brighter in the part the cursor is in.
        let conflict = conflicts.iter().position(|c| c.contains(line)).map(|i| (i, conflicts[i]));
        let conflict_bg = conflict.map(|(_, c)| {
            use crate::conflict::Part;
            let part = c.part(line);
            let here = cursor_conflict == Some(c) && c.part(cursor_line) == part;
            let (plain, bright) = match part {
                Part::Yours => theme().conflict[0],
                Part::Base => theme().conflict[1],
                Part::Theirs => theme().conflict[2],
                Part::Separator => (crate::theme::row(), crate::theme::row()),
            };
            (if here { bright } else { plain }, here && part != Part::Separator)
        });
        // The gutter, as in AstroNvim: fold arrow, number, sign (debug line, breakpoint,
        // conflict part), git bar. A click on the arrow folds or unfolds.
        let (arrow, arrow_style) = if folded.is_some() {
            (app.icons.fold(true), Style::default().fg(theme().accent))
        } else if editor.foldable(line).is_some() {
            (app.icons.fold(false), Style::default().fg(DIM))
        } else {
            (" ", Style::default())
        };
        let (mark, mark_style) = if exec_line == Some(line) {
            ("▶", Style::default().fg(Color::Yellow).bold())
        } else if marks.contains(&line) {
            ("●", Style::default().fg(Color::Red))
        } else if conflict_bg.is_some_and(|b| b.1) {
            ("▶", Style::default().fg(theme().strong).bold())
        } else {
            (" ", Style::default())
        };
        // Relative: the distance from the cursor's line, which shows its own number.
        let number = if app.relative_numbers && line != cursor_line { line.abs_diff(cursor_line) } else { line + 1 };
        numbers.push(Line::from(vec![
            Span::styled(arrow, arrow_style),
            Span::raw(" "),
            Span::styled(format!("{:>w$}", number, w = digits as usize), style),
            Span::raw(" "),
            Span::styled(mark, mark_style),
            match git_marks.get(line).copied().flatten() {
                Some(crate::git::Mark::Added) => Span::styled("▎", Style::default().fg(Color::Green)),
                Some(crate::git::Mark::Modified) => Span::styled("▎", Style::default().fg(Color::Yellow)),
                Some(crate::git::Mark::DeletedAbove) => Span::styled("▔", Style::default().fg(Color::Red)),
                None => Span::raw(" "),
            },
        ]));
        let segments = if wrap && w > 0 { editor.rows_of(line) } else { 1 };
        for k in 0..segments {
            if rows.len() >= height {
                break;
            }
            let left = if wrap { k * w } else { editor.scroll_col };
            if k > 0 {
                // A wrapped line's next rows have no number.
                numbers.push(Line::raw(""));
            }
            let mut shown = match rendered.remove(&line) {
                Some(doc) if k == 0 && preview => crate::preview::cut(&doc, left, w),
                Some(doc) if k == 0 => doc,
                _ => render_line(editor, line, left, w, &diags, ghost.as_ref().map(|g| (g.0, g.1.as_str()))),
            };
            // A test's Run / Debug lens, dim, after its header.
            if k == segments - 1
                && folded.is_none()
                && let Some(i) = lens_marks.iter().position(|m| m.lens_line == line)
            {
                let pieces = std::mem::take(&mut lens_pieces[i]);
                let total: usize = pieces.iter().map(|p| crate::editor::text_width(&p.text)).sum();
                if total <= w.saturating_sub(shown.width()) {
                    let mut x = text.x + shown.width() as u16;
                    for p in pieces {
                        let width = crate::editor::text_width(&p.text) as u16;
                        if let Some(click) = p.click {
                            lens_hits.push((Rect::new(x, text.y + rows.len() as u16, width, 1), lens_marks[i].decl_line, click));
                        }
                        let style = Style::default().fg(p.color.unwrap_or(DIM)).add_modifier(Modifier::DIM);
                        shown.spans.push(Span::styled(p.text, style));
                        x += width;
                    }
                }
            }
            // Annotations for the agent: on their first line, the text (and the agent's reply
            // once it answered); the other lines they are about get a dim bar.
            if k == segments - 1 && folded.is_none() {
                for n in notes.iter().filter(|n| n.line == line) {
                    let room = w.saturating_sub(shown.width());
                    let lines = if n.lines > 1 { format!(" ({} lines)", n.lines) } else { String::new() };
                    let (body, style) = match (&n.reply, n.done) {
                        (Some(r), _) => (format!("  ✓ #{} {}{lines} → {r}", n.id, n.text), Style::default().fg(DIM).add_modifier(Modifier::ITALIC)),
                        (None, true) => (format!("  ✓ #{} {}{lines}", n.id, n.text), Style::default().fg(DIM).add_modifier(Modifier::ITALIC)),
                        (None, false) => (format!("  ◆ #{} {}{lines}", n.id, n.text), Style::default().fg(theme().strong).add_modifier(Modifier::ITALIC)),
                    };
                    if room > 4 {
                        shown.spans.push(Span::styled(cut_to(&body, room), style));
                    }
                }
                if notes.iter().any(|n| n.line < line && line < n.line + n.lines) && w > shown.width() + 3 {
                    shown.spans.push(Span::styled("  ┊", Style::default().fg(DIM)));
                }
            }
            // The line's worst diagnostic, in the room the text leaves.
            if k == segments - 1
                && let Some((sev, message)) = inline.get(&line)
                && let Some(text) = inline_diagnostic(message, w.saturating_sub(shown.width()))
            {
                let color = if *sev == 4 { Color::Gray } else { severity_color(*sev) };
                shown.spans.push(Span::styled(text, Style::default().fg(color).add_modifier(Modifier::DIM)));
            }
            // Blame: the cursor line's last commit, after its text.
            if line == cursor_line && k == segments - 1 && is_focused_pane && let Some(b) = &blame {
                shown.spans.push(Span::styled(format!("      {b}"), Style::default().fg(DIM).add_modifier(Modifier::ITALIC)));
            }
            // A folded line says how much it hides.
            if let Some((s, e)) = folded.filter(|_| k == segments - 1) {
                shown.spans.push(Span::styled(format!("  ⋯ {} lines", e - s), Style::default().fg(DIM).bg(crate::theme::row())));
            }
            // A conflict's first line says how to resolve it.
            if let Some((i, c)) = conflict.filter(|(_, c)| c.start == line && k == segments - 1) {
                let base = if c.base.is_some() { " Alt+0 base" } else { "" };
                shown.spans.push(Span::styled(
                    format!("   conflict {} of {} · Alt+1 yours Alt+2 theirs Alt+3 both{base} · Alt+Enter this part · F7 next", i + 1, conflicts.len()),
                    Style::default().fg(theme().strong).add_modifier(Modifier::ITALIC),
                ));
            }
            // The line the debugger stopped on.
            lines.push(if exec_line == Some(line) {
                shown.style(Style::default().bg(theme().exec))
            } else if let Some((bg, _)) = conflict_bg {
                shown.style(Style::default().bg(bg))
            } else {
                shown
            });
            rows.push((line, left));
            // An AI suggestion's next lines, as rows of their own under the cursor's line.
            if k == segments - 1
                && let Some((_, text)) = ghost.as_ref().filter(|g| editor.line_of(g.0) == line)
            {
                for extra in text.split('\n').skip(1) {
                    if rows.len() >= height {
                        break;
                    }
                    numbers.push(Line::raw(""));
                    lines.push(Line::styled(crate::ui::expand_tabs(extra), Style::default().fg(DIM).add_modifier(Modifier::ITALIC)));
                    rows.push((line, GHOST_ROW));
                }
            }
        }
    }
    // Sticky scroll: the scope headers cover the first rows, with their own line numbers.
    let cursor_rows = rows.clone();
    let pinned_n = pinned.len().min(rows.len());
    for (i, &line) in pinned.iter().take(pinned_n).enumerate() {
        let bg = Style::default().bg(crate::theme::row());
        let left = if wrap { 0 } else { editor.scroll_col };
        numbers[i] = Line::from(vec![
            Span::raw("  "),
            Span::styled(format!("{:>w$}", line + 1, w = digits as usize), Style::default().fg(DIM)),
            Span::raw("   "),
        ])
        .style(bg);
        lines[i] = render_line(editor, line, left, w, &diags, None).style(bg);
        rows[i] = (line, left);
    }
    frame.render_widget(Paragraph::new(numbers), Rect { width: gutter, ..inner });
    frame.render_widget(Paragraph::new(lines), text);
    draw_flash(frame, editor, &flash, &rows, text);

    if editor.line_count() > height && !zen {
        let mut state = ScrollbarState::new(editor.line_count().saturating_sub(height))
            .position(editor.scroll_line)
            .viewport_content_length(height);
        let bar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .track_symbol(Some(if plain { " " } else { "│" }))
            .track_style(Style::default().fg(if focused { theme().accent } else { DIM }))
            .thumb_symbol("┃")
            .thumb_style(Style::default().fg(if plain { DIM } else { Color::Gray }));
        let beside = if plain { Rect { width: area.width, ..inner } } else { area.inner(Margin::new(0, 1)) };
        frame.render_stateful_widget(bar, beside, &mut state);
    }

    if is_focused_pane {
        app.layout.text = text;
        app.layout.gutter = Rect { width: gutter, ..inner };
        app.layout.rows = rows;
        app.layout.sticky = Rect { height: pinned_n as u16, ..inner };
        app.layout.lens = lens_hits;
    }
    if focused {
        let col = editor.screen_col(shown_cursor);
        // The cursor's row: its line, and the part of it holding the column.
        let at = cursor_rows.iter().rposition(|&(l, left)| l == cursor_line && left <= col).filter(|&r| cursor_rows[r].1 <= col);
        if let Some(r) = at.filter(|&r| r >= pinned_n) {
            let shift = if cursor_rows[r].1 == 0 && !wrap { editor.hint_shift(shown_cursor) } else { 0 };
            let (y, x) = (r as u16, (col + shift - cursor_rows[r].1) as u16);
            if y < text.height && x < text.width {
                frame.set_cursor_position(Position::new(text.x + x, text.y + y));
                app.layout.cursor = Some(Position::new(text.x + x, text.y + y));
            }
        }
    }
}

/// Jump labels (s): each match lit up, and its label drawn over its first characters.
/// `rows` is each screen row's line and first column, as the text was drawn.
fn draw_flash(frame: &mut Frame, editor: &Editor, matches: &[(usize, usize, String)], rows: &[(usize, usize)], text: Rect) {
    let w = text.width as usize;
    for (a, b, label) in matches {
        let line = editor.line_of(*a);
        let (from, to) = (editor.screen_col(*a), editor.screen_col(*b).max(editor.screen_col(*a) + 1));
        let Some(r) = rows.iter().position(|&(l, left)| l == line && left <= from && from < left + w) else { continue };
        let (y, x) = (text.y + r as u16, text.x + (from - rows[r].1) as u16);
        let width = (to - from).min(w - (from - rows[r].1)) as u16;
        let buf = frame.buffer_mut();
        buf.set_style(Rect::new(x, y, width, 1), Style::default().bg(theme().selection));
        if !label.is_empty() {
            let room = (text.right() - x) as usize;
            let shown: String = label.chars().take(room).collect();
            buf.set_string(x, y, shown, Style::default().fg(Color::Black).bg(Color::Magenta).add_modifier(Modifier::BOLD));
        }
    }
}

/// The lines pinned at the top of the editor (sticky scroll): the headers of the scopes the
/// top line is in. When `follow`, the view scrolls so the cursor stays below them.
fn pinned_headers(editor: &mut Editor, height: usize, width: usize, follow: bool) -> Vec<usize> {
    let cap = crate::sticky::MAX_PINNED.min(height / 3);
    let Some(language) = editor.file.language else { return Vec::new() };
    if cap == 0 {
        return Vec::new();
    }
    let headers = |editor: &mut Editor| {
        let top = editor.view_lines(1).first().copied().unwrap_or(0);
        let text = editor.file.text.line(top).to_string();
        let col = text.len() - text.trim_start().len();
        // The Bend grammar reads Bend 1: Bend 2 definitions are found in the text.
        if language == crate::syntax::Language::Bend && crate::syntax::bend2() {
            return crate::bend2::headers(editor.file.text.to_string().as_bytes(), top);
        }
        match editor.file.tree() {
            Some(tree) => crate::sticky::headers(language, tree, top, col, cap),
            None => Vec::new(),
        }
    };
    // The screen row of the cursor, counting wrapped rows; None when it is off screen.
    let cursor_row = |editor: &Editor| {
        let line = editor.line_of(editor.cursor);
        let mut row = 0;
        for l in editor.view_lines(height) {
            if l == line {
                let inside = if width > 0 && editor.wrap_width.is_some() { editor.screen_col(editor.cursor) / width } else { 0 };
                return Some(row + inside);
            }
            row += if editor.wrap_width.is_some() { editor.rows_of(l) } else { 1 };
        }
        None
    };
    let mut found = headers(editor);
    if !follow {
        return found;
    }
    for _ in 0..4 {
        match cursor_row(editor) {
            Some(r) if r < found.len() => {
                editor.scroll_line = editor.back(editor.scroll_line, found.len() - r);
                found = headers(editor);
            }
            _ => return found,
        }
    }
    // Scrolling did not settle: pin only what leaves the cursor visible.
    found.truncate(cursor_row(editor).unwrap_or(0));
    found
}

/// One line of text, with colors, the selection and indent guides.
/// The color of a diagnostic severity: 1 error, 2 warning, else information.
fn severity_color(severity: u8) -> Color {
    match severity {
        1 => Color::Red,
        2 => Color::Yellow,
        _ => Color::Blue,
    }
}

/// A diagnostic's message for the end of a line: two spaces, a marker and the first line of
/// the message, cut with an ellipsis to fit `free` columns. None when it would not fit.
/// `text` cut to `room` columns, ending in … when cut.
pub(crate) fn cut_to(text: &str, room: usize) -> String {
    if crate::editor::text_width(text) <= room {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = crate::editor::text_width(c.encode_utf8(&mut [0; 4]));
        if used + w + 1 > room {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push('…');
    out
}

fn inline_diagnostic(message: &str, free: usize) -> Option<String> {
    const LEAD: &str = "  ● ";
    let room = free.checked_sub(crate::editor::text_width(LEAD))?;
    let first = message.lines().next().unwrap_or("").trim();
    // At least a character and the ellipsis, or the marker would stand alone.
    if first.is_empty() || room < 2 {
        return None;
    }
    if crate::editor::text_width(first) <= room {
        return Some(format!("{LEAD}{first}"));
    }
    let mut out = String::from(LEAD);
    let mut used = 0;
    for c in first.chars() {
        let w = crate::editor::text_width(c.encode_utf8(&mut [0; 4]));
        if used + w + 1 > room {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push('…');
    Some(out)
}

/// How far the indent guides of a blank line reach, in columns: the smaller indent of the
/// nearest non-blank lines above and below it. Guides sit at columns below this.
fn blank_guides(editor: &Editor, line: usize) -> usize {
    // The indent of a line in columns, or None when it is blank.
    let indent = |l: usize| {
        let text = editor.file.text.line(l).to_string();
        let text = text.trim_end_matches(['\n', '\r']);
        let chars: Vec<char> = text.chars().collect();
        let mut col = 0;
        for (i, _, w) in crate::editor::clusters(text) {
            if !matches!(chars[i], ' ' | '\t') {
                return Some(col);
            }
            col += w;
        }
        None
    };
    // Far enough for any real gap between two lines of code.
    const REACH: usize = 200;
    let above = (line.saturating_sub(REACH)..line).rev().find_map(indent);
    let below = (line + 1..editor.line_count().min(line + 1 + REACH)).find_map(indent);
    above.zip(below).map_or(0, |(a, b)| a.min(b))
}

fn render_line(editor: &Editor, line: usize, left: usize, width: usize, diags: &[(usize, usize, u8, String)], ghost: Option<(usize, &str)>) -> Line<'static> {
    // Inlay hints only when nothing scrolls sideways or wraps (their columns are extra).
    let hints = if left == 0 && editor.wrap_width.is_none() { editor.line_hints(line) } else { Vec::new() };
    let mut next_hint = 0;
    let text = &editor.file.text;
    let start = editor.line_start(line);
    let end = editor.line_end(line);
    let spans = editor.file.highlights();
    let semantic = editor.file.semantic();
    let selections = editor.selections();
    let in_selection = |pos: usize| selections.iter().any(|(a, b)| pos >= *a && pos < *b);
    // Extra cursors are drawn as a reversed cell; the terminal's own cursor shows the main one.
    let extra: Vec<usize> = editor.extra.iter().map(|c| c.cursor).filter(|c| *c >= start && *c <= end).collect();
    let indent_width = editor.file.indent.width().max(1);
    let mut right = left + width;

    let mut out: Vec<Span<'static>> = Vec::new();
    let mut run = String::new();
    let mut run_style = Style::default();
    let mut push = |s: &str, style: Style, out: &mut Vec<Span<'static>>, run: &mut String| {
        if style != run_style && !run.is_empty() {
            out.push(Span::styled(std::mem::take(run), run_style));
        }
        run_style = style;
        run.push_str(s);
    };

    let mut byte = text.char_to_byte(start);
    let decos = editor.deco.within(byte, text.char_to_byte(end) + 1);
    let mut si = spans.map(|s| s.partition_point(|sp| sp.end <= byte)).unwrap_or(0);
    let mut sem_i = semantic.map(|s| s.partition_point(|sp| sp.end <= byte)).unwrap_or(0);
    let mut col = 0;
    let line_text = text.slice(start..end).to_string();
    // Diffs: each line colored by what it is; no indent guides.
    let is_diff = editor.file.language == Some(crate::syntax::Language::Diff);
    let diff_style = if !is_diff {
        Style::default()
    } else if line_text.starts_with("+++") || line_text.starts_with("---") || line_text.starts_with("diff ") || line_text.starts_with("index ") || line_text.starts_with("new file") {
        Style::default().fg(DIM).add_modifier(Modifier::BOLD)
    } else if line_text.starts_with('+') {
        Style::default().fg(Color::Green)
    } else if line_text.starts_with('-') {
        Style::default().fg(Color::Red)
    } else if line_text.starts_with("@@") {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default()
    };
    let mut leading = !is_diff;
    let chars: Vec<char> = line_text.chars().collect();
    // An AI suggestion's first line, dim at the cursor (ai.rs); the cursor stays before it.
    let ghost = ghost.filter(|g| g.0 >= start && g.0 <= end).map(|(p, t)| (p - start, t.split('\n').next().unwrap_or("")));
    let ghost_style = Style::default().fg(DIM).add_modifier(Modifier::ITALIC);
    for (i, n, w) in crate::editor::clusters(&line_text) {
        if col >= right {
            break;
        }
        if let Some((_, text)) = ghost.filter(|g| g.0 == i) {
            push(text, ghost_style, &mut out, &mut run);
            right = right.saturating_sub(crate::editor::text_width(text));
        }
        // Hints before this character take columns from the right edge.
        while next_hint < hints.len() && hints[next_hint].0 <= i {
            let w = crate::editor::text_width(hints[next_hint].1);
            if col < right {
                push(hints[next_hint].1, Style::default().fg(DIM).add_modifier(Modifier::ITALIC), &mut out, &mut run);
            }
            right = right.saturating_sub(w);
            next_hint += 1;
        }
        let pos = start + i;
        let c = chars[i];
        let cluster: String = chars[i..i + n].iter().collect();
        if !matches!(c, ' ' | '\t') {
            leading = false;
        }
        let mut style = diff_style;
        if let Some(sp) = spans {
            while si < sp.len() && sp[si].end <= byte {
                si += 1;
            }
            if si < sp.len() && sp[si].start <= byte {
                style = syntax::style(sp[si].highlight);
            }
        }
        if let Some(sm) = semantic {
            while sem_i < sm.len() && sm[sem_i].end <= byte {
                sem_i += 1;
            }
            if sem_i < sm.len() && sm[sem_i].start <= byte {
                if let Some(h) = sm[sem_i].highlight {
                    style = syntax::style(h);
                }
                if sm[sem_i].underline {
                    style = style.add_modifier(Modifier::UNDERLINED);
                }
            }
        }
        for d in decos.iter().filter(|d| byte >= d.start && byte < d.end) {
            style = d.patch.apply(style);
        }
        // A misspelled word: a quiet underline, which a diagnostic's replaces.
        if editor.misspelled.iter().any(|m| pos >= m.0 && pos < m.1) {
            style = style.add_modifier(Modifier::UNDERLINED).underline_color(DIM);
        }
        if let Some(d) = diags.iter().filter(|d| pos >= d.0 && pos < d.1).min_by_key(|d| d.2) {
            style = style.add_modifier(Modifier::UNDERLINED).underline_color(severity_color(d.2));
        }
        if let Some(r) = editor.refs.iter().find(|r| pos >= r.0 && pos < r.1) {
            style = style.bg(theme().reference[r.2 as usize]);
        }
        if in_selection(pos) {
            style = style.bg(theme().selection);
        }
        if extra.contains(&pos) {
            style = style.add_modifier(Modifier::REVERSED);
        }
        if matches!(c, ' ' | '\t') {
            for x in col..col + w {
                if x < left || x >= right {
                    continue;
                }
                if leading && x % indent_width == 0 {
                    push("│", style.fg(theme().guides[(x / indent_width) % theme().guides.len()]), &mut out, &mut run);
                } else {
                    push(" ", style, &mut out, &mut run);
                }
            }
        } else if w > 0 {
            if col >= left && col + w <= right {
                push(&cluster, style, &mut out, &mut run);
            } else {
                for x in col..col + w {
                    if x >= left && x < right {
                        push(" ", style, &mut out, &mut run);
                    }
                }
            }
        }
        col += w;
        byte += cluster.len();
    }
    // A blank line carries the guides of the code around it, so they run unbroken.
    if leading && ghost.is_none() {
        let theme = theme();
        let guides = blank_guides(editor, line);
        for x in col..guides.min(right) {
            if x < left {
                continue;
            }
            if x % indent_width == 0 {
                push("│", Style::default().fg(theme.guides[(x / indent_width) % theme.guides.len()]), &mut out, &mut run);
            } else {
                push(" ", Style::default(), &mut out, &mut run);
            }
        }
        col = col.max(guides);
    }
    if let Some((_, text)) = ghost.filter(|g| g.0 >= chars.len()) {
        push(text, ghost_style, &mut out, &mut run);
    }
    // Hints at the end of the line.
    for h in &hints[next_hint..] {
        if col < right {
            push(h.1, Style::default().fg(DIM).add_modifier(Modifier::ITALIC), &mut out, &mut run);
        }
        right = right.saturating_sub(crate::editor::text_width(h.1));
    }
    // A selected line break shows as one selected cell.
    if col >= left && col < right {
        let mut style = Style::default();
        if in_selection(end) {
            style = style.bg(theme().selection);
        }
        if extra.contains(&end) {
            style = style.add_modifier(Modifier::REVERSED);
        }
        if style != Style::default() {
            push(" ", style, &mut out, &mut run);
        }
    }
    if !run.is_empty() {
        out.push(Span::styled(run, run_style));
    }
    Line::from(out)
}

// ---- Welcome -----------------------------------------------------------------------------

const LOGO: [&str; 6] = [
    " ██████╗ ██████╗ ██████╗ ███████╗ ██████╗ ███████╗",
    "██╔════╝██╔═══██╗██╔══██╗██╔════╝██╔═══██╗██╔════╝",
    "██║     ██║   ██║██║  ██║█████╗  ██║   ██║███████╗",
    "██║     ██║   ██║██║  ██║██╔══╝  ██║   ██║╚════██║",
    "╚██████╗╚██████╔╝██████╔╝███████╗╚██████╔╝███████║",
    " ╚═════╝ ╚═════╝ ╚═════╝ ╚══════╝ ╚═════╝ ╚══════╝",
];
const LOGO_WIDTH: usize = 50;
/// Cyan at the top fading to violet at the bottom.
const LOGO_COLORS: [Color; 6] = [
    Color::Rgb(86, 214, 230),
    Color::Rgb(84, 190, 236),
    Color::Rgb(90, 165, 240),
    Color::Rgb(110, 142, 240),
    Color::Rgb(136, 122, 236),
    Color::Rgb(160, 106, 228),
];

fn draw_welcome(frame: &mut Frame, area: Rect) {
    // On the plain background in the rich UI, as the text of a file is.
    let block = inset(Line::default());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    // Single letters: no terminal keeps them, unlike ⌘ and many ⌃ keys.
    let rows: Vec<(&str, char)> = crate::app::LETTERS
        .iter()
        .map(|(c, a)| {
            let label = match a {
                Action::ShowShortcuts => "Keyboard Shortcuts",
                Action::GoToFile => "Go to File",
                Action::CommandPalette => "Show All Commands",
                Action::NewFile => "New File",
                Action::FocusExplorer => "Focus Explorer",
                Action::ToggleExplorer => "Toggle Explorer",
                _ => "Quit",
            };
            (label, *c)
        })
        .collect();
    // The big logo when there is room for it, else the name in one line.
    let big = inner.width as usize >= LOGO_WIDTH + 2 && inner.height as usize >= LOGO.len() + rows.len() + 5;
    let mut lines = Vec::new();
    if big {
        for (row, colour) in LOGO.iter().zip(LOGO_COLORS) {
            lines.push(Line::from(Span::styled(*row, Style::default().fg(colour).add_modifier(Modifier::BOLD))).centered());
        }
    } else {
        lines.push(Line::from(Span::styled("CodeOS", Style::default().fg(theme().accent).add_modifier(Modifier::BOLD))).centered());
    }
    lines.push(Line::from(Span::styled("A code editor for the terminal", Style::default().fg(DIM))).centered());
    lines.push(Line::raw(""));
    for (label, key) in &rows {
        lines.push(
            Line::from(vec![
                Span::styled(format!("{label:<24}"), Style::default().fg(Color::Gray)),
                Span::styled(format!("{key:>6}"), Style::default().fg(theme().accent).add_modifier(Modifier::BOLD)),
            ])
            .centered(),
        );
    }
    let height = lines.len() as u16;
    let width = if big { LOGO_WIDTH as u16 } else { 30 };
    let x = inner.x + inner.width.saturating_sub(width) / 2;
    let y = inner.y + inner.height.saturating_sub(height) / 2;
    let rect = Rect::new(x, y, width.min(inner.width), height.min(inner.height));
    frame.render_widget(Paragraph::new(lines), rect);
}

// ---- Status Bar --------------------------------------------------------------------------

fn draw_status(frame: &mut Frame, app: &App, area: Rect) {
    let dim = Style::default().fg(DIM);
    let mut left = vec![Span::raw(" ")];
    if let Some(vim) = &app.vim {
        let color = match vim.mode {
            crate::vim::Mode::Normal => theme().accent,
            crate::vim::Mode::Insert => Color::Green,
            _ => Color::Magenta,
        };
        left.push(Span::styled(format!(" {} ", vim.mode.label()), Style::default().fg(Color::Black).bg(color).bold()));
        left.push(Span::raw("  "));
        if let Some((reg, _)) = &vim.macro_rec {
            left.push(Span::styled(format!("recording @{reg}"), Style::default().fg(Color::Red).bold()));
            left.push(Span::styled(" · q stops", Style::default().fg(DIM)));
            left.push(Span::raw("  "));
        }
    }
    if let Some(branch) = &app.branch {
        left.push(Span::styled(format!("{} {branch}", app.icons.branch()), Style::default().fg(Color::Magenta)));
        left.push(Span::raw("   "));
    }
    let (errors, warnings) = app.lsp.counts();
    if errors + warnings > 0 {
        left.push(Span::styled(format!("✖ {errors}"), Style::default().fg(if errors > 0 { Color::Red } else { DIM })));
        left.push(Span::styled(format!(" ⚠ {warnings}"), Style::default().fg(if warnings > 0 { Color::Yellow } else { DIM })));
        left.push(Span::raw("   "));
    }
    // The problem under the cursor, when there is no other message.
    let here = app.current().and_then(|e| {
        let c = e.cursor;
        app.file_diagnostics().into_iter().filter(|d| c >= d.0 && c <= d.1).min_by_key(|d| d.2)
    });
    if let Some(message) = &app.message {
        left.push(Span::styled(message.clone(), Style::default().fg(Color::Yellow)));
    } else if let Some((_, _, sev, message)) = here {
        left.push(Span::styled(message.lines().next().unwrap_or("").to_string(), Style::default().fg(severity_color(sev))));
    } else if let Some(e) = app.current() {
        let path = e.file.path.as_deref().map(|p| app.relative(p)).unwrap_or_else(|| e.file.name());
        left.push(Span::styled(path, Style::default().fg(Color::Gray)));
        if e.file.is_dirty() {
            left.push(Span::styled(" ●", Style::default().fg(Color::Yellow)));
        }
    }

    let mut right = Vec::new();
    if let Some(vim) = app.vim.as_ref().filter(|v| !v.pending.is_empty()) {
        right.push(Span::styled(format!("{}   ", vim.pending.replace(' ', "␣").replace(crate::vim::WINDOW, "^W")), Style::default().fg(Color::Yellow)));
    }
    let letters_work = app.tabs.is_empty() || app.focus == Focus::Explorer;
    let vim_normal = app.vim.as_ref().is_some_and(|v| v.mode != crate::vim::Mode::Insert);
    let help_key = if letters_work || vim_normal { "?" } else { "F10" };
    if let Some((text, color)) = app.task_status() {
        right.push(Span::styled(format!("{text}   "), Style::default().fg(color)));
    }
    right.push(Span::styled(format!("{help_key} keys   "), dim));
    if let Some(e) = app.current() {
        let (line, col) = e.line_col(e.display_cursor.unwrap_or(e.cursor));
        if !e.extra.is_empty() {
            right.push(Span::styled(format!("{} cursors   ", e.extra.len() + 1), Style::default().fg(theme().accent)));
        } else if let Some((a, b)) = e.selection() {
            right.push(Span::styled(format!("{} selected   ", b - a), dim));
        }
        right.push(Span::styled(format!("Ln {}, Col {}", line + 1, col + 1), Style::default().fg(Color::Gray)));
        right.push(Span::styled(format!("   {}   ", e.file.indent.label()), dim));
        match (&e.file.path, e.file.language) {
            (Some(p), Some(lang)) => {
                let icon = app.icons.file(p);
                right.push(Span::styled(icon.glyph, Style::default().fg(icon.color)));
                // Python shows its environment: "Python 3.12.4 (.venv)".
                let name = app.python_status().unwrap_or_else(|| lang.name().to_string());
                right.push(Span::styled(format!(" {name} "), Style::default().fg(Color::Gray)));
            }
            _ => right.push(Span::styled("Plain Text ", dim)),
        }
    }
    let mut right_width: u16 = right.iter().map(|s| s.content.width() as u16).sum();
    // A message is read whole: the right side gives way when both do not fit.
    let left_width: usize = left.iter().map(|s| s.content.width()).sum();
    if app.message.is_some() && left_width + right_width as usize > area.width as usize {
        right_width = 0;
    }
    let [l, r] = Layout::horizontal([Constraint::Min(1), Constraint::Length(right_width)]).areas(area);
    frame.render_widget(Paragraph::new(Line::from(left)), l);
    frame.render_widget(Paragraph::new(Line::from(right)), r);
}

// ---- Command Palette ---------------------------------------------------------------------

fn draw_palette(frame: &mut Frame, app: &mut App, main: Rect) {
    let find_status = app.find_status();
    let icons = app.icons;
    let replacing = app.replacing;
    let find_query = app.find_query.clone();
    let Some(p) = app.palette.as_mut() else { return };

    if matches!(p.mode, Mode::Find | Mode::Replace) {
        // A small box in the top right of the Editor, like other editors.
        let replace = p.mode == Mode::Replace;
        let width = 52.min(main.width);
        let rect = Rect::new(main.right().saturating_sub(width + 2), main.y + 2, width, if replace { 5 } else { 3 });
        frame.render_widget(Clear, rect);
        let title = if replace || replacing { "Replace" } else { "Find" };
        let block = popup_card(Line::from(format!(" {} {title} ", icons.search())))
            .title(Line::from(format!(" {find_status} ")).right_aligned());
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        glow(frame, rect);
        margins(frame, rect);
        if replace {
            let [query, input, hint] = Layout::vertical([Constraint::Length(1); 3]).areas(inner);
            frame.render_widget(
                Paragraph::new(Line::from(vec![Span::styled(" Find  ", Style::default().fg(DIM)), Span::raw(find_query)])),
                query,
            );
            draw_input(frame, &p.input, p.cursor, p.mode.placeholder(), input, false);
            frame.render_widget(Paragraph::new(Line::styled(" Enter replace · Alt+Enter replace all · Esc close", Style::default().fg(DIM))), hint);
        } else {
            let placeholder = if replacing { "Find, then Enter for the replacement" } else { p.mode.placeholder() };
            draw_input(frame, &p.input, p.cursor, placeholder, inner, false);
        }
        return;
    }

    // Wide terminals draw a preview of the selected item's file beside the list.
    // A git picker always shows its diff: beside the list, or under it on a narrow screen.
    let stacked = p.mode.git_preview() && frame.area().width < PREVIEW_MIN_WIDTH;
    let wide = p.mode.has_preview() && (frame.area().width >= PREVIEW_MIN_WIDTH || stacked);
    let width = if wide { (main.width * 9 / 10).max(20) } else { 72.min(main.width.saturating_sub(4)).max(20) };
    let rows = if p.mode.has_list() { p.matches.len().clamp(1, 14) as u16 } else { 0 };
    let height = if wide { (main.height * 7 / 10).max(8).min(main.height) } else { (3 + rows + if rows > 0 { 1 } else { 0 }).min(main.height) };
    let rect = Rect::new(main.x + main.width.saturating_sub(width) / 2, main.y + 1, width, height);
    frame.render_widget(Clear, rect);
    let block = popup_card(Line::from(format!(" {} ", p.mode.title())).bold());
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    glow(frame, rect);
    margins(frame, rect);
    draw_input(frame, &p.input, p.cursor, p.mode.placeholder(), Rect { height: 1, ..inner }, p.normal);
    if rows == 0 {
        return;
    }
    let rule = Rect { y: inner.y + 1, height: 1, ..inner };
    if crate::theme::surface().is_none() {
        frame.render_widget(Paragraph::new("─".repeat(rule.width as usize)).style(Style::default().fg(DIM)), rule);
    }
    let body = Rect { y: inner.y + 2, height: inner.height.saturating_sub(2), ..inner };
    let (list, preview) = if stacked {
        let [l, r] = Layout::vertical([Constraint::Percentage(35), Constraint::Percentage(65)]).areas(body);
        (l, Some(r))
    } else if wide {
        let [l, r] = Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)]).areas(body);
        (l, Some(r))
    } else {
        (body, None)
    };
    app.layout.palette_list = list;
    if let Some(area) = preview
        && p.mode.git_preview()
    {
        draw_git_preview(frame, app, area);
    } else if let Some(area) = preview {
        // The selected item's file, read through the cache; the editor is borrowed by field.
        let current = app.tabs.get(app.active);
        let shown = p
            .selected_item()
            .and_then(|item| {
                crate::palette::preview_target(item, current.and_then(|e| e.file.path.as_deref()), |pos| current.map_or(0, |e| e.line_of(pos)))
            });
        draw_preview(frame, &mut app.preview, shown, &app.root, icons, area);
    }
    let p = app.palette.as_mut().unwrap();
    p.reveal_selected(list.height as usize);
    if p.matches.is_empty() {
        frame.render_widget(Paragraph::new(Span::styled("  No matching results", Style::default().fg(DIM))), list);
        return;
    }
    let mut lines = Vec::new();
    for (i, m) in p.matches.iter().enumerate().skip(p.scroll).take(list.height as usize) {
        let item = &p.items[m.item];
        let selected = i == p.selected;
        // Find in Project: a heading per file, its matches under it with line numbers.
        if let crate::palette::Target::Group(path) = &item.target {
            let icon = icons.file(path);
            let (dir, count) = item.detail.split_once('\u{0}').unwrap_or((&item.detail, ""));
            let mut spans = vec![
                Span::raw(" "),
                Span::styled(icon.glyph, Style::default().fg(icon.color)),
                Span::raw(" "),
                Span::styled(item.label.clone(), Style::default().fg(theme().strong).add_modifier(Modifier::BOLD)),
            ];
            if !dir.is_empty() {
                spans.push(Span::styled(format!("  {dir}"), Style::default().fg(DIM)));
            }
            let used: usize = spans.iter().map(|s| s.content.width()).sum();
            let room = (list.width as usize).saturating_sub(used + count.width() + 1);
            spans.push(Span::raw(" ".repeat(room)));
            spans.push(Span::styled(count.to_string(), Style::default().fg(theme().accent)));
            lines.push(Line::from(spans));
            continue;
        }
        if let crate::palette::Target::Location(..) = &item.target
            && matches!(p.mode, Mode::Search | Mode::ProjectReplace)
        {
            let mut spans = vec![Span::styled(format!("  {:>5}  ", item.detail), Style::default().fg(DIM))];
            let room = (list.width as usize).saturating_sub(9);
            for (ci, c) in item.label.chars().enumerate() {
                if spans.iter().map(|s| s.content.width()).sum::<usize>() >= room + 9 {
                    break;
                }
                let style = if m.hits.contains(&ci) {
                    Style::default().fg(theme().accent).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Gray)
                };
                spans.push(Span::styled(c.to_string(), style));
            }
            let mut line = Line::from(spans);
            if selected {
                line = line.style(Style::default().bg(crate::theme::selected()));
            }
            lines.push(line);
            continue;
        }
        let mut spans = vec![Span::raw(" ")];
        if let crate::palette::Target::File(path) | crate::palette::Target::Tab(_, Some(path)) = &item.target {
            let icon = icons.file(path);
            spans.push(Span::styled(icon.glyph, Style::default().fg(icon.color)));
            spans.push(Span::raw(" "));
        }
        // In Go to File the name comes first and its folder after it, dimmed.
        let (label, offset) = match (&item.target, item.label.rfind('/')) {
            (crate::palette::Target::File(_), Some(slash)) => {
                (item.label[slash + 1..].to_string(), item.label[..slash + 1].chars().count())
            }
            _ => (item.label.clone(), 0),
        };
        for (ci, c) in label.chars().enumerate() {
            let hit = m.hits.contains(&(ci + offset));
            let style = if hit {
                Style::default().fg(theme().accent).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme().strong)
            };
            spans.push(Span::styled(c.to_string(), style));
        }
        let used: usize = spans.iter().map(|s| s.content.width()).sum();
        let detail = &item.detail;
        let room = (list.width as usize).saturating_sub(used + 2);
        if !detail.is_empty() && room > 2 {
            let shown: String = if detail.width() > room {
                let tail: String = detail.chars().rev().take(room - 1).collect::<Vec<_>>().into_iter().rev().collect();
                format!("…{tail}")
            } else {
                detail.clone()
            };
            let pad = room - shown.width();
            let detail_on_left = matches!(item.target, crate::palette::Target::File(_));
            if detail_on_left {
                spans.push(Span::raw("  "));
                spans.push(Span::styled(shown, Style::default().fg(DIM)));
            } else {
                spans.push(Span::raw(" ".repeat(pad + 1)));
                spans.push(Span::styled(shown, Style::default().fg(Color::Gray)));
            }
        }
        let mut line = Line::from(spans);
        if selected {
            line = line.style(Style::default().bg(crate::theme::selected()));
        }
        lines.push(line);
    }
    frame.render_widget(Paragraph::new(lines), list);
    // The rich UI marks the whole row, not only its text.
    if crate::theme::surface().is_some() && p.selected >= p.scroll && p.selected - p.scroll < list.height as usize {
        let row = Rect { y: list.y + (p.selected - p.scroll) as u16, height: 1, ..list };
        frame.buffer_mut().set_style(row, Style::default().bg(crate::theme::selected()));
    }
}

/// The width from which the pickers draw a preview pane.
const PREVIEW_MIN_WIDTH: u16 = 110;

/// The picker's preview: the file with line numbers, the target line centered and marked.
fn draw_preview(
    frame: &mut Frame,
    cache: &mut crate::palette::PreviewCache,
    shown: Option<(std::path::PathBuf, Option<usize>)>,
    root: &std::path::Path,
    icons: crate::icons::Icons,
    area: Rect,
) {
    let title = match &shown {
        Some((path, _)) => {
            let icon = icons.file(path);
            let rel = path.strip_prefix(root).unwrap_or(path).to_string_lossy().into_owned();
            Line::from(vec![Span::raw(" "), Span::styled(icon.glyph, Style::default().fg(icon.color)), Span::raw(format!(" {rel} "))])
        }
        None => Line::from(" Preview "),
    };
    let block = inset(title);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let preview = shown.as_ref().and_then(|(path, _)| {
        cache.get(path, |lines| code_lines(lines, crate::syntax::Language::detect(path)))
    });
    let Some(preview) = preview else {
        frame.render_widget(Paragraph::new(Span::styled(" No preview", Style::default().fg(DIM))), inner);
        return;
    };
    let target = shown.as_ref().and_then(|(_, t)| *t);
    let (first, marked) = crate::palette::preview_window(preview.lines.len(), target, inner.height as usize);
    let digits = preview.lines.len().to_string().len();
    let lines: Vec<Line> = preview
        .styled
        .iter()
        .enumerate()
        .skip(first)
        .take(inner.height as usize)
        .map(|(i, styled)| {
            let mut spans = vec![Span::styled(format!(" {:>digits$} ", i + 1), Style::default().fg(DIM))];
            spans.extend(styled.spans.iter().cloned());
            let line = Line::from(spans);
            if marked == Some(i - first) { line.style(Style::default().bg(crate::theme::row())) } else { line }
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

/// A git picker's preview: the selected commit's, branch's or stash's diff (src/gitview.rs).
fn draw_git_preview(frame: &mut Frame, app: &mut App, area: Rect) {
    let shown = app.git_preview();
    let title = shown.as_ref().map_or(" Preview ".to_string(), |(t, _)| t.to_string());
    let block = inset(Line::from(title));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    match shown {
        Some((_, lines)) if !lines.is_empty() => {
            frame.render_widget(Paragraph::new(lines.iter().take(inner.height as usize).cloned().collect::<Vec<_>>()), inner)
        }
        _ => frame.render_widget(Paragraph::new(Span::styled(" No changes", Style::default().fg(DIM))), inner),
    }
}

fn draw_input(frame: &mut Frame, input: &str, cursor: usize, placeholder: &str, area: Rect, normal: bool) {
    // The picker's Normal mode: the input stops taking letters, and says so.
    if normal {
        let prompt = Span::styled(" NORMAL ", Style::default().fg(Color::Black).bg(theme().accent).add_modifier(Modifier::BOLD));
        let rest = if input.is_empty() { placeholder.to_string() } else { input.to_string() };
        let hint = Span::styled(format!("  {rest}   j/k move · Enter open · i type · Esc close"), Style::default().fg(DIM));
        frame.render_widget(Paragraph::new(Line::from(vec![prompt, hint])), area);
        return;
    }
    let prompt = Span::styled(" › ", Style::default().fg(theme().accent));
    let line = if input.is_empty() {
        Line::from(vec![prompt, Span::styled(placeholder.to_string(), Style::default().fg(DIM))])
    } else {
        Line::from(vec![prompt, Span::raw(input.to_string())])
    };
    frame.render_widget(Paragraph::new(line), area);
    let before: String = input.chars().take(cursor).collect();
    let x = (area.x + 3 + before.width() as u16).min(area.right().saturating_sub(1));
    frame.set_cursor_position(Position::new(x, area.y));
}

// ---- Keyboard Shortcuts ------------------------------------------------------------------

fn draw_help(frame: &mut Frame, app: &mut App, area: Rect) {
    let query = app.help.as_ref().map(|h| h.query.clone()).unwrap_or_default();
    let rows = crate::help::filtered(crate::help::rows(app), &query);
    let width = 96.min(area.width.saturating_sub(2)).max(20);
    let height = area.height.saturating_sub(2).max(5);
    let rect = Rect::new(area.x + area.width.saturating_sub(width) / 2, area.y + 1, width, height);
    frame.render_widget(Clear, rect);
    let block = popup_card(Line::from(" Keyboard Shortcuts ").bold())
        .title(Line::from(" type to filter · Esc to close ").right_aligned().fg(DIM));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    glow(frame, rect);
    margins(frame, rect);
    draw_input(frame, &query, query.chars().count(), "Filter: save, cursor, vim, delete ...", Rect { height: 1, ..inner }, false);
    let list = Rect { y: inner.y + 2, height: inner.height.saturating_sub(2), ..inner };

    let visible = list.height as usize;
    let max_scroll = rows.len().saturating_sub(visible);
    let Some(h) = app.help.as_mut() else { return };
    h.scroll = h.scroll.min(max_scroll);
    let scroll = h.scroll;

    let keys_width = 24usize;
    let mut lines = Vec::new();
    if rows.is_empty() {
        lines.push(Line::styled("  Nothing matches", Style::default().fg(DIM)));
    }
    for r in rows.iter().skip(scroll).take(visible) {
        if r.heading {
            lines.push(Line::styled(format!(" {}", r.what), Style::default().fg(theme().accent).add_modifier(Modifier::BOLD)));
        } else {
            let pad = keys_width.saturating_sub(r.keys.width());
            lines.push(Line::from(vec![
                Span::raw("   "),
                Span::styled(r.keys.clone(), Style::default().fg(Color::Yellow)),
                Span::raw(" ".repeat(pad + 1)),
                Span::styled(r.what.clone(), Style::default().fg(Color::Gray)),
            ]));
        }
    }
    frame.render_widget(Paragraph::new(lines), list);
    if rows.len() > visible {
        let mut state = ScrollbarState::new(max_scroll).position(scroll).viewport_content_length(visible);
        let bar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .track_symbol(Some("│"))
            .track_style(Style::default().fg(DIM))
            .thumb_symbol("┃")
            .thumb_style(Style::default().fg(Color::Gray));
        frame.render_stateful_widget(bar, rect.inner(Margin::new(0, 1)), &mut state);
    }
}

/// After Space (or g, z) in vim Normal mode: the keys that can come next, in a small
/// window at the bottom.
fn draw_follow_ups(frame: &mut Frame, key: &str, keys: &[(String, String)], area: Rect) {
    let cell = keys.iter().map(|(k, w)| k.width() + w.width() + 4).max().unwrap_or(10) as u16;
    let inner_width = area.width.saturating_sub(4).max(cell);
    let columns = (inner_width / cell).max(1) as usize;
    let rows = keys.len().div_ceil(columns);
    let height = (rows as u16 + 2).min(area.height);
    let rect = Rect::new(area.x + 1, area.bottom().saturating_sub(height), area.width.saturating_sub(2), height);
    frame.render_widget(Clear, rect);
    let block = popup_card(Line::from(format!(" {key} … ")).bold()).title(Line::from(" Esc to cancel ").right_aligned().fg(DIM));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    glow(frame, rect);
    let mut lines = Vec::new();
    for r in 0..rows {
        let mut spans = Vec::new();
        // Column-major, so the list reads top to bottom.
        for c in 0..columns {
            let Some((k, what)) = keys.get(c * rows + r) else { continue };
            let used = k.width() + what.width() + 3;
            spans.push(Span::raw(" "));
            spans.push(Span::styled(k.clone(), Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)));
            spans.push(Span::styled(" → ", Style::default().fg(DIM)));
            spans.push(Span::styled(what.clone(), Style::default().fg(Color::Gray)));
            spans.push(Span::raw(" ".repeat((cell as usize).saturating_sub(used + 1))));
        }
        lines.push(Line::from(spans));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

/// The completion list under the cursor (above it near the bottom).
/// The Undo Tree panel on the right: a row per state, branches stepped in, the current
/// state filled.
fn draw_undo_tree(frame: &mut Frame, app: &App, area: Rect) {
    let Some(p) = &app.undo_tree else { return };
    let width = 52.min(area.width / 2).max(24);
    let rect = Rect::new(area.right() - width, area.y, width, area.height);
    frame.render_widget(Clear, rect);
    let block = popup_card(Line::from(" Undo Tree ")).title_bottom(Line::from(" j k  Enter keep  Esc back ").right_aligned().fg(DIM));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    margins(frame, rect);
    let height = inner.height as usize;
    let first = p.selected.saturating_sub(height.saturating_sub(1));
    let lines: Vec<Line> = p
        .rows
        .iter()
        .enumerate()
        .skip(first)
        .take(height)
        .map(|(i, r)| {
            let marker = if r.current { "●" } else { "○" };
            let line = Line::from(vec![
                Span::styled("│ ".repeat(r.depth), Style::default().fg(DIM)),
                Span::styled(format!("{marker} "), Style::default().fg(if r.current { theme().accent } else { DIM })),
                Span::styled(format!("{:>3} ", r.seq), Style::default().fg(DIM)),
                Span::styled(format!("{:>7}  ", r.age), Style::default().fg(Color::Gray)),
                Span::styled(r.summary.clone(), Style::default().fg(theme().strong)),
            ]);
            if i == p.selected { line.style(Style::default().bg(crate::theme::selected())) } else { line }
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

/// z=: the suggestions for a misspelled word, numbered, under the cursor.
fn draw_spell(frame: &mut Frame, app: &App, area: Rect) {
    let Some(p) = &app.spell.popup else { return };
    let Some(at) = app.layout.cursor else { return };
    let width = (p.items.iter().map(|i| i.width()).max().unwrap_or(0) + 7).max(p.word.width() + 6).min(area.width as usize) as u16;
    let height = p.items.len() as u16 + 2;
    let below = area.bottom().saturating_sub(at.y + 1);
    let y = if below >= height { at.y + 1 } else { at.y.saturating_sub(height) };
    let x = at.x.min(area.right().saturating_sub(width)).max(area.x);
    let rect = Rect::new(x, y, width, height);
    frame.render_widget(Clear, rect);
    let block = popup_card(Line::from(format!(" {} ", p.word))).title(Line::from(" Esc ").right_aligned().fg(DIM));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let lines: Vec<Line> = p
        .items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let line = Line::from(vec![Span::styled(format!(" {} ", i + 1), Style::default().fg(theme().accent)), Span::styled(item.clone(), Style::default().fg(theme().strong))]);
            if i == p.selected { line.style(Style::default().bg(crate::theme::selected())) } else { line }
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

fn draw_completion(frame: &mut Frame, app: &App, area: Rect) {
    use crate::completion::Completion;
    let Some(list) = &app.completion else { return };
    let Some(at) = app.layout.cursor else { return };
    let visible = list.shown.len().min(10);
    if visible == 0 {
        return;
    }
    // Keep the selected row in view.
    let first = list.selected.saturating_sub(visible - 1);
    let rows: Vec<(String, &str, String)> = list.shown[first..first + visible]
        .iter()
        .map(|&i| {
            let item = &list.items[i];
            (Completion::label(item), Completion::kind(item), item["detail"].as_str().unwrap_or("").lines().next().unwrap_or("").to_string())
        })
        .collect();
    let label_width = rows.iter().map(|r| r.0.width()).max().unwrap_or(0).min(40);
    let detail_width = rows.iter().map(|r| r.2.width()).max().unwrap_or(0).min(30);
    let width = ((label_width + 12 + detail_width + 4) as u16).min(area.width.saturating_sub(2)).max(20);
    let height = visible as u16 + 2;
    let below = area.bottom().saturating_sub(at.y + 1);
    let y = if below >= height { at.y + 1 } else { at.y.saturating_sub(height) };
    let typed = app.current().map_or(0, |e| e.cursor.saturating_sub(list.start)) as u16;
    let x = at.x.saturating_sub(typed + 2).min(area.right().saturating_sub(width)).max(area.x);
    let rect = Rect::new(x, y, width, height);
    frame.render_widget(Clear, rect);
    let title = format!(" {} of {} ", list.selected + 1, list.shown.len());
    let block = popup_card(Line::from("")).title(Line::from(title).right_aligned().fg(DIM));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let room = inner.width as usize;
    let lines: Vec<Line> = rows
        .into_iter()
        .enumerate()
        .map(|(n, (label, kind, detail))| {
            let label: String = label.chars().take(label_width).collect();
            let mut spans = vec![
                Span::raw(" "),
                Span::styled(format!("{label:<label_width$}"), Style::default().fg(theme().strong)),
                Span::styled(format!("  {kind:<10}"), Style::default().fg(theme().accent)),
            ];
            let used: usize = spans.iter().map(|s| s.content.width()).sum();
            if room > used + 2 {
                let detail: String = detail.chars().take(room - used - 1).collect();
                spans.push(Span::styled(detail, Style::default().fg(DIM)));
            }
            let line = Line::from(spans);
            if first + n == list.selected { line.style(Style::default().bg(crate::theme::selected())) } else { line }
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

// ---- Terminal ------------------------------------------------------------------------------

fn draw_terminal(frame: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == Focus::Terminal && app.palette.is_none();
    let key = app.keymap.shortcut_label(crate::keymap::Action::ToggleTerminal);
    // The title is a tab row: "Terminal  1 zsh │ 2 cargo  +", clickable.
    let mut spans = vec![Span::styled(" Terminal  ", Style::default().fg(theme().strong).bold())];
    let mut x = area.x + 1 + 11;
    app.layout.terminal_tabs.clear();
    let names: Vec<String> = app.terminals.iter().map(|t| t.name()).collect();
    for (i, name) in names.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(" │ ", Style::default().fg(DIM)));
            x += 3;
        }
        let label = format!("{} {name}", i + 1);
        let w = label.width() as u16;
        let style = if i == app.terminal_active { Style::default().fg(theme().accent).bold() } else { Style::default().fg(DIM) };
        spans.push(Span::styled(label, style));
        app.layout.terminal_tabs.push((Rect::new(x, area.y, w, 1), Some(i)));
        x += w;
    }
    spans.push(Span::styled("  +", Style::default().fg(theme().accent)));
    app.layout.terminal_tabs.push((Rect::new(x + 2, area.y, 1, 1), None));
    spans.push(Span::styled(format!("  {key} hide · Esc editor "), Style::default().fg(DIM)));
    let block = card(Line::from(spans), focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.layout.terminal = inner;
    let Some(t) = app.terminals.get_mut(app.terminal_active) else { return };
    if let Some(at) = draw_screen(frame, t, inner, focused, crate::theme::surface()) {
        app.layout.cursor = Some(at);
    }
}

/// lazygit's floating window over everything (src/lazygit.rs).
fn draw_float(frame: &mut Frame, app: &mut App) {
    let area = crate::lazygit::float_rect(frame.area());
    let Some(t) = app.gitv.float.as_mut() else { return };
    frame.render_widget(Clear, area);
    let block = popup_card(Line::from(" lazygit ").bold()).title(Line::from(" q quits and closes it ").right_aligned().fg(DIM));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    glow(frame, area);
    margins(frame, area);
    draw_screen(frame, t, inner, true, crate::theme::raised());
}

/// A terminal's screen in `inner`, sized to it, on the `panel` color in the rich UI; the
/// cursor's place when it is shown there.
fn draw_screen(frame: &mut Frame, t: &mut crate::terminal::Terminal, inner: Rect, focused: bool, panel: Option<Color>) -> Option<Position> {
    t.resize(inner.height, inner.width);
    let Ok(parser) = t.parser.lock() else { return None };
    let screen = parser.screen();
    let mut lines = Vec::with_capacity(inner.height as usize);
    for row in 0..inner.height {
        let mut spans: Vec<Span> = Vec::new();
        let mut run = String::new();
        let mut run_style = Style::default();
        for col in 0..inner.width {
            let Some(cell) = screen.cell(row, col) else { break };
            if cell.is_wide_continuation() {
                continue;
            }
            let (mut fg, mut bg) = (crate::terminal::color(cell.fgcolor()), crate::terminal::color(cell.bgcolor()));
            if cell.inverse() {
                std::mem::swap(&mut fg, &mut bg);
                if fg == Color::Reset {
                    fg = Color::Black;
                }
                if bg == Color::Reset {
                    bg = theme().strong;
                }
            }
            let mut style = Style::default().fg(fg).bg(bg);
            if cell.bold() {
                style = style.add_modifier(Modifier::BOLD);
            }
            if cell.dim() {
                style = style.add_modifier(Modifier::DIM);
            }
            if cell.italic() {
                style = style.add_modifier(Modifier::ITALIC);
            }
            if cell.underline() {
                style = style.add_modifier(Modifier::UNDERLINED);
            }
            if style != run_style && !run.is_empty() {
                spans.push(Span::styled(std::mem::take(&mut run), run_style));
            }
            run_style = style;
            run.push_str(if cell.has_contents() { cell.contents() } else { " " });
        }
        if !run.is_empty() {
            spans.push(Span::styled(run, run_style));
        }
        lines.push(Line::from(spans));
    }
    frame.render_widget(Paragraph::new(lines), inner);
    // The program's own background is the panel's.
    if let Some(panel) = panel {
        for at in inner.intersection(frame.area()).positions() {
            let cell = &mut frame.buffer_mut()[at];
            if cell.bg == Color::Reset {
                cell.set_bg(panel);
            }
        }
    }
    if focused && !screen.hide_cursor() && screen.scrollback() == 0 {
        let (r, c) = screen.cursor_position();
        if r < inner.height && c < inner.width {
            frame.set_cursor_position(Position::new(inner.x + c, inner.y + r));
            return Some(Position::new(inner.x + c, inner.y + r));
        }
    }
    None
}

/// Keeps `row` inside a view of `height` rows that starts at `*scroll`, but only when the row
/// or the height changed since the last call (`*shown` remembers them): a list scrolled away
/// from its selected row with the mouse wheel stays where the wheel put it.
pub fn follow(scroll: &mut usize, shown: &mut Option<(usize, usize)>, row: usize, height: usize) {
    if *shown == Some((row, height)) {
        return;
    }
    *shown = Some((row, height));
    if row < *scroll {
        *scroll = row;
    } else if height > 0 && row >= *scroll + height {
        *scroll = row + 1 - height;
    }
}

/// A wheel step on a list of `len` rows shown `height` at a time: the new first row, which
/// stops where the last row reaches the bottom.
pub fn wheel_scroll(scroll: usize, lines: isize, len: usize, height: usize) -> usize {
    (scroll as isize + lines).clamp(0, len.saturating_sub(height) as isize) as usize
}

/// The Test Results panel: the run's output, newest at the bottom, and how it ended.
fn draw_test_results(frame: &mut Frame, app: &mut App, area: Rect) {
    use crate::testrun::Status;
    let focused = app.focus == Focus::TestResults && app.palette.is_none();
    let Some(run) = &app.test else { return };
    let (badge, color) = match run.status {
        Status::Running => ("running".to_string(), Color::Yellow),
        Status::Passed => ("passed".to_string(), Color::Green),
        Status::Failed(code) => (format!("failed (exit {code})"), Color::Red),
    };
    let title = Line::from(vec![
        Span::styled(" Test Results ", Style::default().fg(theme().strong).bold()),
        Span::styled(format!("{} ", run.label), Style::default().fg(Color::Gray)),
        Span::styled(format!(" {badge} "), Style::default().fg(Color::Black).bg(color).bold()),
        Span::raw(" "),
    ]);
    let hint = if focused { " j k scroll · g G top, bottom · Esc editor · q close " } else { " Esc close · F7 run · Ctrl+F7 rerun · click or Ctrl+W j to scroll " };
    let block = card(title, focused).title(Line::from(hint).right_aligned().fg(DIM));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let height = inner.height as usize;
    // Lines can arrive or the panel shrink since the last scroll: keep the top line in range.
    let scroll = run.scroll.min(run.lines.len().saturating_sub(height));
    let end = run.lines.len().saturating_sub(scroll);
    let start = end.saturating_sub(height);
    let lines: Vec<Line> = run.lines[start..end]
        .iter()
        .map(|l| {
            let lower = l.to_lowercase();
            let style = if l.starts_with("$ ") {
                Style::default().fg(theme().accent)
            } else if reports_failure(&lower) {
                Style::default().fg(Color::Red)
            } else if lower.contains(" ok") || lower.contains("pass") {
                Style::default().fg(Color::Green)
            } else {
                Style::default().fg(Color::Gray)
            };
            Line::styled(format!(" {l}"), style)
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);    app.layout.test = inner;
}

/// The Debug panel: state, call stack, variables and the program's output.
fn draw_debug(frame: &mut Frame, app: &mut App, area: Rect) {
    use crate::debug::State;
    let Some(d) = &app.debug else { return };
    let (badge, color) = match &d.state {
        State::Building => ("building".to_string(), Color::Yellow),
        State::Starting => ("starting".to_string(), Color::Yellow),
        State::Running => ("running".to_string(), Color::Green),
        State::Stopped { reason, .. } => (format!("paused: {reason}"), Color::Yellow),
        State::Ended(why) => (format!("ended: {why}"), Color::Gray),
    };
    let title = Line::from(vec![
        Span::styled(" Debug ", Style::default().fg(theme().strong).bold()),
        Span::styled(format!("{} ", d.label), Style::default().fg(Color::Gray)),
        Span::styled(format!(" {badge} "), Style::default().fg(Color::Black).bg(color).bold()),
        Span::raw(" "),
    ]);
    let hint = if d.is_live() { " F5 continue · F10 over · F11 into · Shift+F11 out · Shift+F5 stop " } else { " Esc close · F5 debug again " };
    let block = card(title, false).title(Line::from(hint).right_aligned().fg(DIM));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let [stack, vars, out] = Layout::horizontal([Constraint::Percentage(30), Constraint::Percentage(35), Constraint::Percentage(35)]).areas(inner);
    let heading = |t: &str| Line::styled(format!(" {t}"), Style::default().fg(DIM).bold());

    // Call stack: function and file:line, the selected frame marked.
    let mut lines = vec![heading("CALL STACK")];
    let mut rows = Vec::new();
    let [stack_at, vars_at, out_at] = d.scroll;
    for (n, (i, f)) in d.frames.iter().enumerate().skip(stack_at).take(stack.height.saturating_sub(1) as usize).enumerate() {
        let place = f.path.as_ref().map(|p| format!("{}:{}", p.file_name().unwrap_or_default().to_string_lossy(), f.line + 1)).unwrap_or_default();
        let selected = i == d.frame;
        let style = if selected { Style::default().fg(theme().strong).bg(crate::theme::selected()) } else { Style::default().fg(Color::Gray) };
        lines.push(Line::from(vec![
            Span::styled(if selected { " ▶ " } else { "   " }, Style::default().fg(Color::Yellow)),
            Span::styled(f.name.clone(), style),
            Span::styled(format!("  {place}"), Style::default().fg(DIM)),
        ]));
        rows.push((Rect::new(stack.x, stack.y + 1 + n as u16, stack.width, 1), i));
    }
    frame.render_widget(Paragraph::new(lines), stack);

    // Variables of the selected frame.
    let mut lines = vec![heading("VARIABLES")];
    for (name, value, ty) in d.variables.iter().skip(vars_at).take(vars.height.saturating_sub(1) as usize) {
        let mut spans = vec![
            Span::styled(format!(" {name}"), Style::default().fg(theme().accent)),
            Span::styled(" = ", Style::default().fg(DIM)),
            Span::styled(value.replace('\n', " "), Style::default().fg(theme().strong)),
        ];
        if !ty.is_empty() {
            spans.push(Span::styled(format!("  {ty}"), Style::default().fg(DIM)));
        }
        lines.push(Line::from(spans));
    }
    if d.variables.is_empty() && matches!(d.state, State::Running) {
        lines.push(Line::styled(" (running)", Style::default().fg(DIM)));
    }
    frame.render_widget(Paragraph::new(lines), vars);

    // Output, newest at the bottom.
    let room = out.height.saturating_sub(1) as usize;
    let mut lines = vec![heading("OUTPUT")];
    let end = d.output.len().saturating_sub(out_at);
    let start = end.saturating_sub(room);
    lines.extend(d.output[start..end].iter().map(|l| Line::styled(format!(" {l}"), Style::default().fg(Color::Gray))));
    frame.render_widget(Paragraph::new(lines), out);
    app.layout.frames = rows;
    // Below each column's heading: what the wheel scrolls.
    let body = |r: Rect| Rect { y: r.y + 1, height: r.height.saturating_sub(1), ..r };
    app.layout.debug = [body(stack), body(vars), body(out)];
}

/// Parameter hints: the call's signature above the cursor, the current parameter lit.
fn draw_signature(frame: &mut Frame, app: &App, area: Rect) {
    let Some(sig) = &app.signature else { return };
    let Some(at) = app.layout.cursor else { return };
    let room = area.width.saturating_sub(4) as usize;
    let label: String = sig.label.chars().take(room).collect();
    let mut spans = vec![Span::raw(" ")];
    match sig.active.filter(|(s, e)| s < e && *e <= label.len() && label.is_char_boundary(*s) && label.is_char_boundary(*e)) {
        Some((s, e)) => {
            spans.push(Span::styled(label[..s].to_string(), Style::default().fg(Color::Gray)));
            spans.push(Span::styled(label[s..e].to_string(), Style::default().fg(theme().accent).bold().underlined()));
            spans.push(Span::styled(label[e..].to_string(), Style::default().fg(Color::Gray)));
        }
        None => spans.push(Span::styled(label.clone(), Style::default().fg(Color::Gray))),
    }
    let mut lines = vec![Line::from(spans)];
    if !sig.doc.is_empty() {
        let doc: String = sig.doc.chars().take(room).collect();
        lines.push(Line::styled(format!(" {doc}"), Style::default().fg(DIM)));
    }
    let width = (lines.iter().map(|l| l.width()).max().unwrap_or(0) as u16 + 3).min(area.width);
    let height = lines.len() as u16 + 2;
    // Above the cursor, so the completion list below stays visible.
    let y = if at.y >= area.y + height { at.y - height } else { at.y + 1 };
    let x = at.x.saturating_sub(2).min(area.right().saturating_sub(width)).max(area.x);
    let rect = Rect::new(x, y, width, height);
    frame.render_widget(Clear, rect);
    let mut block = card(Line::from(""), false);
    if let Some(raised) = crate::theme::raised() {
        block = block.style(Style::default().bg(raised));
    }
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    frame.render_widget(Paragraph::new(lines), inner);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The screen of a project with one open file, and its cells.
    fn rich_screen(app: &mut App) -> (String, ratatui::buffer::Buffer) {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(130, 24)).unwrap();
        term.draw(|f| draw(f, app)).unwrap();
        let buf = term.backend().buffer().clone();
        let text = (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>()).collect::<Vec<_>>().join("\n");
        (text, buf)
    }

    fn rich_app(name: &str) -> App {
        let dir = std::env::temp_dir().join(format!("codeos-rich-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.go"), "package a\n").unwrap();
        let file = dir.join("a.go");
        let mut app = App::new(dir, Some(file), crate::keymap::Keymap::defaults(), Vec::new(), crate::config::Config::for_tests());
        app.show_explorer = true;
        app
    }

    #[test]
    fn the_rich_ui_switches_on_and_off_while_running() {
        // spec: surfaces.AC-001
        // spec: surfaces.AC-002
        // spec: surfaces.AC-003
        crate::theme::TEST_GROUND.set(Some((30, 30, 46)));
        let mut app = rich_app("switch");
        let (simple, _) = rich_screen(&mut app);
        assert!(simple.contains('╭'), "{simple}");
        app.run(Action::ToggleRichUi);
        assert_eq!(app.message.as_deref(), Some("UI style: rich (saved)"));
        assert!(app.palette.is_none());
        let (rich, buf) = rich_screen(&mut app);
        assert!(!rich.contains(['╭', '│', '╰']), "{rich}");
        assert!(rich.contains("a.go") && rich.contains("package a"), "{rich}");
        // The Explorer is a surface, the text stands on the plain background.
        assert_eq!(Some(buf[(1, 3)].bg), crate::theme::surface());
        assert_eq!(buf[(app.layout.text.x + 2, app.layout.text.y)].bg, Color::Reset);
        // A plain column stands between the Explorer and what is beside it.
        assert_eq!(buf[(app.layout.explorer_edge.x, 3)].bg, Color::Reset);
        app.run(Action::ToggleRichUi);
        // As it was, but for the status bar's message.
        let panels = |s: &str| s.rsplit_once('\n').unwrap().0.to_string();
        assert_eq!(panels(&rich_screen(&mut app).0), panels(&simple));
    }

    #[test]
    fn a_pop_up_in_the_rich_ui_marks_the_selected_row_and_ends_in_a_glow() {
        // spec: surfaces.AC-004
        crate::theme::TEST_GROUND.set(Some((255, 255, 255)));
        crate::theme::set_rich(true);
        let mut app = rich_app("popup");
        app.run(Action::GoToFile);
        let (text, buf) = rich_screen(&mut app);
        assert!(text.contains("Go to File") && !text.contains(['╭', '─']), "{text}");
        assert!(text.contains('▄'), "{text}");
        let list = app.layout.palette_list;
        assert_eq!(buf[(list.right() - 1, list.y)].bg, crate::theme::selected());
        assert_ne!(Some(crate::theme::selected()), crate::theme::surface());
    }

    #[test]
    fn panes_and_pop_ups_that_touch_in_the_rich_ui_stand_apart() {
        for ground in [(255, 255, 255), (30, 30, 46)] {
            crate::theme::TEST_GROUND.set(Some(ground));
            crate::theme::set_rich(true);
            let (surface, raised) = (crate::theme::surface(), crate::theme::raised());
            assert!(surface != raised && Some(crate::theme::selected()) != raised);

            // spec: surfaces.AC-006
            // The welcome screen is plain and without a title; a pop-up over it and the
            // Explorer has its own shade and a plain column at each side.
            let mut app = rich_app("apart");
            app.tabs.clear();
            let (text, buf) = rich_screen(&mut app);
            assert!(!text.contains("Welcome"), "{text}");
            assert_eq!(buf[(60, 2)].bg, Color::Reset);
            app.run(Action::ShowShortcuts);
            let (text, buf) = rich_screen(&mut app);
            let row = text.lines().nth(3).unwrap();
            assert_eq!(row.chars().count(), 130);
            let left = (0..130).find(|&x| Some(buf[(x, 3)].bg) == raised).unwrap();
            assert_eq!(Some(buf[(0, 3)].bg), surface);
            assert_eq!((buf[(left - 1, 3)].bg, buf[(left - 1, 3)].symbol()), (Color::Reset, " "));

            // spec: surfaces.AC-007
            // Two splits have a line between them; the Explorer goes down to the status bar.
            let mut app = rich_app("splits");
            app.run(Action::SplitEditor);
            let (_, buf) = rich_screen(&mut app);
            assert_eq!(app.layout.panes.len(), 2);
            let line = app.layout.panes[0].0.right() - 1;
            assert!((3..20).all(|y| Some(buf[(line, y)].bg) == raised));
            assert_eq!((Some(buf[(1, 22)].bg), buf[(1, 22)].symbol()), (surface, " "));
        }
    }

    #[test]
    fn the_rich_ui_without_a_known_background_stays_cards_and_says_why() {
        // spec: surfaces.AC-005
        let mut app = rich_app("unknown");
        app.run(Action::ToggleRichUi);
        assert!(app.message.as_deref().unwrap().contains("does not tell its background"), "{:?}", app.message);
        assert!(rich_screen(&mut app).0.contains('╭'));
    }

    #[test]
    fn a_frame_is_shown_at_once_with_the_cursor_hidden_until_its_place() {
        use ratatui::{Terminal, TerminalOptions, Viewport, backend::CrosstermBackend};
        let viewport = Viewport::Fixed(Rect::new(0, 0, 20, 5));
        let mut out = Vec::new();
        let mut term = Terminal::with_options(CrosstermBackend::new(&mut out), TerminalOptions { viewport }).unwrap();
        draw_at_once(&mut term, |f| {
            f.render_widget(Paragraph::new("one\n\ntwo"), f.area());
            f.set_cursor_position(Position::new(4, 1));
        })
        .unwrap();
        drop(term);
        let out = String::from_utf8(out).unwrap();
        assert!(out.starts_with("\x1b[?2026h\x1b[?25l"), "{out:?}");
        assert!(out.ends_with("\x1b[?25h\x1b[2;5H\x1b[?2026l"), "{out:?}");
        assert_eq!(out.matches("\x1b[?25h").count(), 1, "{out:?}");
    }

    #[test]
    fn a_passing_summary_is_not_a_failure() {
        assert!(!reports_failure("test result: ok. 1 passed; 0 failed; 0 ignored"));
        assert!(reports_failure("test result: failed. 0 passed; 1 failed"));
        assert!(reports_failure("tests: 10 failed, 2 passed"));
        assert!(reports_failure("--- fail: testretry (0.00s)"));
        assert!(reports_failure("thread 'x' panicked at src/csv.rs:9:5"));
        assert!(!reports_failure("ok  \tgithub.com/x/y\t0.01s"));
    }

    #[test]
    fn the_explorer_scrolls_sideways_to_a_long_name() {
        use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
        let dir = std::env::temp_dir().join(format!("codeos-side-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let long = format!("{}_end.go", "customer_submission".repeat(4));
        std::fs::write(dir.join("a.go"), "").unwrap();
        std::fs::write(dir.join(&long), "").unwrap();
        let mut app = App::new(dir.clone(), None, crate::keymap::Keymap::defaults(), Vec::new(), crate::config::Config::for_tests());
        app.show_explorer = true;
        app.focus = Focus::Explorer;
        let screen = |app: &mut App| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 12)).unwrap();
            term.draw(|f| draw(f, app)).unwrap();
            let buf = term.backend().buffer().clone();
            (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>().join("\n")
        };
        // On a.go nothing moves; on the long name the panel follows it to its end.
        screen(&mut app);
        assert_eq!(app.side_left, 0);
        let row = app.explorer.rows.iter().position(|r| r.name == long).unwrap();
        app.explorer.selected = row;
        assert!(screen(&mut app).contains("_end.go"));
        assert!(app.side_left > 0);
        // zh goes back to the start, zl forward again.
        let before = app.side_left;
        app.handle(Event::Key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE)));
        app.handle(Event::Key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE)));
        screen(&mut app);
        assert!(app.side_left < before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_blank_line_keeps_the_guides_around_it() {
        let mut file = crate::file::File::untitled();
        file.text = ropey::Rope::from_str("fn a() {\n    if x {\n        b();\n\n        c();\n    }\n\n}\n\nfn d() {}\n");
        file.indent = crate::file::Indent::Spaces(4);
        let editor = Editor::new(file);
        let shown = |line: usize| render_line(&editor, line, 0, 40, &[], None).spans.iter().map(|s| s.content.to_string()).collect::<String>();
        // Between two lines at 8 columns: guides at 0 and 4.
        assert_eq!(shown(3), "│   │   ");
        // Between `}` at 4 and `}` at 0: none, like the closing line below it.
        assert_eq!(shown(6), "");
        // Between two top-level definitions: none.
        assert_eq!(shown(8), "");
        assert_eq!(shown(2), "│   │   b();");
    }

    #[test]
    fn hover_code_keeps_tab_indentation() {
        let lines = markdown_lines("```go\ntype T struct {\n\tName string\n\tAge\tint\n}\n```", None);
        let text: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        assert_eq!(text, ["type T struct {", "    Name string", "    Age int", "}"]);
    }

    #[test]
    fn hover_markdown_highlights_code_and_drops_markers() {
        let text = "```rust\ncore::option\n```\n\n```rust\npub enum Option<T> {\n    None,\n}\n```\n\n---\n\nThe `Option` type. See [the module level documentation](https://doc.rust-lang.org/x.html) for more.";
        let lines = markdown_lines(text, None);
        let plain: Vec<String> = lines.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect();
        assert!(!plain.iter().any(|l| l.contains("```")), "{plain:?}");
        assert!(plain.iter().any(|l| l.starts_with("─")));
        let prose = plain.last().unwrap();
        assert!(prose.contains("the module level documentation") && !prose.contains("https://"), "{prose}");
        // `pub` in the code block has the keyword's color, not plain text.
        let code = lines.iter().find(|l| l.spans.iter().any(|s| s.content == "pub")).expect("pub span");
        let pub_span = code.spans.iter().find(|s| s.content == "pub").unwrap();
        assert_ne!(pub_span.style, Style::default());
    }

    #[test]
    fn inline_diagnostic_fits_or_truncates() {
        assert_eq!(inline_diagnostic("oops", 20).as_deref(), Some("  ● oops"));
        // Only the first line of the message.
        assert_eq!(inline_diagnostic("oops\nmore", 20).as_deref(), Some("  ● oops"));
        // Exactly fitting stays whole; one column less gets the ellipsis.
        assert_eq!(inline_diagnostic("abcdef", 10).as_deref(), Some("  ● abcdef"));
        assert_eq!(inline_diagnostic("abcdef", 9).as_deref(), Some("  ● abcd…"));
        // Wide characters count two columns.
        assert_eq!(inline_diagnostic("漢字漢字", 9).as_deref(), Some("  ● 漢字…"));
        // No room for the marker and one character plus the ellipsis: nothing.
        assert_eq!(inline_diagnostic("abcdef", 5), None);
        assert_eq!(inline_diagnostic("abcdef", 0), None);
        assert_eq!(inline_diagnostic("", 30), None);
    }
}
