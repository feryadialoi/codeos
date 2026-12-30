//! The quickfix list, as in vim: places (file, line, column, text) to step through and to run
//! a command at. Filled from Find in Project and the other location pickers (⌃Q), from the
//! diagnostics (`:cdiag`), and by `:grep` / `:vimgrep`. `:copen` shows it in a panel under
//! the editors; `:cnext`, `]q` and the rest move through it; `:cdo` and `:cfdo` run an ex
//! command at each entry or once in each file, one undo step per file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::{App, Focus};
use crate::keymap::Chord;
use crate::palette::Target;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    /// 0-based line.
    pub line: usize,
    /// 0-based column, in characters.
    pub col: usize,
    pub text: String,
}

#[derive(Default)]
pub struct Quickfix {
    /// The selected row and height the view last followed (`ui::follow`).
    pub shown: Option<(usize, usize)>,
    pub entries: Vec<Entry>,
    /// The current entry, which :cnext moves from.
    pub index: usize,
    /// What filled the list (`:grep foo`), shown in the panel's title.
    pub title: String,
    /// The panel is shown.
    pub open: bool,
    /// The panel's selected row and its first row on screen.
    pub selected: usize,
    pub scroll: usize,
}

/// The most entries a search puts in the list.
const LIMIT: usize = 10_000;

/// The column in characters of `col`, which counts UTF-8 bytes (or UTF-16 units) in `line`.
pub fn char_col(line: &str, col: usize, utf8: bool) -> usize {
    let mut units = 0;
    for (i, c) in line.chars().enumerate() {
        if units >= col {
            return i;
        }
        units += if utf8 { c.len_utf8() } else { c.len_utf16() };
    }
    line.chars().count()
}

/// Every line of the project's files that `re` matches, the first match of each.
pub fn grep(root: &Path, re: &regex::Regex) -> Vec<Entry> {
    let walker = ignore::WalkBuilder::new(root).hidden(false).require_git(false).filter_entry(|e| e.file_name() != ".git").build();
    let mut out = Vec::new();
    for entry in walker.flatten() {
        if !entry.file_type().is_some_and(|t| t.is_file()) || entry.metadata().is_ok_and(|m| m.len() > 2_000_000) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(entry.path()) else { continue };
        for (n, line) in text.lines().enumerate() {
            let Some(m) = re.find(line) else { continue };
            out.push(Entry { path: entry.path().to_path_buf(), line: n, col: line[..m.start()].chars().count(), text: line.trim().to_string() });
            if out.len() >= LIMIT {
                return out;
            }
        }
    }
    out.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    out
}

/// `:grep pat` and `:vimgrep /pat/[g] [files]`: the pattern, its delimiters and quotes off.
pub fn grep_pattern(args: &str, vimgrep: bool) -> Option<String> {
    let a = args.trim();
    if a.is_empty() {
        return None;
    }
    let first = a.chars().next()?;
    if vimgrep && !first.is_alphanumeric() && first != '\\' && first != '"' {
        let body = &a[first.len_utf8()..];
        let end = body.find(first).unwrap_or(body.len());
        return Some(body[..end].to_string()).filter(|p| !p.is_empty());
    }
    if let Some(q @ ('"' | '\'')) = a.chars().next()
        && let Some(end) = a[1..].find(q)
    {
        return Some(a[1..1 + end].to_string());
    }
    // vimgrep's bare word ends at the first space; :grep takes the whole line.
    Some(if vimgrep { a.split_whitespace().next()?.to_string() } else { a.to_string() })
}

/// The quickfix commands' names, as vim abbreviates them, by what they do.
#[derive(Debug, PartialEq, Clone, Copy)]
enum Cmd {
    Open,
    Close,
    Next,
    Prev,
    First,
    Last,
    Go,
    Do,
    FDo,
    Grep,
    VimGrep,
    Diag,
}

/// Whether `name` is `min` or a longer prefix of `min + tail`, as ex.rs reads names.
fn is(name: &str, min: &str, tail: &str) -> bool {
    name.starts_with(min) && format!("{min}{tail}").starts_with(name)
}

fn command(name: &str) -> Option<Cmd> {
    Some(match name {
        n if is(n, "cope", "n") => Cmd::Open,
        n if is(n, "ccl", "ose") => Cmd::Close,
        n if is(n, "cn", "ext") => Cmd::Next,
        n if is(n, "cp", "revious") || is(n, "cN", "ext") => Cmd::Prev,
        n if is(n, "cfir", "st") || is(n, "cr", "ewind") => Cmd::First,
        n if is(n, "cla", "st") => Cmd::Last,
        "cc" => Cmd::Go,
        "cdo" => Cmd::Do,
        "cfdo" => Cmd::FDo,
        n if is(n, "gr", "ep") => Cmd::Grep,
        n if is(n, "vim", "grep") => Cmd::VimGrep,
        "cdiag" => Cmd::Diag,
        _ => return None,
    })
}

impl App {
    /// The text of `line` in `path`: the open editor's, else the file's on disk.
    fn quickfix_line(&self, path: &Path, line: usize, disk: &mut HashMap<PathBuf, Vec<String>>) -> String {
        if let Some(e) = self.tabs.iter().find(|e| e.file.path.as_deref() == Some(path)) {
            return if line < e.line_count() { e.line_text(line) } else { String::new() };
        }
        let lines = disk
            .entry(path.to_path_buf())
            .or_insert_with(|| std::fs::read_to_string(path).map(|t| t.lines().map(String::from).collect()).unwrap_or_default());
        lines.get(line).cloned().unwrap_or_default()
    }

    /// Makes `entries` the quickfix list, from its first entry, and says so.
    pub fn quickfix_set(&mut self, entries: Vec<Entry>, title: &str) {
        let n = entries.len();
        self.quickfix = crate::quickfix::Quickfix { entries, title: title.to_string(), open: self.quickfix.open, ..Default::default() };
        self.message = Some(match n {
            0 => format!("Quickfix: nothing found for {title}"),
            1 => "Quickfix: 1 entry (:copen lists it, ]q steps)".into(),
            n => format!("Quickfix: {n} entries (:copen lists them, ]q / [q step)"),
        });
    }

    /// ⌃Q in a picker: its places (search matches, references, problems) become the list.
    pub fn quickfix_from_picker(&mut self) {
        let Some(p) = self.palette.as_ref() else { return };
        let title = match p.mode {
            crate::palette::Mode::Search => format!("Find in Project: {}", p.input),
            mode => mode.title().to_string(),
        };
        let current = self.current().and_then(|e| e.file.path.clone());
        // Each place's column: LSP units (UTF-8 or UTF-16) to convert, or None for characters.
        let places: Vec<(PathBuf, usize, usize, Option<bool>)> = p
            .matches
            .iter()
            .filter_map(|m| match &p.items[m.item].target {
                Target::Location(path, at, utf8) => {
                    let n = |k: &str| at[k].as_u64().unwrap_or(0) as usize;
                    Some((path.clone(), n("line"), n("character"), Some(*utf8)))
                }
                Target::Position(pos) => {
                    let e = self.current()?;
                    let line = e.line_of(*pos);
                    Some((current.clone()?, line, pos - e.line_start(line), None))
                }
                _ => None,
            })
            .collect();
        if places.is_empty() {
            self.message = Some("Nothing here goes to the quickfix list (it takes places in files)".into());
            return;
        }
        let mut disk = HashMap::new();
        let entries: Vec<Entry> = places
            .into_iter()
            .map(|(path, line, col, utf8)| {
                let text = self.quickfix_line(&path, line, &mut disk);
                let col = match utf8 {
                    Some(utf8) => char_col(&text, col, utf8),
                    None => col,
                };
                Entry { path, line, col, text: text.trim().to_string() }
            })
            .collect();
        self.palette = None;
        self.quickfix_set(entries, &title);
    }

    /// `:cdiag`: every diagnostic of every file, errors first within a file's lines.
    pub fn quickfix_from_diagnostics(&mut self) {
        let mut found: Vec<(PathBuf, crate::lsp::Diagnostic)> =
            self.lsp.diagnostics.iter().flat_map(|(p, list)| list.iter().map(move |d| (p.clone(), d.clone()))).collect();
        found.sort_by_key(|(p, d)| (p.clone(), d.start["line"].as_u64(), d.severity));
        let mut disk = HashMap::new();
        let entries = found
            .into_iter()
            .map(|(path, d)| {
                let utf8 = self.lsp.servers.values().find(|s| s.versions.contains_key(&path)).is_some_and(|s| s.utf8);
                let line = d.start["line"].as_u64().unwrap_or(0) as usize;
                let text = self.quickfix_line(&path, line, &mut disk);
                let col = char_col(&text, d.start["character"].as_u64().unwrap_or(0) as usize, utf8);
                let mark = match d.severity {
                    1 => "error",
                    2 => "warning",
                    3 => "info",
                    _ => "hint",
                };
                Entry { path, line, col, text: format!("{mark}: {}", d.message.lines().next().unwrap_or("")) }
            })
            .collect();
        self.quickfix_set(entries, "Diagnostics");
    }

    /// Opens entry `i`'s file at its place, and makes it the current entry.
    pub fn quickfix_go(&mut self, i: usize) {
        let Some(entry) = self.quickfix.entries.get(i).cloned() else {
            self.message = Some("E42: No Errors".into());
            return;
        };
        self.quickfix.index = i;
        self.quickfix.selected = i;
        self.open(&entry.path);
        if let Some(e) = self.editor() {
            e.go_to_line(entry.line, entry.col);
        }
        self.follow_cursor = true;
        let n = self.quickfix.entries.len();
        self.message = Some(format!("({} of {n}) {}", i + 1, entry.text));
    }

    /// :cnext (`step` 1) and :cprev (-1), `count` times; stops at the ends as vim does.
    pub fn quickfix_step(&mut self, forward: bool, count: usize) {
        let n = self.quickfix.entries.len();
        if n == 0 {
            self.message = Some("E42: No Errors".into());
            return;
        }
        let at = self.quickfix.index;
        if (forward && at + 1 >= n) || (!forward && at == 0) {
            self.message = Some("E553: No more items".into());
            return;
        }
        let next = if forward { (at + count.max(1)).min(n - 1) } else { at.saturating_sub(count.max(1)) };
        self.quickfix_go(next);
    }

    /// The quickfix ex commands: `:copen :cclose :cnext :cprev :cfirst :clast :cc N :cdo :cfdo
    /// :grep :vimgrep :cdiag`. None when `cmd` is not one of them.
    pub(crate) fn quickfix_ex(&mut self, cmd: &str) -> Option<bool> {
        let cmd = cmd.trim_start();
        let end = cmd.find(|c: char| !c.is_alphabetic()).unwrap_or(cmd.len());
        let (name, args) = cmd.split_at(end);
        let which = command(name)?;
        let args = args.strip_prefix('!').unwrap_or(args);
        let count = args.trim().parse::<usize>().ok();
        match which {
            Cmd::Open => {
                self.quickfix.open = true;
                self.quickfix.selected = self.quickfix.index;
                self.focus = Focus::Quickfix;
            }
            Cmd::Close => {
                self.quickfix.open = false;
                if self.focus == Focus::Quickfix {
                    self.focus = Focus::Editor;
                }
            }
            Cmd::Next => self.quickfix_step(true, count.unwrap_or(1)),
            Cmd::Prev => self.quickfix_step(false, count.unwrap_or(1)),
            Cmd::First => self.quickfix_go(count.map_or(0, |c| c.saturating_sub(1))),
            Cmd::Last => self.quickfix_go(count.map_or(self.quickfix.entries.len().saturating_sub(1), |c| c.saturating_sub(1))),
            Cmd::Go => self.quickfix_go(count.map_or(self.quickfix.index, |c| c.saturating_sub(1))),
            Cmd::Do | Cmd::FDo => self.quickfix_do(args.trim(), which == Cmd::FDo),
            Cmd::Grep | Cmd::VimGrep => {
                let Some(pat) = grep_pattern(args, which == Cmd::VimGrep) else {
                    self.message = Some("E471: Argument required".into());
                    return Some(true);
                };
                match crate::substitute::pattern(&pat, false) {
                    Ok(re) => {
                        let entries = grep(&self.root, &re);
                        self.quickfix_set(entries, &format!(":{name} {pat}"));
                        if !self.quickfix.entries.is_empty() {
                            self.quickfix_go(0);
                            let n = self.quickfix.entries.len();
                            self.message = Some(format!("Quickfix: {n} matches for {pat} (:copen lists them, ]q / [q step)"));
                        }
                    }
                    Err(e) => self.message = Some(format!("Bad pattern {pat}: {e}")),
                }
            }
            Cmd::Diag => self.quickfix_from_diagnostics(),
        }
        Some(true)
    }

    /// :cdo (each entry) and :cfdo (each file once): `cmd` runs as if typed after `:`, with
    /// the cursor on the entry. Each file's changes undo as one step. Entries keep their
    /// place while earlier ones in the file add or remove lines.
    fn quickfix_do(&mut self, cmd: &str, per_file: bool) {
        if cmd.is_empty() {
            self.message = Some("E471: Argument required".into());
            return;
        }
        if self.quickfix.entries.is_empty() {
            self.message = Some("E42: No Errors".into());
            return;
        }
        // The files in the order the list first names them, each with its entries.
        let mut files: Vec<(PathBuf, Vec<usize>)> = Vec::new();
        for (i, e) in self.quickfix.entries.iter().enumerate() {
            match files.iter_mut().find(|f| f.0 == e.path) {
                Some(f) => f.1.push(i),
                None => files.push((e.path.clone(), vec![i])),
            }
        }
        let mut runs = 0;
        // Each command is not its own undo step: the file's steps fold into one below. A :g
        // inside would need the marks this uses, so it says so instead (E147).
        self.ex.in_global = true;
        for (path, list) in &files {
            let list: Vec<usize> = if per_file { vec![list[0]] } else { list.clone() };
            self.open(path);
            let Some(e) = self.editor() else { continue };
            if e.file.path.as_deref() != Some(path.as_path()) {
                continue;
            }
            let depth = e.file.undo_depth();
            let entries: Vec<Entry> = list.iter().map(|&i| self.quickfix.entries[i].clone()).collect();
            let Some(e) = self.editor() else { continue };
            e.tracked = entries
                .iter()
                .map(|q| {
                    let line = q.line.min(e.line_count().saturating_sub(1));
                    (e.line_start(line) + q.col).min(e.line_end(line))
                })
                .collect();
            for (k, &i) in list.iter().enumerate() {
                let Some(e) = self.editor() else { break };
                let Some(at) = e.tracked.get(k).copied().filter(|&p| p != usize::MAX) else { continue };
                e.set_cursor(at);
                self.quickfix.index = i;
                self.ex_command(cmd);
                self.palette = None;
                runs += 1;
            }
            if let Some(e) = self.editor() {
                e.tracked.clear();
                e.file.collapse_undo(depth);
            }
        }
        self.ex.in_global = false;
        self.follow_cursor = true;
        // A vim error from the command (E486: Pattern not found ...) stays on screen.
        if !self.message.as_deref().is_some_and(|m| m.starts_with('E') && m[1..].starts_with(|c: char| c.is_ascii_digit())) {
            let name = if per_file { "cfdo" } else { "cdo" };
            self.message = Some(format!(":{name} {cmd}: ran {runs} times in {} files", files.len()));
        }
    }

    /// Keys in the quickfix panel: j/k move, Enter opens, q closes, Esc back to the file.
    pub fn quickfix_key(&mut self, chord: Chord) -> bool {
        use ratatui::crossterm::event::KeyCode;
        let n = self.quickfix.entries.len();
        let qf = &mut self.quickfix;
        let shift = chord.mods == crate::keymap::SHIFT;
        if chord.mods != 0 && !shift {
            return false;
        }
        match chord.key {
            KeyCode::Char('j') | KeyCode::Down if !shift => qf.selected = (qf.selected + 1).min(n.saturating_sub(1)),
            KeyCode::Char('k') | KeyCode::Up if !shift => qf.selected = qf.selected.saturating_sub(1),
            KeyCode::Char('g') if shift => qf.selected = n.saturating_sub(1),
            KeyCode::Char('g') => qf.selected = 0,
            KeyCode::Enter | KeyCode::Char('l') if !shift => {
                let i = qf.selected;
                self.quickfix_go(i);
            }
            KeyCode::Char('q') if !shift => {
                qf.open = false;
                self.focus = Focus::Editor;
            }
            KeyCode::Esc => self.focus = Focus::Editor,
            _ => return false,
        }
        true
    }

    /// A click on a row of the panel opens that entry.
    pub fn quickfix_click(&mut self, row: u16) -> bool {
        let area = self.layout.quickfix;
        if area.height == 0 || row < area.y || row >= area.bottom() {
            return false;
        }
        let i = self.quickfix.scroll + (row - area.y) as usize;
        if i < self.quickfix.entries.len() {
            self.quickfix_go(i);
        } else {
            self.focus = Focus::Quickfix;
        }
        true
    }
}

/// The quickfix panel: one row per entry, `path:line:col  text`, the current entry marked.
pub fn draw(frame: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == Focus::Quickfix && app.palette.is_none();
    let qf = &mut app.quickfix;
    let n = qf.entries.len();
    let title = Line::from(vec![
        Span::styled(" Quickfix ", Style::default().fg(crate::theme::theme().strong).bold()),
        Span::styled(format!("{} ", qf.title), Style::default().fg(Color::Gray)),
        Span::styled(format!("({n}) "), Style::default().fg(crate::theme::theme().accent)),
    ]);
    let block = crate::ui::card(title, focused).title(Line::from(" ⏎ open · ]q [q step · q close ").right_aligned().fg(crate::ui::DIM));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.layout.quickfix = inner;
    let height = inner.height as usize;
    let qf = &mut app.quickfix;
    qf.selected = qf.selected.min(n.saturating_sub(1));
    crate::ui::follow(&mut qf.scroll, &mut qf.shown, qf.selected, height);
    if n == 0 {
        frame.render_widget(Paragraph::new(Span::styled("  The list is empty: :grep, :cdiag, or Ctrl+Q in Find in Project", Style::default().fg(crate::ui::DIM))), inner);
        return;
    }
    let root = app.root.clone();
    let lines: Vec<Line> = qf
        .entries
        .iter()
        .enumerate()
        .skip(qf.scroll)
        .take(height)
        .map(|(i, e)| {
            let rel = e.path.strip_prefix(&root).unwrap_or(&e.path).to_string_lossy().into_owned();
            let current = i == qf.index;
            let mut line = Line::from(vec![
                Span::styled(if current { " ▶ " } else { "   " }, Style::default().fg(crate::theme::theme().accent)),
                Span::styled(rel, Style::default().fg(Color::Cyan)),
                Span::styled(format!(":{}:{}", e.line + 1, e.col + 1), Style::default().fg(crate::ui::DIM)),
                Span::raw("  "),
                Span::styled(e.text.clone(), if current { Style::default().add_modifier(Modifier::BOLD) } else { Style::default().fg(Color::Gray) }),
            ]);
            if i == qf.selected && focused {
                line = line.style(Style::default().bg(crate::theme::selected()));
            }
            line
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project folder with `files`, opened in vim mode on the first one.
    fn app(files: &[(&str, &str)]) -> App {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("codeos-qf-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let dir = dir.canonicalize().unwrap();
        let first = dir.join(files[0].0);
        let mut a = App::new(dir, Some(first), crate::keymap::Keymap::defaults(), Vec::new(), crate::config::Config::for_tests());
        a.clipboard = crate::clipboard::Clipboard::memory();
        a
    }

    fn text_of(a: &App, name: &str) -> String {
        let e = a.tabs.iter().find(|e| e.file.path.as_ref().is_some_and(|p| p.ends_with(name))).unwrap();
        e.file.text.to_string()
    }

    fn cursor_line(a: &App) -> (String, usize) {
        let e = a.current().unwrap();
        (e.file.name(), e.line_of(e.cursor))
    }

    #[test]
    fn grep_fills_the_list_and_q_brackets_step_through_it() {
        let mut a = app(&[("a.go", "one\nfoo two\nfoo\n"), ("b.go", "x foo\n")]);
        a.ex_command("grep foo");
        assert_eq!(a.quickfix.entries.len(), 3);
        assert_eq!(a.quickfix.entries[0].col, 0);
        assert_eq!(a.quickfix.entries[2].col, 2);
        // :grep goes to the first match.
        assert_eq!(cursor_line(&a), ("a.go".into(), 1));
        a.vim_feed("]q");
        assert_eq!(cursor_line(&a), ("a.go".into(), 2));
        a.vim_feed("]q");
        assert_eq!(cursor_line(&a), ("b.go".into(), 0));
        assert_eq!(a.current().unwrap().cursor, 2);
        a.vim_feed("]q");
        assert_eq!(a.message.as_deref(), Some("E553: No more items"));
        a.vim_feed("2[q");
        assert_eq!(cursor_line(&a), ("a.go".into(), 1));
        a.ex_command("clast");
        assert_eq!(a.quickfix.index, 2);
        a.ex_command("cfirst");
        assert_eq!(a.quickfix.index, 0);
        a.ex_command("copen");
        assert!(a.quickfix.open && a.focus == Focus::Quickfix);
        a.ex_command("cclose");
        assert!(!a.quickfix.open && a.focus == Focus::Editor);
    }

    #[test]
    fn cdo_changes_each_entry_and_undoes_per_file() {
        let mut a = app(&[("a.go", "foo foo\nbar\nfoo\n"), ("b.go", "foo\n")]);
        a.ex_command("vimgrep /foo/");
        a.ex_command("cdo s/foo/X/");
        assert_eq!(text_of(&a, "a.go"), "X foo\nbar\nX\n");
        assert_eq!(text_of(&a, "b.go"), "X\n");
        // One undo in a.go takes back both of its changes.
        a.ex_command("e a.go");
        a.vim_feed("u");
        assert_eq!(text_of(&a, "a.go"), "foo foo\nbar\nfoo\n");
        assert_eq!(text_of(&a, "b.go"), "X\n");
    }

    #[test]
    fn cdo_keeps_later_entries_in_place_when_lines_are_added() {
        let mut a = app(&[("a.go", "foo\nbar\nfoo\n")]);
        a.ex_command("grep foo");
        a.ex_command("cdo normal Onew");
        assert_eq!(text_of(&a, "a.go"), "new\nfoo\nbar\nnew\nfoo\n");
    }

    #[test]
    fn cfdo_runs_once_per_file() {
        let mut a = app(&[("a.go", "foo\nfoo\n"), ("b.go", "foo\n")]);
        a.ex_command("grep foo");
        a.ex_command("cfdo normal Itop");
        assert_eq!(text_of(&a, "a.go"), "topfoo\nfoo\n");
        assert_eq!(text_of(&a, "b.go"), "topfoo\n");
    }

    #[test]
    fn ctrl_q_sends_find_in_project_results() {
        let mut a = app(&[("a.go", "héllo foo\n")]);
        // Find in Project with foo typed.
        let items = crate::palette::search_project(&a.root, "foo", 2000);
        a.search_query = "foo".into();
        a.palette = Some(crate::palette::Palette::new(crate::palette::Mode::Search, items, "foo".into()));
        a.quickfix_from_picker();
        assert!(a.palette.is_none());
        assert_eq!(a.quickfix.entries.len(), 1);
        // The match's byte column became a character column.
        assert_eq!(a.quickfix.entries[0].col, 6);
        assert_eq!(a.quickfix.entries[0].text, "héllo foo");
    }

    #[test]
    fn char_col_counts_bytes_or_utf16_units() {
        assert_eq!(char_col("héllo", 3, true), 2);
        assert_eq!(char_col("héllo", 2, false), 2);
        assert_eq!(char_col("ab", 10, true), 2);
    }

    #[test]
    fn grep_pattern_reads_delimiters_and_quotes() {
        assert_eq!(grep_pattern("/foo bar/g **/*.go", true).as_deref(), Some("foo bar"));
        assert_eq!(grep_pattern("foo *.go", true).as_deref(), Some("foo"));
        assert_eq!(grep_pattern("\"two words\"", false).as_deref(), Some("two words"));
        assert_eq!(grep_pattern("two words", false).as_deref(), Some("two words"));
        assert_eq!(grep_pattern("  ", false), None);
    }

    #[test]
    fn command_names_abbreviate_as_in_vim() {
        assert_eq!(command("cn"), Some(Cmd::Next));
        assert_eq!(command("cnext"), Some(Cmd::Next));
        assert_eq!(command("cp"), Some(Cmd::Prev));
        assert_eq!(command("cprev"), Some(Cmd::Prev));
        assert_eq!(command("copen"), Some(Cmd::Open));
        assert_eq!(command("ccl"), Some(Cmd::Close));
        assert_eq!(command("cfirst"), Some(Cmd::First));
        assert_eq!(command("clast"), Some(Cmd::Last));
        assert_eq!(command("vimgrep"), Some(Cmd::VimGrep));
        assert_eq!(command("grep"), Some(Cmd::Grep));
        // :co is :copy, :c is :change; neither is ours.
        assert_eq!(command("co"), None);
        assert_eq!(command("c"), None);
    }
}
