//! A file's symbols as a tree, for the Outline panel (`Space E`, as aerial) and the
//! breadcrumbs over the text (as dropbar / navic). The tree comes from the language server's
//! documentSymbol, or from tree-sitter until one answers (or when none does). Function
//! literals passed to a call with a string first (`HandleFunc("POST /tasks", func ...)`,
//! `t.Run("name", ...)`, `describe("x", () => ...)`) are named by that string, since servers
//! leave them out.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use ratatui::Frame;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ropey::Rope;
use serde_json::{Value, json};

use crate::app::{App, Focus};
use crate::keymap::{Chord, SHIFT};
use crate::lsp::{self, Pending};
use crate::palette::{Item, Mode, Palette, Target};
use crate::syntax::Language;

/// One symbol, its places as character indexes in the file.
#[derive(Clone, Debug, PartialEq)]
pub struct Sym {
    pub name: String,
    /// function, method, struct, closure ...
    pub kind: String,
    pub start: usize,
    pub end: usize,
    /// Where its name is, where a jump goes.
    pub at: usize,
    pub depth: usize,
    pub parent: Option<usize>,
    pub has_children: bool,
}

/// A file's symbols in file order, each after its parent (pre-order).
pub struct FileSymbols {
    pub revision: u64,
    pub from_lsp: bool,
    pub list: Vec<Sym>,
}

#[derive(Default)]
pub struct Outline {
    pub open: bool,
    /// The selected row, as an index into the symbols, and the first row on screen.
    pub selected: Option<usize>,
    pub scroll: usize,
    /// The marked row and height the view last followed (`ui::follow`).
    pub shown: Option<(usize, usize)>,
    /// Folded symbols, by their name path (`Store/Create`), so a fold outlives edits.
    pub folded: HashSet<String>,
    /// A `z` typed in the panel, waiting for `a`.
    pending_z: bool,
    /// The symbol indexes of the rows last drawn, for clicks and moves.
    pub rows: Vec<usize>,
}

/// A symbol before nesting: name, kind, range and name position, as character indexes.
type Raw = (String, String, usize, usize, usize);

/// Nests symbols by their ranges: each goes under the innermost one that holds it.
pub fn nest(mut raw: Vec<Raw>) -> Vec<Sym> {
    raw.sort_by(|a, b| a.2.cmp(&b.2).then(b.3.cmp(&a.3)));
    raw.dedup_by(|a, b| a.0 == b.0 && a.2 == b.2 && a.3 == b.3);
    let mut out: Vec<Sym> = Vec::with_capacity(raw.len());
    let mut stack: Vec<usize> = Vec::new();
    for (name, kind, start, end, at) in raw {
        while let Some(&top) = stack.last() {
            if out[top].start <= start && end <= out[top].end {
                break;
            }
            stack.pop();
        }
        let parent = stack.last().copied();
        if let Some(p) = parent {
            out[p].has_children = true;
        }
        out.push(Sym { name, kind, start, end, at, depth: stack.len(), parent, has_children: false });
        stack.push(out.len() - 1);
    }
    out
}

/// The symbols holding `pos`, outermost first.
pub fn chain(list: &[Sym], pos: usize) -> Vec<usize> {
    let Some(mut i) = list.iter().rposition(|s| s.start <= pos && pos <= s.end) else { return Vec::new() };
    // The last one in file order that holds it is the innermost; its parents hold it too.
    let mut out = vec![i];
    while let Some(p) = list[i].parent {
        out.push(p);
        i = p;
    }
    out.reverse();
    out
}

/// A symbol's name path, `Outer/Inner`, which names it across edits.
pub fn key(list: &[Sym], i: usize) -> String {
    let mut parts = vec![list[i].name.as_str()];
    let mut at = i;
    while let Some(p) = list[at].parent {
        parts.push(&list[p].name);
        at = p;
    }
    parts.reverse();
    parts.join("/")
}

/// The rows shown: every symbol but those inside a folded one.
pub fn visible(list: &[Sym], folded: &HashSet<String>) -> Vec<usize> {
    let mut out = Vec::new();
    let mut hide_below: Option<usize> = None;
    for (i, s) in list.iter().enumerate() {
        if let Some(d) = hide_below {
            if s.depth > d {
                continue;
            }
            hide_below = None;
        }
        out.push(i);
        if s.has_children && folded.contains(&key(list, i)) {
            hide_below = Some(s.depth);
        }
    }
    out
}

/// The symbols of a documentSymbol answer (nested DocumentSymbol or flat SymbolInformation).
fn from_lsp(result: &Value, text: &Rope, utf8: bool) -> Vec<Raw> {
    fn walk(list: &Value, text: &Rope, utf8: bool, out: &mut Vec<Raw>) {
        for s in list.as_array().into_iter().flatten() {
            let name = s["name"].as_str().unwrap_or("").to_string();
            let range = if s["location"].is_object() { &s["location"]["range"] } else { &s["range"] };
            let sel = if s["selectionRange"].is_object() { &s["selectionRange"]["start"] } else { &range["start"] };
            let pos = |v: &Value| lsp::from_position(text, v, utf8);
            out.push((name, crate::query::kind_name(&s["kind"]).to_string(), pos(&range["start"]), pos(&range["end"]), pos(sel)));
            walk(&s["children"], text, utf8, out);
        }
    }
    let mut out = Vec::new();
    walk(result, text, utf8, &mut out);
    out
}

/// Function literals given to a call whose arguments start with a string: named by it.
fn named_closures(language: Language, tree: &tree_sitter::Tree, source: &str) -> Vec<(String, usize, usize)> {
    let (closures, strings): (&[&str], &[&str]) = match language {
        Language::Go => (&["func_literal"], &["interpreted_string_literal", "raw_string_literal"]),
        Language::JavaScript | Language::TypeScript | Language::Tsx => (&["arrow_function", "function_expression", "function"], &["string", "template_string"]),
        Language::Rust => (&["closure_expression"], &["string_literal", "raw_string_literal"]),
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    let mut cursor = tree.walk();
    'walk: loop {
        let node = cursor.node();
        if closures.contains(&node.kind())
            && let Some(args) = node.parent().filter(|p| matches!(p.kind(), "argument_list" | "arguments"))
            && let Some(first) = args.named_child(0).filter(|f| strings.contains(&f.kind()))
        {
            let raw = &source[first.byte_range()];
            let name = raw.trim_start_matches('r').trim_matches(|c| matches!(c, '"' | '\'' | '`' | '#'));
            if !name.is_empty() && !name.contains('\n') {
                out.push((name.to_string(), node.start_byte(), node.end_byte()));
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                break 'walk;
            }
        }
    }
    out
}

/// The symbols tree-sitter finds: definitions, and the named closures.
fn from_tree(language: Language, tree: &tree_sitter::Tree, text: &Rope) -> Vec<Raw> {
    let source = text.to_string();
    let c = |b: usize| text.byte_to_char(b.min(text.len_bytes()));
    let mut out: Vec<Raw> =
        crate::syntax::definitions(language, tree, source.as_bytes()).into_iter().map(|(name, kind, r, at)| (name, kind, c(r.start), c(r.end), c(at))).collect();
    out.extend(closures_of(language, tree, text, &source));
    out
}

/// The symbols of a language colored by a lexer, which has no tree (Robot Framework, Gherkin).
fn from_lexer(language: Language, text: &Rope) -> Vec<Raw> {
    let source = text.to_string();
    let c = |b: usize| text.byte_to_char(b.min(text.len_bytes()));
    let found = crate::syntax::lexed_definitions(language, source.as_bytes()).unwrap_or_default();
    found.into_iter().map(|(name, kind, r, at)| (name, kind, c(r.start), c(r.end), c(at))).collect()
}

fn closures_of(language: Language, tree: &tree_sitter::Tree, text: &Rope, source: &str) -> Vec<Raw> {
    let c = |b: usize| text.byte_to_char(b.min(text.len_bytes()));
    named_closures(language, tree, source).into_iter().map(|(name, a, b)| (name, "closure".to_string(), c(a), c(b), c(a))).collect()
}

impl App {
    /// The language server of `path`'s language when it answers documentSymbol.
    fn symbol_server(&mut self, language: Language) -> Option<&mut crate::lsp::Server> {
        let spec = lsp::spec_for(language)?;
        let server = self.lsp.servers.get_mut(spec.name)?;
        let cap = &server.capabilities["documentSymbolProvider"];
        (server.ready && !cap.is_null() && *cap != Value::Bool(false)).then_some(server)
    }

    /// Keeps the symbols of the files on screen up to date while the Outline or the
    /// breadcrumbs show: asks the language server again after an edit (at most every 250 ms),
    /// and uses tree-sitter until a server has answered once.
    pub fn symbols_sync(&mut self) {
        if !self.outline.open && !self.breadcrumbs {
            return;
        }
        let shown: Vec<usize> = self.panes.clone();
        for i in shown {
            let Some(e) = self.tabs.get(i) else { continue };
            let (Some(path), Some(language)) = (e.file.path.clone(), e.file.language) else { continue };
            let revision = e.file.revision();
            let cached = self.symbols.get(&path).map(|c| (c.revision, c.from_lsp));
            if cached == Some((revision, true)) {
                continue;
            }
            let lsp_on = self.lsp.enabled;
            let asked = self.symbols_asked.get(&path).copied();
            let mut asking = false;
            if lsp_on && let Some(server) = self.symbol_server(language) {
                asking = true;
                let fresh = server.versions.get(&path).map(|v| v.1) == Some(revision);
                let due = asked.is_none_or(|(r, at)| r != revision && at.elapsed() >= std::time::Duration::from_millis(250));
                if fresh && due {
                    server.request(
                        "textDocument/documentSymbol",
                        json!({ "textDocument": { "uri": lsp::path_to_uri(&path) } }),
                        Pending::DocumentSymbol { path: path.clone(), revision },
                    );
                    self.symbols_asked.insert(path.clone(), (revision, std::time::Instant::now()));
                }
            }
            // A server's last answer stays until its next one; tree-sitter fills in before that.
            if cached.is_some_and(|c| c.0 == revision || (c.1 && asking)) {
                continue;
            }
            let Some(e) = self.tabs.get_mut(i) else { continue };
            let text = e.file.text.clone();
            let raw = match e.file.tree() {
                Some(tree) => from_tree(language, tree, &text),
                None => from_lexer(language, &text),
            };
            self.symbols.insert(path, FileSymbols { revision, from_lsp: false, list: nest(raw) });
        }
    }

    /// The server's documentSymbol answer for `path` at `revision`.
    pub(crate) fn on_document_symbols(&mut self, result: &Value, utf8: bool, path: &Path, revision: u64) {
        let Some(e) = self.tabs.iter_mut().find(|e| e.file.path.as_deref() == Some(path)) else { return };
        if e.file.revision() != revision {
            return;
        }
        let text = e.file.text.clone();
        let mut raw = from_lsp(result, &text, utf8);
        if let (Some(language), Some(tree)) = (e.file.language, e.file.tree()) {
            let source = text.to_string();
            let closures = closures_of(language, tree, &text, &source);
            let new: Vec<Raw> = closures.into_iter().filter(|c| !raw.iter().any(|r| r.2 == c.2 && r.3 == c.3)).collect();
            raw.extend(new);
        }
        self.symbols.insert(path.to_path_buf(), FileSymbols { revision, from_lsp: true, list: nest(raw) });
    }

    /// The current file's symbols, when known.
    fn current_symbols(&self) -> Option<&FileSymbols> {
        self.symbols.get(self.current()?.file.path.as_ref()?)
    }

    /// Space E: shows the Outline beside the editors and focuses it; hides it when shown.
    pub fn toggle_outline(&mut self) {
        if self.outline.open {
            self.outline.open = false;
            if self.focus == Focus::Outline {
                self.focus = Focus::Editor;
            }
            return;
        }
        if self.tabs.is_empty() {
            self.message = Some("Open a file to see its outline".into());
            return;
        }
        self.outline.open = true;
        self.outline.selected = None;
        self.focus = Focus::Outline;
        self.symbols_sync();
    }

    /// The symbol under the cursor, the innermost.
    pub fn current_symbol(&self) -> Option<usize> {
        let e = self.current()?;
        chain(&self.current_symbols()?.list, e.cursor).last().copied()
    }

    /// Moves the cursor to symbol `i`'s name.
    fn outline_jump(&mut self, i: usize) {
        let Some(at) = self.current_symbols().and_then(|s| s.list.get(i)).map(|s| s.at) else { return };
        if let Some(e) = self.editor() {
            let at = at.min(e.len());
            e.place(at, false);
        }
        self.follow_cursor = true;
    }

    /// Keys in the Outline: j/k move, Enter jumps, za folds, h closes (or goes up), l opens,
    /// q hides it, Esc goes back to the file.
    pub fn outline_key(&mut self, chord: Chord) -> bool {
        if chord.mods != 0 && chord.mods != SHIFT {
            return false;
        }
        let Some(list) = self.current_symbols().map(|s| s.list.clone()) else {
            if matches!(chord.key, KeyCode::Esc | KeyCode::Char('q')) {
                self.focus = Focus::Editor;
                self.outline.open = chord.key == KeyCode::Esc;
                return true;
            }
            return false;
        };
        let rows = visible(&list, &self.outline.folded);
        let here = self.outline.selected.or_else(|| self.current_symbol());
        let at = here.and_then(|s| rows.iter().position(|&r| r == s)).unwrap_or(0);
        let z = std::mem::take(&mut self.outline.pending_z);
        let select = |o: &mut Outline, row: usize| o.selected = rows.get(row).copied();
        match chord.key {
            KeyCode::Char('j') | KeyCode::Down => select(&mut self.outline, (at + 1).min(rows.len().saturating_sub(1))),
            KeyCode::Char('k') | KeyCode::Up => select(&mut self.outline, at.saturating_sub(1)),
            KeyCode::Char('g') if chord.mods == SHIFT => select(&mut self.outline, rows.len().saturating_sub(1)),
            KeyCode::Char('g') => select(&mut self.outline, 0),
            KeyCode::Enter | KeyCode::Char('o') => {
                if let Some(&i) = rows.get(at) {
                    self.outline_jump(i);
                    self.outline.selected = None;
                    self.focus = Focus::Editor;
                }
            }
            KeyCode::Char('z') => self.outline.pending_z = true,
            KeyCode::Char('a') if z => {
                if let Some(&i) = rows.get(at).filter(|&&i| list[i].has_children) {
                    let k = key(&list, i);
                    if !self.outline.folded.remove(&k) {
                        self.outline.folded.insert(k);
                    }
                    self.outline.selected = Some(i);
                }
            }
            KeyCode::Char('h') | KeyCode::Left => {
                let Some(&i) = rows.get(at) else { return true };
                let k = key(&list, i);
                if list[i].has_children && !self.outline.folded.contains(&k) {
                    self.outline.folded.insert(k);
                    self.outline.selected = Some(i);
                } else if let Some(p) = list[i].parent {
                    self.outline.selected = Some(p);
                }
            }
            KeyCode::Char('l') | KeyCode::Right => {
                let Some(&i) = rows.get(at) else { return true };
                if !self.outline.folded.remove(&key(&list, i)) && list[i].has_children {
                    self.outline.selected = Some(i + 1);
                } else {
                    self.outline.selected = Some(i);
                }
            }
            KeyCode::Char('q') => {
                self.outline.open = false;
                self.focus = Focus::Editor;
            }
            KeyCode::Esc => {
                self.outline.selected = None;
                self.focus = Focus::Editor;
            }
            _ => return false,
        }
        true
    }

    /// A click on the Outline: the row's symbol, jumped to.
    pub fn outline_click(&mut self, row: u16) {
        let area = self.layout.outline;
        let i = self.outline.scroll + (row.saturating_sub(area.y)) as usize;
        if let Some(&s) = self.outline.rows.get(i) {
            self.outline_jump(s);
            self.outline.selected = None;
            self.focus = Focus::Editor;
        }
    }

    // ---- breadcrumbs ------------------------------------------------------------------

    /// The breadcrumbs of tab `tab`: its path's folders and name, then the symbols around
    /// its cursor.
    pub fn crumbs(&self, tab: usize) -> Vec<Crumb> {
        let Some(e) = self.tabs.get(tab) else { return Vec::new() };
        let mut out = Vec::new();
        match e.file.path.as_deref() {
            Some(path) => {
                let rel = path.strip_prefix(&self.root).unwrap_or(path);
                let mut at = self.root.clone();
                let parts: Vec<_> = rel.components().collect();
                for (k, part) in parts.iter().enumerate() {
                    at.push(part);
                    let text = part.as_os_str().to_string_lossy().into_owned();
                    out.push(if k + 1 == parts.len() { Crumb::File(text, at.clone()) } else { Crumb::Dir(text, at.clone()) });
                }
                if let Some(symbols) = self.symbols.get(path) {
                    for i in chain(&symbols.list, e.cursor) {
                        out.push(Crumb::Sym(i, symbols.list[i].name.clone(), symbols.list[i].kind.clone()));
                    }
                }
            }
            None => out.push(Crumb::File(e.file.name(), PathBuf::new())),
        }
        out
    }

    /// A click on a breadcrumb: a small picker of its siblings (the folder's entries, or the
    /// symbols beside it).
    pub fn crumb_picker(&mut self, tab: usize, crumb: &Crumb) {
        if tab != self.active
            && let Some(k) = self.panes.iter().position(|&t| t == tab)
        {
            self.focus_pane(k);
        }
        self.focus = Focus::Editor;
        let (items, selected) = match crumb {
            Crumb::Dir(_, path) | Crumb::File(_, path) => {
                let Some(dir) = path.parent() else { return };
                (self.folder_items(dir), Some(Target::File(path.clone())))
            }
            Crumb::Sym(i, ..) => {
                let Some(symbols) = self.current_symbols() else { return };
                let parent = symbols.list.get(*i).and_then(|s| s.parent);
                let icons = self.icons;
                let e = self.current();
                let items = symbols
                    .list
                    .iter()
                    .filter(|s| s.parent == parent)
                    .map(|s| Item {
                        label: s.name.clone(),
                        detail: format!("{} {}  {}", icons.symbol(&s.kind), s.kind, e.map_or(0, |e| e.line_of(s.at)) + 1),
                        target: Target::Position(s.at),
                    })
                    .collect();
                (items, symbols.list.get(*i).map(|s| Target::Position(s.at)))
            }
        };
        self.open_crumbs(items, selected);
    }

    fn open_crumbs(&mut self, items: Vec<Item>, selected: Option<Target>) {
        let mut p = Palette::new(Mode::Crumbs, items, String::new());
        if let Some(i) = selected.and_then(|t| p.matches.iter().position(|m| same(&p.items[m.item].target, &t))) {
            p.selected = i;
        }
        self.palette_origin = self.current().map(|e| (e.cursor, e.anchor, e.scroll_line));
        self.palette = Some(p);
    }

    /// A folder's entries, folders first, honoring .gitignore.
    fn folder_items(&self, dir: &Path) -> Vec<Item> {
        let mut entries: Vec<(bool, PathBuf)> = ignore::WalkBuilder::new(dir)
            .max_depth(Some(1))
            .hidden(false)
            .require_git(false)
            .filter_entry(|e| e.file_name() != ".git")
            .build()
            .flatten()
            .filter(|e| e.depth() == 1)
            .map(|e| (e.file_type().is_some_and(|t| t.is_dir()), e.into_path()))
            .collect();
        entries.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        entries
            .into_iter()
            .map(|(is_dir, p)| {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if is_dir {
                    Item { label: format!("{name}/"), detail: "folder".into(), target: Target::Folder(p) }
                } else {
                    Item { label: name, detail: String::new(), target: Target::File(p) }
                }
            })
            .collect()
    }

    /// Enter on a folder in the breadcrumbs' picker: its entries.
    pub(crate) fn open_crumbs_folder(&mut self, dir: &Path) {
        let items = self.folder_items(dir);
        self.open_crumbs(items, None);
    }
}

/// Whether two picker targets name the same file or place.
fn same(a: &Target, b: &Target) -> bool {
    match (a, b) {
        (Target::File(x), Target::File(y)) | (Target::Folder(x), Target::File(y)) => x == y,
        (Target::Position(x), Target::Position(y)) => x == y,
        _ => false,
    }
}

/// One part of the breadcrumbs.
#[derive(Clone, Debug, PartialEq)]
pub enum Crumb {
    /// A folder of the path: its name, and the folder.
    Dir(String, PathBuf),
    File(String, PathBuf),
    /// A symbol around the cursor: its index in the file's symbols, name and kind.
    Sym(usize, String, String),
}

/// The breadcrumbs' bar for tab `tab` in `area`; their places go in the layout for clicks.
pub fn draw_bar(frame: &mut Frame, app: &mut App, area: Rect, tab: usize) {
    let crumbs = app.crumbs(tab);
    let icons = app.icons;
    let dim = Style::default().fg(crate::ui::DIM);
    let sep = " › ";
    let texts: Vec<(String, Style)> = crumbs
        .iter()
        .map(|c| match c {
            Crumb::Dir(t, _) => (t.clone(), Style::default().fg(Color::Gray)),
            Crumb::File(t, p) => {
                let icon = icons.file(p);
                (format!("{} {t}", icon.glyph), Style::default().fg(crate::theme::theme().strong))
            }
            Crumb::Sym(_, name, kind) => (format!("{} {name}", icons.symbol(kind)), Style::default().fg(Color::Gray)),
        })
        .collect();
    // Too wide: leave out parts from the left (the folders first), keeping the last ones.
    let width = area.width as usize;
    let mut first = 0;
    let total = |from: usize| texts[from..].iter().map(|(t, _)| unicode_width::UnicodeWidthStr::width(t.as_str()) + 3).sum::<usize>() + 2;
    while first + 1 < texts.len() && total(first) > width {
        first += 1;
    }
    let mut spans = vec![Span::raw(" ")];
    let mut x = area.x + 1;
    if first > 0 {
        spans.push(Span::styled("…", dim));
        spans.push(Span::styled(sep, dim));
        x += 4;
    }
    for (k, (text, style)) in texts.iter().enumerate().skip(first) {
        if k > first {
            spans.push(Span::styled(sep, dim));
            x += 3;
        }
        let w = unicode_width::UnicodeWidthStr::width(text.as_str()) as u16;
        let last = k + 1 == texts.len();
        let style = if last && matches!(crumbs[k], Crumb::Sym(..)) { style.fg(crate::theme::theme().accent) } else { *style };
        spans.push(Span::styled(text.clone(), style));
        if x < area.right() {
            app.layout.crumbs.push((Rect::new(x, area.y, w.min(area.right() - x), 1), tab, crumbs[k].clone()));
        }
        x = x.saturating_add(w);
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// The Outline panel: the current file's symbols as a tree, the one at the cursor marked.
pub fn draw(frame: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == Focus::Outline && app.palette.is_none();
    let block = crate::ui::card(Line::from(" Outline ").bold(), focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.layout.outline = inner;
    let current = app.current_symbol();
    let icons = app.icons;
    let Some(symbols) = app.current().and_then(|e| e.file.path.as_ref()).and_then(|p| app.symbols.get(p)) else {
        app.outline.rows.clear();
        frame.render_widget(Paragraph::new(Span::styled(" No symbols", Style::default().fg(crate::ui::DIM))), inner);
        return;
    };
    let list = &symbols.list;
    let rows = visible(list, &app.outline.folded);
    if rows.is_empty() {
        frame.render_widget(Paragraph::new(Span::styled(" No symbols", Style::default().fg(crate::ui::DIM))), inner);
    }
    // Unfocused, it follows the cursor; focused, its own selection.
    let marked = if focused { app.outline.selected.or(current) } else { current };
    // The row of the marked symbol, or of the shown row holding it when it is folded away.
    let row = marked.and_then(|m| rows.iter().rposition(|&r| r == m || chain(list, list[m].at).contains(&r)));
    let height = inner.height as usize;
    let o = &mut app.outline;
    if let Some(r) = row {
        crate::ui::follow(&mut o.scroll, &mut o.shown, r, height);
    }
    o.scroll = o.scroll.min(rows.len().saturating_sub(1));
    let lines: Vec<Line> = rows
        .iter()
        .enumerate()
        .skip(o.scroll)
        .take(height)
        .map(|(k, &i)| {
            let s = &list[i];
            let fold = if !s.has_children {
                "  "
            } else if o.folded.contains(&key(list, i)) {
                "▸ "
            } else {
                "▾ "
            };
            let here = Some(i) == current;
            let name = if here { Style::default().fg(crate::theme::theme().accent).add_modifier(Modifier::BOLD) } else { Style::default().fg(Color::Gray) };
            let line = Line::from(vec![
                Span::raw(" ".repeat(1 + s.depth * 2)),
                Span::styled(fold, Style::default().fg(crate::ui::DIM)),
                Span::styled(icons.symbol(&s.kind), Style::default().fg(crate::theme::theme().accent)),
                Span::raw(" "),
                Span::styled(s.name.clone(), name),
            ]);
            if Some(k) == row && (focused || here) { line.style(Style::default().bg(crate::theme::selected())) } else { line }
        })
        .collect();
    o.rows = rows;
    frame.render_widget(Paragraph::new(lines), inner);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(name: &str, start: usize, end: usize) -> Raw {
        (name.into(), "function".into(), start, end, start)
    }

    #[test]
    fn nest_puts_each_symbol_under_the_one_holding_it() {
        let list = nest(vec![raw("b", 20, 30), raw("A", 0, 50), raw("a", 5, 15), raw("C", 60, 70)]);
        let names: Vec<(&str, usize, Option<usize>)> = list.iter().map(|s| (s.name.as_str(), s.depth, s.parent)).collect();
        assert_eq!(names, [("A", 0, None), ("a", 1, Some(0)), ("b", 1, Some(0)), ("C", 0, None)]);
        assert!(list[0].has_children && !list[1].has_children);
        assert_eq!(chain(&list, 22), [0, 2]);
        assert_eq!(chain(&list, 55), Vec::<usize>::new());
        assert_eq!(key(&list, 2), "A/b");
    }

    #[test]
    fn folded_symbols_hide_their_children() {
        let list = nest(vec![raw("A", 0, 50), raw("a", 5, 15), raw("x", 6, 8), raw("C", 60, 70)]);
        assert_eq!(visible(&list, &HashSet::new()), [0, 1, 2, 3]);
        assert_eq!(visible(&list, &HashSet::from(["A/a".to_string()])), [0, 1, 3]);
        assert_eq!(visible(&list, &HashSet::from(["A".to_string()])), [0, 3]);
    }

    const GO: &str = "package api\n\nfunc Handler(s int) {\n\tmux.HandleFunc(\"POST /tasks\", func(w int) {\n\t\tx := 1\n\t})\n\tgo func() {}()\n}\n\nfunc other() {}\n";

    #[test]
    fn tree_sitter_finds_functions_and_names_route_closures() {
        let text = Rope::from_str(GO);
        let tree = crate::syntax::parse(Language::Go, GO.as_bytes()).unwrap();
        let list = nest(from_tree(Language::Go, &tree, &text));
        let names: Vec<(&str, usize)> = list.iter().map(|s| (s.name.as_str(), s.depth)).collect();
        // The unnamed `go func()` is left out.
        assert_eq!(names, [("Handler", 0), ("POST /tasks", 1), ("other", 0)]);
        let inside = GO.find("x := 1").unwrap();
        let crumbs: Vec<&str> = chain(&list, inside).iter().map(|&i| list[i].name.as_str()).collect();
        assert_eq!(crumbs, ["Handler", "POST /tasks"]);
    }

    #[test]
    fn lsp_symbols_nest_and_keep_their_names() {
        let text = Rope::from_str("type S struct{}\nfunc (s *S) Get() {\n}\n");
        let answer = json!([
            { "name": "S", "kind": 23, "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 15 } },
              "selectionRange": { "start": { "line": 0, "character": 5 }, "end": { "line": 0, "character": 6 } } },
            { "name": "(*S).Get", "kind": 6, "range": { "start": { "line": 1, "character": 0 }, "end": { "line": 2, "character": 1 } },
              "selectionRange": { "start": { "line": 1, "character": 12 }, "end": { "line": 1, "character": 15 } } }
        ]);
        let list = nest(from_lsp(&answer, &text, true));
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].kind.as_str(), list[0].at), ("struct", 5));
        assert_eq!((list[1].name.as_str(), list[1].kind.as_str(), list[1].depth), ("(*S).Get", "method", 0));
    }

    fn app(text: &str) -> App {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("codeos-outline-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(dir.join("api")).unwrap();
        let path = dir.join("api/api.go");
        std::fs::write(&path, text).unwrap();
        std::fs::write(dir.join("api/other.go"), "package api\n").unwrap();
        let dir = dir.canonicalize().unwrap();
        let mut a = App::new(dir.clone(), Some(dir.join("api/api.go")), crate::keymap::Keymap::defaults(), Vec::new(), crate::config::Config::for_tests());
        a.lsp.enabled = false;
        a
    }

    #[test]
    fn outline_follows_the_cursor_and_jumps() {
        let mut a = app(GO);
        a.vim_feed(" E");
        assert!(a.outline.open && a.focus == Focus::Outline);
        let inside = GO.find("x := 1").unwrap();
        a.editor().unwrap().set_cursor(inside);
        assert_eq!(a.current_symbol(), Some(1));
        // From the cursor's symbol, j selects the next row and Enter goes there.
        a.vim_feed("j\r");
        assert_eq!(a.focus, Focus::Editor);
        assert_eq!(a.current().unwrap().cursor, GO.find("other").unwrap());
        // za on Handler folds its closure away; h on the closure goes up to it.
        a.focus = Focus::Outline;
        a.outline.selected = Some(0);
        a.vim_feed("za");
        assert!(a.outline.folded.contains("Handler"));
        a.vim_feed("l");
        assert!(a.outline.folded.is_empty());
        a.vim_feed("q");
        assert!(!a.outline.open);
    }

    #[test]
    fn outline_updates_as_the_text_changes() {
        let mut a = app("package api\n\nfunc one() {}\n");
        a.toggle_outline();
        let names = |a: &App| a.current_symbols().unwrap().list.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&a), ["one"]);
        let e = a.editor().unwrap();
        let end = e.len();
        e.replace_range(end, end, "func two() {}\n");
        a.symbols_sync();
        assert_eq!(names(&a), ["one", "two"]);
    }

    #[test]
    fn breadcrumbs_list_the_path_then_the_symbols() {
        let mut a = app(GO);
        let inside = GO.find("x := 1").unwrap();
        a.editor().unwrap().set_cursor(inside);
        a.symbols_sync();
        let shown: Vec<String> = a
            .crumbs(0)
            .iter()
            .map(|c| match c {
                Crumb::Dir(t, _) | Crumb::File(t, _) => t.clone(),
                Crumb::Sym(_, n, _) => n.clone(),
            })
            .collect();
        assert_eq!(shown, ["api", "api.go", "Handler", "POST /tasks"]);
        // A click on the folder lists its entries; one on a symbol, its siblings.
        let crumbs = a.crumbs(0);
        a.crumb_picker(0, &crumbs[1]);
        let p = a.palette.as_ref().unwrap();
        assert_eq!(p.items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["api.go", "other.go"]);
        assert_eq!(p.selected, 0);
        a.palette = None;
        a.crumb_picker(0, &crumbs[2]);
        let p = a.palette.as_ref().unwrap();
        assert_eq!(p.items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["Handler", "other"]);
    }
}
