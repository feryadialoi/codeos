//! The whole editor's state, and what each key, click and paste does to it.

use std::path::{Path, PathBuf};

use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};

use crate::clipboard::Clipboard;
use crate::config::Config;
use crate::editor::Editor;
use crate::explorer::Explorer;
use crate::file::File;
use crate::help::Help;
use crate::language::{Lsp, Popup};
use crate::icons::Icons;
use crate::keymap::{ALT, Action, CMD, CTRL, Chord, Keymap, SHIFT};
use crate::palette::{self, Item, Mode, Palette, Target};
use crate::vim::{self, Vim};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Editor,
    Explorer,
    Terminal,
    SourceControl,
    /// The quickfix panel under the editors (src/quickfix.rs).
    Quickfix,
    /// The Outline panel beside the editors (src/outline.rs).
    Outline,
    /// The Test Results panel under the editors: its output scrolls.
    TestResults,
}

/// The narrowest the side panel can be dragged.
pub const EXPLORER_MIN: u16 = 16;

/// Where things were drawn last, for the mouse and for paging.
#[derive(Default)]
pub struct Layout {
    pub text: Rect,
    pub tabs: Vec<(Rect, usize)>,
    /// The × on each tab.
    pub tab_close: Vec<(Rect, usize)>,
    pub explorer: Rect,
    /// The side panel's right border, where a drag resizes it.
    pub explorer_edge: Rect,
    pub palette_list: Rect,
    /// Where the Editor's cursor was drawn, for popups.
    pub cursor: Option<Position>,
    /// Each split's area, for clicks.
    pub panes: Vec<(Rect, usize)>,
    /// The focused split's line numbers, where a click sets a breakpoint.
    pub gutter: Rect,
    /// The focused Editor's test lens buttons: area, the test's declaration line, which.
    pub lens: Vec<(Rect, usize, crate::lens::Click)>,
    /// The focused Editor's screen rows: line and first column shown, for clicks.
    pub rows: Vec<(usize, usize)>,
    /// The focused Editor's pinned scope headers (gutter and text), where a click jumps to the header.
    pub sticky: Rect,
    /// The Terminal panel's inside.
    pub terminal: Rect,
    /// The terminal tabs in the panel's title, and `+` (None) for a new one.
    pub terminal_tabs: Vec<(Rect, Option<usize>)>,
    /// The Debug panel's call stack rows.
    pub frames: Vec<(Rect, usize)>,
    /// The quickfix panel's rows.
    pub quickfix: Rect,
    /// The Test Results panel's output.
    pub test: Rect,
    /// The hover or diagnostics popup.
    pub popup: Rect,
    /// The Debug panel's call stack, variables and output columns.
    pub debug: [Rect; 3],
    /// The Outline panel's rows.
    pub outline: Rect,
    /// Each breadcrumb drawn: where, the tab whose bar it is in, and what it names.
    pub crumbs: Vec<(Rect, usize, crate::outline::Crumb)>,
}

/// What was asked about unsaved changes: quitting, or closing the tab with this number.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Leave {
    Quit,
    Close(usize),
}

pub struct App {
    pub root: PathBuf,
    pub tabs: Vec<Editor>,
    pub active: usize,
    /// The tab each split shows, left to right; `panes[pane]` is always `active`.
    pub panes: Vec<usize>,
    /// The split with focus.
    pub pane: usize,
    pub explorer: Explorer,
    pub show_explorer: bool,
    pub focus: Focus,
    pub palette: Option<Palette>,
    /// The Keyboard Shortcuts overlay.
    pub help: Option<Help>,
    /// Vim keys, when vim mode is on.
    pub vim: Option<Vim>,
    /// Language servers and their diagnostics.
    pub lsp: Lsp,
    /// Hover text next to the cursor; any key closes it.
    pub popup: Option<Popup>,
    /// Completion suggestions under the cursor while typing.
    pub completion: Option<crate::completion::Completion>,
    /// Parameter hints for the call the cursor is in.
    pub signature: Option<crate::language::Signature>,
    /// The Test Results panel under the Editors.
    pub test: Option<crate::testrun::TestRun>,
    /// The call hierarchy the Call Hierarchy picker shows.
    pub calls: Option<crate::calls::Hierarchy>,
    /// Doc comments drawn rendered, except the one at the cursor.
    pub read_docs: bool,
    /// A CSV or TSV file shown as a table (Space m): its path and the revision it was turned
    /// on at; an edit shows the text again.
    pub csv_table: Option<(PathBuf, u64)>,
    /// Long lines wrap at the Editor's width.
    pub wrap: bool,
    /// Recently opened files, newest first, across projects.
    pub recent: Vec<PathBuf>,
    /// The Source Control view and whether it shows in the sidebar instead of the Explorer.
    pub scm: crate::scm::Scm,
    pub show_scm: bool,
    /// The side panel's sideways scroll, in columns: it follows the selected row when the
    /// selection changes (which panel and row it last followed), and zh/zl or a sideways
    /// wheel move it.
    pub side_left: usize,
    pub side_followed: Option<(bool, usize)>,
    /// z typed in a side panel, waiting for h or l.
    pub side_z: bool,
    /// Git: Toggle Blame, and each file's blame: its revision, when, and one entry per line.
    pub blame_on: bool,
    pub blame: std::collections::HashMap<PathBuf, (u64, std::time::Instant, Vec<crate::scm::Blame>)>,
    /// Format on save is on (config.toml).
    pub format_on_save: bool,
    /// External formatters from config.toml's [format.<language>] tables (format.rs).
    pub formatters: std::collections::HashMap<String, crate::tools::Spec>,
    /// Linters run on open and save (lint.rs).
    pub linter: crate::lint::Linter,
    /// AI inline completion (ai.rs).
    pub ai: crate::ai::Ai,
    /// Color swatches and rainbow brackets (decorate.rs).
    pub look: crate::decorate::Look,
    /// The theme setting as config.toml writes it: auto, dark or light.
    pub theme_setting: String,
    /// Bundled themes leave the background to the terminal.
    pub transparent: bool,
    /// Line numbers count from the cursor's line.
    pub relative_numbers: bool,
    /// The most severe diagnostic of a line is drawn at its end.
    pub inline_diagnostics: bool,
    pub sticky_scroll: bool,
    /// Run / Debug lenses after test headers.
    pub test_lens: bool,
    pub lens_cache: crate::lens::Cache,
    /// The last :s, as `s/old/new/flags`, for vim's &.
    pub last_substitute: Option<String>,
    /// Review Agent Work: the sources last listed, and each opened review's state.
    pub review_sources: Vec<crate::review::Source>,
    pub reviews: std::collections::HashMap<String, crate::review::State>,
    /// File History, Git Log, branches, stashes and their view tabs (src/gitview.rs).
    pub gitv: crate::gitview::State,
    /// The review and hunk a comment is being typed for.
    pub(crate) review_commenting: Option<(String, crate::review::Pick)>,
    /// The checked-out branch's annotations for the agent (annotate.rs), read once git is.
    pub(crate) annotations: Option<crate::annotate::Annotations>,
    /// The lines an annotation is being typed for.
    pub(crate) annotating: Option<crate::annotate::Pending>,
    /// The theme setting when Color Theme opened, put back by Esc.
    pub(crate) theme_before: Option<String>,
    /// The `:` prompt's history and the other state of the ex commands.
    pub(crate) ex: crate::ex::ExState,
    /// A save waiting for the formatter: the file, and since when (it saves anyway after 2 s).
    pub saving: Option<(PathBuf, std::time::Instant)>,
    /// The Terminal panel's shell, kept while the panel is hidden.
    /// The Terminal panel's shells, one per tab, and the tab on screen.
    pub terminals: Vec<crate::terminal::Terminal>,
    pub terminal_active: usize,
    pub terminal_open: bool,
    /// What was just clicked, lit up for a moment as feedback.
    pub flash: Option<(Rect, std::time::Instant)>,
    /// The debug session and its Debug panel.
    pub debug: Option<crate::debug::Debug>,
    /// Breakpoint lines (0-based) per file.
    pub breakpoints: crate::debug::Breakpoints,
    pub keymap: Keymap,
    pub icons: Icons,
    pub clipboard: Clipboard,
    pub message: Option<String>,
    pub branch: Option<String>,
    pub layout: Layout,
    /// Scroll the Editor to the cursor at the next draw (not after a wheel scroll).
    pub follow_cursor: bool,
    pub quit: bool,
    /// The folder to start again in after quitting (src/worktrees.rs).
    pub reopen: Option<PathBuf>,
    /// A second press of Move to Trash or Discard confirms it.
    pub(crate) confirm: Option<Action>,
    /// Quit or Close asked about unsaved changes: doing it again drops them.
    leaving: Option<Leave>,
    /// The key or click being handled asked that.
    leaving_new: bool,
    /// Find: the last query, and where the cursor was when Find opened.
    pub find_query: String,
    find_origin: usize,
    /// Surround With: the selection its templates go around and the file's revision then,
    /// kept while a list is open (vim leaves Visual mode when Space a opens it).
    pub surround_range: Option<(usize, usize, u64)>,
    /// Refactor / Quick Fix: the structural edits found at the cursor, shown with the
    /// language server's actions when its answer comes.
    pub structural_pending: Vec<crate::palette::Item>,
    /// Find is Replace's first step; the last replacement typed.
    pub replacing: bool,
    /// Replace in Project: the search's Enter goes on to the replacement.
    pub replacing_project: bool,
    /// The last replacement, and the one the next Enter would apply (after the count).
    pub project_replace_text: String,
    pub project_replace_armed: Option<String>,
    pub replace_text: String,
    /// The last Find in Project query.
    pub search_query: String,
    /// The file or folder Rename / Move is moving.
    pub moving: Option<PathBuf>,
    /// Compare open files with the disk on the next loop: the file watcher saw a change in
    /// their folder, or CodeOS wrote files itself (review, discard, replace).
    pub disk_dirty: bool,
    /// Changes on disk from the operating system.
    pub watcher: crate::watch::Watcher,
    /// Changed files and lines, from git.
    pub git: crate::git::Git,
    /// Cursor, selection and scroll when the palette opened, for Esc in Go to Symbol.
    pub(crate) palette_origin: Option<(usize, Option<usize>, usize)>,
    /// The file the picker's preview pane shows, read once.
    pub preview: palette::PreviewCache,
    dragging: bool,
    /// Where a drag in the text started, for Alt+drag's column (block) selection.
    drag_from: usize,
    /// The side panel's width when the user changed it (drag or command), remembered across runs.
    pub explorer_width: Option<u16>,
    /// The side panel's border is being dragged.
    resizing_explorer: bool,
    /// init.lua: its Lua state, mappings, commands and event handlers.
    pub script: crate::script::Script,
    /// The quickfix list and its panel (src/quickfix.rs).
    pub quickfix: crate::quickfix::Quickfix,
    /// The picker closed last, with its query and selection, for Resume Last Picker.
    pub last_picker: Option<Palette>,
    /// Pinned files, per project (src/pins.rs).
    pub pins: crate::pins::Pins,
    /// The Outline panel (src/outline.rs), and the symbols of the files on screen, with when
    /// the language server was last asked for each.
    pub outline: crate::outline::Outline,
    pub symbols: std::collections::HashMap<PathBuf, crate::outline::FileSymbols>,
    pub symbols_asked: std::collections::HashMap<PathBuf, (u64, std::time::Instant)>,
    /// The path and the symbols around the cursor over the text (`breadcrumbs`).
    pub breadcrumbs: bool,
    /// The pictures of the open previews.
    pub pictures: crate::pictures::Pictures,
    /// `[markdown] viewer`: the command Markdown: Open Preview runs instead of the built-in one.
    pub markdown_viewer: Vec<String>,
    /// A program to give the whole terminal to until it quits (main.rs runs it between frames).
    pub run_outside: Option<Vec<String>>,
    /// The REST client's environment, named responses and requests in flight.
    pub http: crate::http::State,
    /// The database client's chosen connection, statement results and queries in flight.
    pub db: crate::db::State,
    /// The task runner's list and its last task.
    pub tasks: crate::tasks::State,
    /// The Python environment: this project's chosen interpreter and the status bar's text.
    pub pyenv: crate::pyenv::State,
    /// How diff tabs are laid out (t in a diff tab switches), and whether the focused split's
    /// diff was last drawn side by side.
    pub diff_layout: crate::diffview::Layout,
    pub diff_split_shown: bool,
    /// Zen mode (Space Z): the file alone, centered at `zen_width` columns.
    pub zen: bool,
    pub zen_width: u16,
    /// Maximize Split (⌃W m): only the focused split is drawn; the others are kept.
    pub maximized: bool,
    /// Spell check: its word lists and the z= popup.
    pub spell: crate::spell::Spell,
    /// Undo history is saved per file and loaded again (persistent_undo).
    pub persistent_undo: bool,
    /// The Undo Tree panel (Space u).
    pub undo_tree: Option<crate::undotree::Panel>,
}

impl App {
    pub fn new(root: PathBuf, open: Option<PathBuf>, keymap: Keymap, problems: Vec<String>, config: Config) -> App {
        let mut app = App {
            explorer: Explorer::new(root.clone()),
            branch: git_branch(&root),
            git: crate::git::Git::new(&root),
            root,
            tabs: Vec::new(),
            active: 0,
            panes: vec![0],
            pane: 0,
            show_explorer: true,
            focus: Focus::Editor,
            palette: None,
            help: None,
            vim: config.vim.then(Vim::new),
            lsp: {
                let mut lsp = Lsp::new(config.lsp.clone());
                lsp.inlay_on = config.inlay_hints;
                lsp.refs.on = config.highlight_references;
                lsp.semantic_on = config.semantic_highlighting;
                lsp
            },
            popup: None,
            completion: None,
            signature: None,
            test: None,
            calls: None,
            read_docs: false,
            csv_table: None,
            wrap: config.wrap,
            recent: Vec::new(),
            terminals: Vec::new(),
            terminal_active: 0,
            terminal_open: false,
            flash: None,
            debug: None,
            breakpoints: Default::default(),
            keymap,
            icons: config.icons,
            format_on_save: config.format_on_save,
            formatters: config.quality.format.clone(),
            linter: crate::lint::Linter::new(config.quality.lint.clone()),
            ai: crate::ai::Ai::new(None),
            look: crate::decorate::Look { swatches: config.quality.color_swatches, rainbow: config.quality.rainbow_brackets },
            theme_setting: config.theme.clone(),
            transparent: config.transparent,
            relative_numbers: config.relative_numbers,
            inline_diagnostics: config.inline_diagnostics,
            sticky_scroll: config.sticky_scroll,
            test_lens: config.test_lens,
            spell: crate::spell::Spell::new(config.spell),
            persistent_undo: config.persistent_undo,
            markdown_viewer: config.markdown_viewer.clone(),
            run_outside: None,
            undo_tree: None,
            lens_cache: Default::default(),
            last_substitute: None,
            review_sources: Vec::new(),
            reviews: std::collections::HashMap::new(),
            gitv: Default::default(),
            review_commenting: None,
            annotations: None,
            annotating: None,
            theme_before: None,
            ex: Default::default(),
            scm: Default::default(),
            show_scm: false,
            side_left: 0,
            side_followed: None,
            side_z: false,
            blame_on: false,
            blame: Default::default(),
            saving: None,
            clipboard: Clipboard::new(),
            message: None,
            layout: Layout::default(),
            follow_cursor: true,
            quit: false,
            reopen: None,
            confirm: None,
            leaving: None,
            leaving_new: false,
            find_query: String::new(),
            replacing: false,
            replacing_project: false,
            project_replace_text: String::new(),
            project_replace_armed: None,
            replace_text: String::new(),
            search_query: String::new(),
            moving: None,
            disk_dirty: false,
            watcher: crate::watch::Watcher::new(),
            find_origin: 0,
            surround_range: None,
            structural_pending: Vec::new(),
            palette_origin: None,
            preview: palette::PreviewCache::default(),
            dragging: false,
            drag_from: 0,
            explorer_width: None,
            resizing_explorer: false,
            script: crate::script::Script::new(),
            quickfix: Default::default(),
            last_picker: None,
            pins: Default::default(),
            outline: Default::default(),
            symbols: Default::default(),
            symbols_asked: Default::default(),
            breadcrumbs: true,
            pictures: crate::pictures::Pictures::new(None),
            http: Default::default(),
            db: Default::default(),
            tasks: Default::default(),
            pyenv: Default::default(),
            diff_layout: Default::default(),
            diff_split_shown: false,
            zen: false,
            zen_width: crate::toolbox::user_config().zen_width,
            maximized: false,
        };
        let mut problems: Vec<String> = problems.into_iter().chain(config.problems).collect();
        app.ai.setting = config.quality.ai_completion.clone();
        app.ai.model = config.quality.ai_model.clone();
        match crate::ai::provider(&config.quality.ai_completion, &config.quality.ai_model) {
            Ok(p) => app.ai.provider = p,
            Err(e) => problems.push(e),
        }
        if !problems.is_empty() {
            app.message = Some(format!("Settings: {}", problems.join("; ")));
        }
        match open {
            Some(path) => app.open(&path),
            None => app.focus = Focus::Explorer,
        }
        app
    }

    pub fn editor(&mut self) -> Option<&mut Editor> {
        self.tabs.get_mut(self.active)
    }

    pub fn current(&self) -> Option<&Editor> {
        self.tabs.get(self.active)
    }

    pub fn relative(&self, path: &Path) -> String {
        path.strip_prefix(&self.root).unwrap_or(path).to_string_lossy().into_owned()
    }

    // ---- files -----------------------------------------------------------------------

    pub fn open(&mut self, path: &Path) {
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.vim_reset();
        if let Some(i) = self.tabs.iter().position(|e| e.file.path.as_deref() == Some(&path)) {
            self.active = i;
        } else if !path.exists() {
            // A new file: it is written on the first Save.
            let mut file = File::untitled();
            file.set_path(path.clone());
            self.tabs.push(Editor::new(file));
            self.active = self.tabs.len() - 1;
        } else if crate::pictures::is_image(&path) {
            self.active = self.image_tab(&path);
        } else {
            match File::open(&path) {
                Ok(mut file) => {
                    if self.persistent_undo {
                        file.load_undo(&crate::undotree::undo_dir());
                    }
                    self.tabs.push(Editor::new(file));
                    self.active = self.tabs.len() - 1;
                }
                Err(e) => {
                    self.message = Some(format!("Can't open {}: {e}", self.relative(&path)));
                    return;
                }
            }
        }
        self.focus = Focus::Editor;
        self.follow_cursor = true;
        self.explorer.reveal(&path);
        crate::session::State::touch(&mut self.recent, &path);
        self.script_event("open", Some(&path));
    }

    fn save(&mut self) {
        let Some(editor) = self.tabs.get_mut(self.active) else { return };
        if editor.file.path.is_none() {
            self.open_palette(Mode::SaveAs);
            return;
        }
        if self.format_on_save && self.saving.is_none() && self.format_then_save() {
            return;
        }
        self.save_now();
    }

    /// Writes the current file.
    pub fn save_now(&mut self) {
        let Some(editor) = self.tabs.get_mut(self.active) else { return };
        let name = editor.file.name();
        let path = editor.file.path.clone();
        editor.fix_for_save();
        let charset = editor.file.editorconfig.other_charset.clone();
        match editor.file.save() {
            Ok(()) => {
                let undo = if self.persistent_undo { editor.file.save_undo(&crate::undotree::undo_dir()).err() } else { None };
                self.message = Some(match (charset, undo) {
                    (_, Some(e)) => format!("Saved {name}, but not its undo history: {e}"),
                    (Some(c), None) => format!("Saved {name} as UTF-8 (.editorconfig asks for {c}, which CodeOS does not write)"),
                    (None, None) => format!("Saved {name}"),
                });
                if let Some(path) = path {
                    self.lsp_saved(&path);
                    self.script_event("save", Some(&path));
                }
            }
            Err(e) => self.message = Some(format!("Can't save {name}: {e}")),
        }
        self.explorer.refresh();
    }

    /// Saves every changed file that has a path, before a test run.
    pub fn save_all(&mut self) {
        let mut saved = Vec::new();
        for e in self.tabs.iter_mut().filter(|e| e.file.is_dirty()) {
            if e.file.path.is_some() {
                e.fix_for_save();
            }
            if let Some(path) = e.file.path.clone()
                && e.file.save().is_ok()
            {
                if self.persistent_undo {
                    let _ = e.file.save_undo(&crate::undotree::undo_dir());
                }
                saved.push(path);
            }
        }
        for path in saved {
            self.lsp_saved(&path);
            self.script_event("save", Some(&path));
        }
    }

    fn save_as(&mut self, input: &str) {
        let input = input.trim();
        if input.is_empty() {
            return;
        }
        let path = if Path::new(input).is_absolute() { PathBuf::from(input) } else { self.root.join(input) };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Some(editor) = self.tabs.get_mut(self.active) {
            editor.file.set_path(path.clone());
            self.save();
            self.explorer.reveal(&path);
        }
    }

    /// Changes on disk the file watcher told: the Explorer reads a changed folder again, and
    /// open files in a changed folder are compared with the disk. Keeps the watched folders to
    /// the Explorer's shown ones and those of open files. Returns whether anything changed.
    pub fn watch_poll(&mut self) -> bool {
        let mut dirs = self.explorer.shown.clone();
        dirs.extend(self.tabs.iter().filter_map(|e| e.file.path.as_deref()?.parent().map(Path::to_path_buf)));
        dirs.extend(self.tabs.iter().flat_map(crate::preview::tab::files_of).filter_map(|p| p.parent().map(Path::to_path_buf)));
        // Git's index: staging or a commit in a terminal shows in Source Control.
        let index_dir = self.git.index_dir();
        dirs.extend(index_dir.clone());
        // Annotations: read once git is, then again when the agent answers one (its comments
        // file changes) or another branch is checked out.
        if self.annotations.is_none() && self.git.top.is_some() {
            self.annotations_load();
        }
        let notes_dir = self.annotations_dir();
        dirs.extend(notes_dir.clone());
        self.watcher.set_dirs(dirs);
        self.watcher.set_project(&self.explorer.root);
        if let Some(e) = self.watcher.error.take() {
            self.message = Some(e);
        }
        let changes = self.watcher.changes();
        let mut tree = false;
        if !changes.is_empty() {
            self.lsp_files_changed(&changes);
            // Folders as the system names them (/tmp is /private/tmp on macOS); an empty path
            // means events were lost, so everything counts as changed.
            let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
            let all = changes.iter().any(|p| p.as_os_str().is_empty());
            let changed: std::collections::HashSet<PathBuf> =
                changes.iter().flat_map(|p| [real(p), p.parent().map(real).unwrap_or_default()]).collect();
            tree = all || self.explorer.shown.iter().any(|d| changed.contains(&real(d)));
            if tree {
                self.explorer.refresh();
            }
            if all || self.tabs.iter().any(|e| e.file.path.as_deref().and_then(Path::parent).is_some_and(|d| changed.contains(&real(d)))) {
                self.disk_dirty = true;
            }
            // A preview reads its file and its images again when it is drawn.
            tree |= all || self.tabs.iter().flat_map(crate::preview::tab::files_of).any(|p| p.parent().is_some_and(|d| changed.contains(&real(d))));
            // Git's status (gutter marks, the Explorer's colors, Source Control) is read again on
            // a change in the project, to the index or to HEAD (staging, a commit, a checkout),
            // not on a timer. Inside .git only those two count: its lock files and objects
            // come and go with every git command.
            let git_files: Vec<PathBuf> = index_dir.iter().flat_map(|d| [real(&d.join("index")), real(&d.join("HEAD"))]).collect();
            let in_git = |p: &PathBuf| index_dir.as_ref().is_some_and(|d| p.starts_with(d) || real(p).starts_with(real(d)));
            let head = real(&index_dir.clone().unwrap_or_default().join("HEAD"));
            let notes_changed = notes_dir.as_ref().is_some_and(|d| changes.iter().any(|p| real(p).starts_with(real(d))));
            if all || notes_changed || changes.iter().any(|p| real(p) == head) {
                self.annotations_load();
                tree = true;
            }
            if all || changes.iter().any(|p| !in_git(p) || git_files.contains(&real(p))) {
                // Source Control's read refreshes git's status too.
                if self.show_scm {
                    self.scm_refresh();
                    tree = true;
                } else if self.git.refresh() {
                    tree = true;
                }
            }
        }
        self.check_disk() || tree
    }

    /// Tells the language servers about files changed on disk that are not open in a tab
    /// (workspace/didChangeWatchedFiles), as the LSP asks of an editor's file watcher: a
    /// rename by an agent or a `git checkout` otherwise leaves the server on the old text, with
    /// errors that are not there. Open files reach the servers through didChange instead.
    fn lsp_files_changed(&mut self, changes: &[PathBuf]) {
        let open: Vec<&Path> = self.tabs.iter().filter_map(|e| e.file.path.as_deref()).collect();
        let mut list = Vec::new();
        for p in changes {
            if p.as_os_str().is_empty() || p.is_dir() || open.contains(&p.as_path()) || list.iter().any(|(q, _)| q == p) {
                continue;
            }
            // 2 changed, 3 deleted (a file made counts as changed: servers read it either way).
            list.push((p.clone(), if p.exists() { 2 } else { 3 }));
        }
        if list.is_empty() {
            return;
        }
        let changes: Vec<serde_json::Value> = list.iter().map(|(p, t)| serde_json::json!({ "uri": crate::lsp::path_to_uri(p), "type": t })).collect();
        for server in self.lsp.servers.values_mut() {
            server.notify("workspace/didChangeWatchedFiles", serde_json::json!({ "changes": changes }));
        }
    }

    /// Reloads open files that changed on disk, when `disk_dirty` says to look; files with
    /// unsaved edits get a warning instead. Returns whether anything changed.
    pub fn check_disk(&mut self) -> bool {
        if !std::mem::take(&mut self.disk_dirty) {
            return false;
        }
        let mut notes = Vec::new();
        for e in self.tabs.iter_mut() {
            if !e.file.changed_on_disk() {
                continue;
            }
            let name = e.file.name();
            let gone = e.file.path.as_deref().is_some_and(|p| !p.exists());
            if gone {
                e.file.disk = None;
                notes.push(format!("{name} was deleted on disk; Save writes it again"));
            } else if e.file.is_dirty() {
                // Warned once: the stamp moves on, the edits stay.
                e.file.disk = e.file.path.as_deref().and_then(crate::file::stamp);
                notes.push(format!("{name} changed on disk; your unsaved edits are kept, and Save overwrites it"));
            } else {
                match e.reload() {
                    Ok(()) => notes.push(format!("Reloaded {name}: it changed on disk")),
                    Err(err) => notes.push(format!("Can't reload {name}: {err}")),
                }
            }
        }
        if notes.is_empty() {
            return false;
        }
        self.message = Some(notes.join(" · "));
        self.explorer.refresh();
        true
    }

    /// The project's files, the recently opened ones first.
    fn files_recent_first(&self) -> Vec<Item> {
        let mut items = palette::project_files(&self.root);
        let rank = |item: &Item| match &item.target {
            Target::File(p) => {
                let p = std::fs::canonicalize(p).unwrap_or(p.clone());
                self.recent.iter().position(|r| *r == p).unwrap_or(usize::MAX)
            }
            _ => usize::MAX,
        };
        let mut ranked: Vec<(usize, Item)> = items.drain(..).map(|i| (rank(&i), i)).collect();
        ranked.sort_by_key(|r| r.0);
        ranked
            .into_iter()
            .map(|(r, mut i)| {
                if r != usize::MAX {
                    i.detail = if i.detail.is_empty() { "recently opened".into() } else { format!("{} · recently opened", i.detail) };
                }
                i
            })
            .collect()
    }

    /// Recently opened files from every project.
    fn open_recent(&mut self) {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let items: Vec<Item> = self
            .recent
            .iter()
            .filter(|p| p.is_file())
            .map(|p| {
                let label = match home.as_ref().and_then(|h| p.strip_prefix(h).ok()) {
                    Some(rest) => format!("~/{}", rest.display()),
                    None => p.display().to_string(),
                };
                Item { label, detail: String::new(), target: Target::File(p.clone()) }
            })
            .collect();
        self.palette = Some(Palette::new(Mode::Files, items, String::new()));
    }

    fn with_editor(&mut self, f: impl FnOnce(&mut Editor)) {
        if let Some(e) = self.editor() {
            f(e);
            self.follow_cursor = true;
        }
    }

    /// The next Move to Trash goes ahead.
    pub fn confirm_delete(&mut self) {
        self.confirm = Some(Action::DeletePath);
    }

    fn close_editor(&mut self, force: bool) {
        // A file shown in another split too: only this split closes, as vim's :q closes the
        // window and keeps the buffer.
        self.sync_panes();
        let shown_elsewhere = self.panes.iter().enumerate().any(|(i, &t)| i != self.pane && t == self.active);
        if shown_elsewhere {
            self.close_split();
            return;
        }
        let Some(editor) = self.tabs.get(self.active) else { return };
        let (dirty, name) = (editor.file.is_dirty(), editor.file.name());
        if dirty && !force && !self.asked_to(Leave::Close(self.active)) {
            let save = if self.vim_enabled() { ", :w to save" } else { "" };
            self.message = Some(format!("{name} unsaved: close again to lose changes{save}"));
            return;
        }
        let removed = self.active;
        let mut closed = self.tabs.remove(removed);
        if self.persistent_undo {
            let _ = closed.file.save_undo(&crate::undotree::undo_dir());
        }
        if let Some(path) = closed.file.path {
            self.lsp_closed(&path);
        }
        // The split that showed this tab closes with it; the only split shows a neighbor.
        // Splits showing later tabs move down one.
        let last = self.tabs.len().saturating_sub(1);
        if self.panes.len() > 1 {
            self.panes.remove(self.pane);
            self.pane = self.pane.min(self.panes.len() - 1);
        } else {
            self.panes[0] = removed.min(last);
        }
        for p in self.panes.iter_mut() {
            if *p > removed {
                *p -= 1;
            }
        }
        self.active = self.panes[self.pane].min(last);
        if self.tabs.is_empty() {
            self.focus = Focus::Explorer;
        }
    }

    /// Vim's commands in the `:` prompt: q, q!, w, wq, x, wa, qa, qa!, wqa. False for
    /// anything else (a line number).
    pub(crate) fn ex_command(&mut self, full: &str) -> bool {
        let cmd = full.trim();
        // init.lua's commands, :source and :lua.
        if let Some(done) = self.script_ex(cmd) {
            return done;
        }
        // :q on the last tab quits, as in vim.
        let close = |a: &mut App, force: bool| {
            if a.tabs.len() <= 1 && a.panes.len() <= 1 { a.quit(force) } else { a.close_editor(force) }
        };
        match cmd {
            "q" | "quit" => close(self, false),
            "q!" | "quit!" => close(self, true),
            "w" | "write" => self.save(),
            // Written at once (no format on save), so the close never waits on a server.
            "wq" | "x" | "xit" => {
                let dirty = self.current().is_some_and(|e| e.file.is_dirty());
                if dirty || cmd == "wq" {
                    self.save_now();
                }
                if self.current().is_none_or(|e| !e.file.is_dirty()) {
                    close(self, false);
                }
            }
            "wa" | "wall" | "wqa" | "xa" => {
                let active = self.active;
                for i in 0..self.tabs.len() {
                    if self.tabs[i].file.is_dirty() && self.tabs[i].file.path.is_some() {
                        self.active = i;
                        self.save_now();
                    }
                }
                self.active = active;
                if cmd != "wa" && cmd != "wall" {
                    // It means to save: a file it could not save is always asked about.
                    self.leaving = None;
                    self.quit(false);
                }
            }
            _ if split_file(cmd).is_some() => self.split_open(split_file(cmd).unwrap_or_default()),
            "qa" | "qall" => self.quit(false),
            "qa!" | "qall!" => self.quit(true),
            _ => return self.ex_range_command(full),
        }
        true
    }

    /// Quits. With unsaved changes it asks once for all the files together; quitting again,
    /// with any of the quit keys or commands, drops them all.
    fn quit(&mut self, force: bool) {
        let dirty: Vec<String> = self.tabs.iter().filter(|e| e.file.is_dirty()).map(|e| e.file.name()).collect();
        if !dirty.is_empty() && !force && !self.asked_to(Leave::Quit) {
            let what = match dirty.as_slice() {
                [one] => format!("{one} unsaved"),
                all => format!("{} unsaved files", all.len()),
            };
            let save = if self.vim_enabled() { ", :wqa to save" } else { "" };
            self.message = Some(format!("{what}: quit again to lose changes{save}"));
            return;
        }
        self.quit = true;
    }

    /// Whether leaving unsaved changes this way was just asked about. If not, it is now.
    fn asked_to(&mut self, leave: Leave) -> bool {
        if self.leaving.take() == Some(leave) {
            return true;
        }
        self.leaving = Some(leave);
        self.leaving_new = true;
        false
    }

    /// After a key or click: the question about unsaved changes ends, unless it was asked just
    /// now or this key is on the way to the answer (`:` and its text, Space of Space q).
    fn leaving_check(&mut self) {
        let on_the_way = self.palette.is_some() || self.vim.as_ref().is_some_and(|v| !v.pending.is_empty());
        if !std::mem::take(&mut self.leaving_new) && !on_the_way {
            self.leaving = None;
        }
    }

    // ---- splits ----------------------------------------------------------------------

    /// Keeps the splits pointing at tabs that exist, the focused one at the active tab.
    pub fn sync_panes(&mut self) {
        if self.tabs.is_empty() {
            self.panes = vec![0];
            self.pane = 0;
            return;
        }
        let last = self.tabs.len() - 1;
        self.pane = self.pane.min(self.panes.len().saturating_sub(1));
        for p in self.panes.iter_mut() {
            *p = (*p).min(last);
        }
        self.panes[self.pane] = self.active;
    }

    /// Opens a split to the right showing another open tab (the same one when it is the
    /// only tab), and focuses it.
    pub fn split_editor(&mut self) {
        if self.tabs.is_empty() {
            return;
        }
        self.sync_panes();
        if self.panes.len() >= 4 {
            self.message = Some("Four splits at most".into());
            return;
        }
        let shown: Vec<usize> = self.panes.clone();
        let other = (0..self.tabs.len()).rev().find(|t| !shown.contains(t)).unwrap_or(self.active);
        self.panes.insert(self.pane + 1, other);
        self.pane += 1;
        self.active = other;
        self.focus = Focus::Editor;
        self.follow_cursor = true;
        let open = self.keymap.shortcut_label(Action::GoToFile);
        self.message = Some(format!("Split: open a file here with {open} (vim: Space p)"));
    }

    /// :vsplit [file] (also :vs, :split, :sp): a new split, showing the file when one is named
    /// (relative to the project; a file that does not exist yet is created on the first Save).
    pub fn split_open(&mut self, file: &str) {
        let before = self.panes.len();
        self.split_editor();
        if file.is_empty() || self.panes.len() == before {
            return;
        }
        let path = match file.strip_prefix("~/") {
            Some(rest) => std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(rest),
            None => self.root.join(file),
        };
        self.open(&path);
        self.message = None;
    }

    pub fn focus_pane(&mut self, k: usize) {
        self.sync_panes();
        if let Some(&tab) = self.panes.get(k) {
            self.pane = k;
            self.active = tab;
            self.focus = Focus::Editor;
            self.completion = None;
        }
    }

    /// Left through Explorer | split 1 | split 2 ...: from the leftmost split to the Explorer,
    /// shown if it was hidden.
    pub fn focus_left(&mut self) {
        self.sync_panes();
        match self.focus {
            Focus::Explorer | Focus::SourceControl => {}
            // From the Outline to the split beside it.
            Focus::Outline => self.focus_pane(self.panes.len().saturating_sub(1)),
            _ if self.pane > 0 => self.focus_pane(self.pane - 1),
            _ => self.run(Action::FocusExplorer),
        }
    }

    /// Right: from the Explorer to the active split, then on to the next one.
    pub fn focus_right(&mut self) {
        self.sync_panes();
        match self.focus {
            Focus::Explorer | Focus::SourceControl => self.run(Action::FocusEditor),
            _ if self.pane + 1 < self.panes.len() => self.focus_pane(self.pane + 1),
            Focus::Editor if self.outline.open => self.focus = Focus::Outline,
            _ => {}
        }
    }

    /// Ctrl+W w: the next window, wrapping; the Explorer counts only when it is shown.
    pub fn focus_cycle(&mut self) {
        self.sync_panes();
        if matches!(self.focus, Focus::Explorer | Focus::SourceControl) {
            self.run(Action::FocusEditor);
        } else if self.pane + 1 < self.panes.len() {
            self.focus_pane(self.pane + 1);
        } else if self.show_explorer {
            self.run(Action::FocusExplorer);
        } else {
            self.focus_pane(0);
        }
    }

    /// Ctrl+W o: close every split but this one.
    pub fn close_other_splits(&mut self) {
        self.sync_panes();
        if self.panes.len() > 1 {
            self.panes = vec![self.active];
            self.pane = 0;
        }
    }

    pub fn close_split(&mut self) {
        self.sync_panes();
        if self.panes.len() <= 1 {
            return;
        }
        self.panes.remove(self.pane);
        self.pane = self.pane.min(self.panes.len() - 1);
        self.active = self.panes[self.pane];
    }

    // ---- palette ---------------------------------------------------------------------

    pub fn open_palette(&mut self, mode: Mode) {
        let mut input = String::new();
        let items = match mode {
            Mode::Commands => Action::ALL
                .iter()
                .filter(|a| a.in_palette())
                .map(|a| Item {
                    label: a.title().to_string(),
                    // In vim mode its vim key, the one actually typed.
                    detail: self.vim.as_ref().and_then(|_| crate::vim::key_of(*a)).unwrap_or_else(|| self.keymap.shortcut_label(*a)),
                    target: Target::Action(*a),
                })
                .collect(),
            Mode::Files => self.files_recent_first(),
            Mode::Buffers => self.buffer_items(),
            Mode::Review => self.review_items(),
            Mode::Themes => {
                self.theme_before = Some(self.theme_setting.clone());
                // Files added since startup show too; a broken one says why.
                if let Some(e) = crate::theme::reload_user().first() {
                    self.message = Some(format!("theme {e}"));
                }
                std::iter::once("auto")
                    .chain(crate::theme::names())
                    .map(|name| Item {
                        label: name.to_string(),
                        detail: if name == self.theme_setting { "current".into() } else { String::new() },
                        target: Target::Theme(name),
                    })
                    .collect()
            }
            Mode::Settings => self.settings_items(),
            Mode::Find => {
                let selected = self.current().and_then(|e| e.selected_text()).filter(|t| !t.contains('\n'));
                // The selected text, else empty; n and N still repeat the last find until
                // something is typed.
                input = selected.unwrap_or_default();
                self.find_origin = self.current().map(|e| e.selection().map_or(e.cursor, |s| s.0)).unwrap_or(0);
                Vec::new()
            }
            Mode::SaveAs => {
                input = match self.current().and_then(|e| e.file.path.clone()) {
                    Some(p) => self.relative(&p),
                    None => String::new(),
                };
                Vec::new()
            }
            Mode::Symbols => {
                input = "@".into();
                self.symbol_items()
            }
            Mode::Line => {
                input = ":".into();
                Vec::new()
            }
            Mode::Rename => {
                self.start_rename();
                return;
            }
            Mode::References | Mode::Problems | Mode::CodeActions | Mode::Surround | Mode::CallHierarchy { .. } | Mode::Todos | Mode::Tool(_) => Vec::new(),
            // The git pickers are opened by their commands, which list what they show.
            Mode::GitHistory | Mode::GitLog | Mode::GitRefs | Mode::Branches | Mode::Worktrees | Mode::Stashes | Mode::StashMessage => return,
            Mode::PullRequests | Mode::PrComment | Mode::PrVerdict | Mode::PrReviewBody => return,
            Mode::Diagnostics { severity } => self.diagnostic_items(severity),
            Mode::Keymaps => self.keymap_items(),
            Mode::Registers => self.register_items(),
            Mode::Marks => self.mark_items(),
            Mode::Jumps => self.jump_items(),
            Mode::History => self.history_items(),
            Mode::Pins => self.pin_items(),
            // Opened by a click on a breadcrumb, which knows what to list.
            Mode::Crumbs => return,
            Mode::Replace => {
                input = self.replace_text.clone();
                Vec::new()
            }
            Mode::NewPath => {
                self.new_path();
                return;
            }
            Mode::RenamePath => {
                self.rename_path();
                return;
            }
            Mode::Commit => {
                self.scm_commit_prompt();
                return;
            }
            // Opened by `c` in a review tab, which knows the hunk.
            Mode::ReviewComment | Mode::Annotate => return,
            Mode::ProjectReplace => {
                self.replace_in_project();
                return;
            }
            Mode::Search => {
                // The selected text, else empty: Resume Last Picker (Space ;) brings back the
                // last search.
                input = self.current().and_then(|e| e.selected_text()).filter(|t| !t.contains('\n')).unwrap_or_default();
                self.search_items(&input)
            }
        };
        if !matches!(mode, Mode::Find | Mode::Replace) {
            self.replacing = false;
        }
        self.palette_origin = self.current().map(|e| (e.cursor, e.anchor, e.scroll_line));
        self.palette = Some(Palette::new(mode, items, input));
        // Color Theme starts on the theme in use.
        if mode == Mode::Themes
            && let Some(p) = self.palette.as_mut()
            && let Some(i) = p.matches.iter().position(|m| p.items[m.item].label == self.theme_setting)
        {
            p.selected = i;
        }
        // An empty Find keeps the last query for n and N until something is typed.
        if mode == Mode::Find && self.palette.as_ref().is_some_and(|p| !p.input.is_empty()) {
            self.find_live();
        }
    }

    /// The open editors for Go to Open Editor: name, folder, the current one marked.
    fn buffer_items(&self) -> Vec<Item> {
        let current = self.active;
        self.tabs
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let path = e.file.path.clone();
                let folder = path
                    .as_deref()
                    .and_then(|p| p.parent())
                    .map(|d| self.relative(d))
                    .filter(|d| !d.is_empty())
                    .unwrap_or_default();
                let mut detail = folder;
                if e.file.is_dirty() {
                    detail = if detail.is_empty() { "modified".into() } else { format!("{detail} · modified") };
                }
                if i == current {
                    detail = if detail.is_empty() { "current".into() } else { format!("{detail} · current") };
                }
                Item { label: e.file.name(), detail, target: Target::Tab(i, path) }
            })
            .collect()
    }

    /// The current file's definitions for Go to Symbol.
    fn symbol_items(&mut self) -> Vec<Item> {
        let icons = self.icons;
        let Some(editor) = self.editor() else { return Vec::new() };
        let symbols = editor.file.symbols();
        symbols
            .into_iter()
            .map(|s| {
                let pos = editor.file.text.byte_to_char(s.byte);
                let line = editor.line_of(pos) + 1;
                Item {
                    label: s.name,
                    detail: format!("{} {}  {line}", icons.symbol(&s.kind), s.kind),
                    target: Target::Position(pos),
                }
            })
            .collect()
    }

    /// Switches between Go to File, Go to Symbol (@) and Go to Line (:) as the first
    /// character of the input changes, like VS Code's ⌘P.
    fn palette_retarget(&mut self) {
        let Some(p) = self.palette.as_ref() else { return };
        let first = p.input.chars().next();
        let wanted = match (p.mode, first) {
            (Mode::Files, Some('@')) => Mode::Symbols,
            (Mode::Files, Some(':')) => Mode::Line,
            (Mode::Symbols | Mode::Line, f) if f != p.mode.prefix() => Mode::Files,
            _ => return,
        };
        if wanted != Mode::Files && self.tabs.is_empty() {
            return;
        }
        let input = p.input.clone();
        let items = match wanted {
            Mode::Files => self.files_recent_first(),
            Mode::Symbols => self.symbol_items(),
            _ => Vec::new(),
        };
        self.palette = Some(Palette::new(wanted, items, input));
    }

    /// Go to Symbol shows the selected symbol in the Editor while choosing.
    fn palette_preview(&mut self) {
        let Some(p) = self.palette.as_ref() else { return };
        // Color Theme shows the selected theme while it is chosen.
        if p.mode == Mode::Themes {
            if let Some(Target::Theme(name)) = p.selected_item().map(|i| &i.target) {
                crate::theme::set(name);
            }
            return;
        }
        if p.mode != Mode::Symbols {
            return;
        }
        let Some(Target::Position(pos)) = p.selected_item().map(|i| &i.target) else { return };
        let pos = *pos;
        if let Some(e) = self.editor() {
            e.place(pos, false);
            self.follow_cursor = true;
        }
    }

    /// Esc in Go to Symbol puts the cursor back where it was.
    pub(crate) fn palette_cancel(&mut self) {
        let mode = self.palette.as_ref().map(|p| p.mode);
        // Esc in Color Theme puts the theme back.
        if mode == Some(Mode::Themes)
            && let Some(before) = self.theme_before.take()
        {
            crate::theme::set(&before);
        }
        self.remember_picker();
        self.replacing_project = false;
        self.project_replace_armed = None;
        if mode == Some(Mode::Symbols)
            && let Some((cursor, anchor, scroll)) = self.palette_origin
            && let Some(e) = self.editor()
        {
            e.cursor = cursor.min(e.len());
            e.anchor = anchor.map(|a| a.min(e.len()));
            e.scroll_line = scroll;
            self.follow_cursor = false;
        }
    }

    /// Find selects the first match from where Find was opened, as the query changes.
    fn find_live(&mut self) {
        let Some(query) = self.palette.as_ref().map(|p| p.input.clone()) else { return };
        self.find_query = query.clone();
        let origin = self.find_origin;
        let Some(editor) = self.editor() else { return };
        let matches = editor.find_all(&query);
        let hit = matches.iter().find(|m| m.0 >= origin).or(matches.first()).copied();
        if let Some((a, b)) = hit {
            editor.select(a, b);
        }
        self.follow_cursor = true;
    }

    /// Find Next and Find Previous, from the cursor, wrapping around.
    fn find_step(&mut self, forward: bool) {
        let query = self.find_query.clone();
        let Some(editor) = self.editor() else { return };
        let matches = editor.find_all(&query);
        if matches.is_empty() {
            self.message = Some(if query.is_empty() { "Nothing to find yet".into() } else { "No results".into() });
            return;
        }
        let (start, end) = editor.selection().unwrap_or((editor.cursor, editor.cursor));
        let hit = if forward {
            matches.iter().find(|m| m.0 >= end && m.0 != start).or(matches.first())
        } else {
            matches.iter().rev().find(|m| m.0 < start).or(matches.last())
        };
        if let Some(&(a, b)) = hit {
            editor.select(a, b);
        }
        self.follow_cursor = true;
    }

    /// Find in Project results for a query of two characters or more.
    fn search_items(&mut self, query: &str) -> Vec<Item> {
        self.search_query = query.to_string();
        if query.chars().count() < 2 {
            return Vec::new();
        }
        palette::search_project(&self.root, query, 2000)
    }

    /// Replaces the selected match, then selects the next one.
    pub fn replace_one(&mut self) {
        let query = self.find_query.clone();
        let text = self.replace_text.clone();
        let Some(editor) = self.editor() else { return };
        let matches = editor.find_all(&query);
        let Some(sel) = editor.selection().filter(|s| matches.contains(s)) else {
            self.find_step(true);
            return;
        };
        editor.replace_range(sel.0, sel.1, &text);
        let after = sel.0 + text.chars().count();
        editor.set_cursor(after);
        let matches = editor.find_all(&query);
        match matches.iter().find(|m| m.0 >= after).or(matches.first()) {
            Some(&(a, b)) => editor.select(a, b),
            None => self.message = Some("All replaced".into()),
        }
        self.follow_cursor = true;
    }

    /// Replaces every match as one undo step.
    pub fn replace_all(&mut self) {
        let query = self.find_query.clone();
        let text = self.replace_text.clone();
        let Some(editor) = self.editor() else { return };
        let matches = editor.find_all(&query);
        if matches.is_empty() {
            self.message = Some("No results".into());
            return;
        }
        editor.begin_group();
        for &(a, b) in matches.iter().rev() {
            editor.replace_range(a, b, &text);
        }
        editor.end_group();
        self.palette = None;
        self.replacing = false;
        self.message = Some(format!("Replaced {} occurrences", matches.len()));
        self.follow_cursor = true;
    }

    /// "3 of 12" for the Find box.
    pub fn find_status(&self) -> String {
        let Some(editor) = self.current() else { return String::new() };
        if self.find_query.is_empty() {
            return String::new();
        }
        let matches = editor.find_all(&self.find_query);
        if matches.is_empty() {
            return "No results".into();
        }
        let at = editor.selection().and_then(|s| matches.iter().position(|m| *m == s));
        match at {
            Some(i) => format!("{} of {}", i + 1, matches.len()),
            None => format!("{} results", matches.len()),
        }
    }

    pub(crate) fn palette_accept(&mut self, shift: bool) {
        let Some(palette) = self.palette.as_ref() else { return };
        let mode = palette.mode;
        match palette.mode {
            Mode::Search if self.replacing_project => {
                self.replacing_project = false;
                self.project_replace_prompt();
            }
            Mode::ProjectReplace => self.project_replace_accept(),
            Mode::Settings => {
                if let Some(Target::Setting(key)) = palette.selected_item().map(|i| &i.target) {
                    let key = *key;
                    self.next_setting(key);
                }
            }
            // Replace: the query is set, now the replacement.
            Mode::Find if self.replacing => {
                if !self.find_query.is_empty() {
                    self.open_palette(Mode::Replace);
                }
            }
            Mode::Find => self.find_step(!shift),
            Mode::Replace => self.replace_one(),
            Mode::NewPath => {
                let input = palette.input.clone();
                self.palette = None;
                self.create_path(&input);
            }
            Mode::RenamePath => {
                let input = palette.input.clone();
                self.palette = None;
                self.move_path(&input);
            }
            Mode::Commit => {
                let input = palette.input.clone();
                self.palette = None;
                self.scm_commit(&input);
            }
            Mode::ReviewComment => {
                let input = palette.input.clone();
                self.palette = None;
                self.review_comment(&input);
            }
            Mode::Annotate => {
                let input = palette.input.clone();
                self.palette = None;
                self.annotate(&input);
            }
            Mode::Line => {
                let input = palette.input.trim_start_matches(':').to_string();
                self.palette = None;
                self.ex.remember(input.trim_start());
                // The end of the line counts: `:norm Ahi ` types the space.
                if self.ex_command(input.trim_start()) {
                    return;
                }
                let mut parts = input.split(':').map(|p| p.trim().parse::<usize>().ok());
                if let Some(Some(line)) = parts.next() {
                    let col = parts.next().flatten().unwrap_or(1);
                    if let Some(editor) = self.editor() {
                        editor.go_to_line(line.saturating_sub(1), col.saturating_sub(1));
                    }
                    self.follow_cursor = true;
                }
            }
            Mode::SaveAs => {
                let input = palette.input.clone();
                self.palette = None;
                self.save_as(&input);
            }
            Mode::Rename => {
                let input = palette.input.clone();
                self.palette = None;
                self.rename(&input);
            }
            Mode::StashMessage => {
                let input = palette.input.clone();
                self.palette = None;
                self.stash_push(&input);
            }
            Mode::PrComment | Mode::PrReviewBody => {
                let input = palette.input.clone();
                self.palette = None;
                if mode == Mode::PrComment {
                    self.pr_comment(&input);
                } else {
                    self.pr_submit(&input);
                }
            }
            Mode::PullRequests | Mode::PrVerdict => {
                let target = palette.selected_item().and_then(|i| if let Target::Git(n) = i.target { Some(n) } else { None });
                if mode == Mode::PullRequests {
                    self.pr_list_accept(target);
                } else {
                    self.pr_verdict_accept(target);
                }
            }
            Mode::GitHistory | Mode::GitLog | Mode::GitRefs | Mode::Branches | Mode::Worktrees | Mode::Stashes => {
                let target = palette.selected_item().and_then(|i| if let Target::Git(n) = i.target { Some(n) } else { None });
                self.git_picker_accept(mode, target);
            }
            Mode::Commands
            | Mode::Files
            | Mode::Buffers
            | Mode::Review
            | Mode::Themes
            | Mode::Symbols
            | Mode::References
            | Mode::Problems
            | Mode::CodeActions
            | Mode::Surround
            | Mode::Search
            | Mode::CallHierarchy { .. }
            | Mode::Diagnostics { .. }
            | Mode::Keymaps
            | Mode::Registers
            | Mode::Marks
            | Mode::Jumps
            | Mode::History
            | Mode::Pins
            | Mode::Crumbs
            | Mode::Todos
            | Mode::Tool(_) => {
                let target = palette.selected_item().map(|i| match &i.target {
                    Target::Action(a) => Target::Action(*a),
                    Target::File(p) => Target::File(p.clone()),
                    Target::Position(pos) => Target::Position(*pos),
                    Target::Location(p, at, utf8) => Target::Location(p.clone(), at.clone(), *utf8),
                    Target::CodeAction(i) => Target::CodeAction(*i),
                    Target::Setting(k) => Target::Setting(k),
                    Target::Group(p) => Target::Group(p.clone()),
                    Target::Tab(i, p) => Target::Tab(*i, p.clone()),
                    Target::Review(i) => Target::Review(*i),
                    Target::Theme(t) => Target::Theme(t),
                    Target::Git(i) => Target::Git(*i),
                    Target::Register(c) => Target::Register(*c),
                    Target::Ex(cmd) => Target::Ex(cmd.clone()),
                    Target::Folder(p) => Target::Folder(p.clone()),
                    Target::Tool(v) => Target::Tool(v.clone()),
                    Target::Surround(i) => Target::Surround(*i),
                });
                self.remember_picker();
                match target {
                    Some(Target::Action(a)) => self.run(a),
                    Some(Target::File(p)) => self.open(&p),
                    Some(Target::Position(pos)) => {
                        if let Some(e) = self.editor() {
                            e.place(pos, false);
                        }
                        self.follow_cursor = true;
                    }
                    Some(Target::Location(path, at, utf8)) => {
                        self.open_at(&path, &at, utf8);
                        // Find in Project selects the text it found.
                        if mode == Mode::Search {
                            let n = self.search_query.chars().count();
                            if let Some(e) = self.editor() {
                                let at = e.cursor;
                                e.select(at, (at + n).min(e.len()));
                            }
                        }
                    }
                    Some(Target::CodeAction(i)) => self.run_code_action(i),
                    Some(Target::Surround(i)) => self.surround_apply(i),
                    Some(Target::Setting(_)) => {}
                    // A file heading opens the file.
                    Some(Target::Group(p)) => self.open(&p),
                    Some(Target::Tab(i, _)) if i < self.tabs.len() => {
                        self.vim_reset();
                        self.active = i;
                        self.focus = Focus::Editor;
                        self.follow_cursor = true;
                    }
                    Some(Target::Tab(..)) => {}
                    Some(Target::Review(i)) => self.open_review(i),
                    Some(Target::Theme(name)) => self.choose_theme(name),
                    Some(Target::Tool(value)) => {
                        if let Mode::Tool(picker) = mode {
                            self.tool_accept(picker, value);
                        }
                    }
                    Some(Target::Register(c)) => self.paste_register(c),
                    Some(Target::Folder(p)) => self.open_crumbs_folder(&p),
                    Some(Target::Ex(cmd)) => {
                        self.open_ex_prompt(&format!(":{cmd}"));
                        self.palette_accept(false);
                    }
                    Some(Target::Git(_)) | None => {}
                }
            }
        }
    }

    /// Telescope's Normal mode inside a picker: j/k move, gg/G jump, Enter opens, i/a go back
    /// to typing, Esc or q closes.
    fn palette_normal_key(&mut self, chord: Chord, ev: &KeyEvent) {
        let Some(p) = self.palette.as_mut() else { return };
        let g = std::mem::take(&mut p.pending_g);
        match (chord.mods, chord.key) {
            (_, KeyCode::Esc) => {
                self.palette_cancel();
                return;
            }
            (m, KeyCode::Enter) => {
                self.palette_accept(m & SHIFT != 0);
                return;
            }
            (0, KeyCode::Up) => p.up(),
            (0, KeyCode::Down) => p.down(),
            (m, KeyCode::Char(c)) if m & (CMD | CTRL | ALT) == 0 => {
                let c = match ev.code {
                    KeyCode::Char(original) => original,
                    _ => c,
                };
                match c {
                    'j' => p.down(),
                    'k' => p.up(),
                    'G' => p.bottom(),
                    'g' if g => p.top(),
                    'g' => p.pending_g = true,
                    'i' | 'a' => p.normal = false,
                    'q' => {
                        self.palette_cancel();
                        return;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        self.palette_preview();
    }

    /// Opens the `:` prompt with `text` typed in (vim's Visual `:` starts with `:'<,'>`).
    pub fn open_ex_prompt(&mut self, text: &str) {
        self.open_palette(Mode::Line);
        if let Some(p) = self.palette.as_mut() {
            p.input = text.to_string();
            p.cursor = text.chars().count();
        }
    }

    fn palette_key(&mut self, chord: Chord, ev: &KeyEvent) {
        // The branch and stash pickers' own keys (src/branches.rs).
        if self.git_palette_key(chord, ev) {
            return;
        }
        if self.call_hierarchy_key(chord, ev) || self.picker_key(chord, ev) || self.pins_key(chord, ev) || self.tool_palette_key(chord, ev) {
            return;
        }
        // Up and Down in the `:` prompt walk the command history.
        if chord.mods == 0
            && matches!(chord.key, KeyCode::Up | KeyCode::Down)
            && let Some(p) = self.palette.as_mut()
            && p.mode == Mode::Line
        {
            let shown = p.input.trim_start_matches(':').to_string();
            if let Some(next) = self.ex.walk(&shown, chord.key == KeyCode::Up)
                && let Some(p) = self.palette.as_mut()
            {
                p.input = format!(":{next}");
                p.cursor = p.input.chars().count();
            }
            return;
        }
        let vim = self.vim.is_some();
        let Some(p) = self.palette.as_mut() else { return };
        let action = self.keymap.get(&chord);
        let mode = p.mode;
        // Telescope's moves, in every list: ⌃j and ⌃n down, ⌃k and ⌃p up.
        if mode.has_list() && chord.mods == CTRL {
            match chord.key {
                // Telescope's ⌃Q: the listed places become the quickfix list.
                KeyCode::Char('q') => {
                    self.quickfix_from_picker();
                    return;
                }
                KeyCode::Char('j' | 'n') => {
                    p.down();
                    self.palette_preview();
                    return;
                }
                KeyCode::Char('k' | 'p') => {
                    p.up();
                    self.palette_preview();
                    return;
                }
                _ => {}
            }
        }
        if p.normal {
            self.palette_normal_key(chord, ev);
            return;
        }
        match (chord.mods, chord.key) {
            // With vim mode on, the first Esc leaves the input for the picker's Normal mode.
            (_, KeyCode::Esc) if vim && mode.has_normal() => {
                p.normal = true;
                p.pending_g = false;
                return;
            }
            (_, KeyCode::Esc) => {
                self.palette_cancel();
                return;
            }
            (m, KeyCode::Enter) if mode == Mode::Replace && m & (ALT | CMD | CTRL) != 0 => {
                self.replace_all();
                return;
            }
            (m, KeyCode::Enter) => {
                self.palette_accept(m & SHIFT != 0);
                return;
            }
            (0, KeyCode::Up) => p.up(),
            (0, KeyCode::Down) => p.down(),
            (0, KeyCode::Left) => p.left(),
            (0, KeyCode::Right) => p.right(),
            (0, KeyCode::Home) => p.home(),
            (0, KeyCode::End) => p.end(),
            (0, KeyCode::Backspace) | (SHIFT, KeyCode::Backspace) => p.backspace(),
            (ALT, KeyCode::Backspace) | (CTRL, KeyCode::Backspace) | (CMD, KeyCode::Backspace) => p.delete_word(),
            (m, KeyCode::Char(c)) if m & (CMD | CTRL | ALT) == 0 => {
                let typed = match ev.code {
                    KeyCode::Char(original) => original,
                    _ => c,
                };
                p.insert(&typed.to_string());
            }
            _ => match action {
                Some(Action::Paste) => {
                    let (text, _) = self.clipboard.paste();
                    if let Some(p) = self.palette.as_mut() {
                        p.insert(&text);
                    }
                }
                Some(
                    a @ (Action::CommandPalette
                    | Action::GoToFile
                    | Action::GoToLine
                    | Action::GoToSymbol
                    | Action::Find),
                ) => {
                    let wanted = match a {
                        Action::CommandPalette => Mode::Commands,
                        Action::GoToFile => Mode::Files,
                        Action::GoToLine => Mode::Line,
                        Action::GoToSymbol => Mode::Symbols,
                        _ => Mode::Find,
                    };
                    if wanted == mode && mode == Mode::Find {
                        self.palette = None;
                    } else {
                        self.open_palette(wanted);
                    }
                    return;
                }
                Some(Action::FindNext) if mode == Mode::Find => self.find_step(true),
                Some(Action::FindPrevious) if mode == Mode::Find => self.find_step(false),
                Some(Action::ShowShortcuts) => {
                    self.run(Action::ShowShortcuts);
                    return;
                }
                _ => {}
            },
        }
        if matches!(chord.key, KeyCode::Char(_) | KeyCode::Backspace) {
            self.palette_input_changed();
        } else if mode == Mode::Replace
            && let Some(p) = self.palette.as_ref()
        {
            self.replace_text = p.input.clone();
        }
        self.palette_preview();
    }

    /// After the palette's input changed, by typing or by a paste: Find in File and Find in
    /// Project search again, Replace keeps the text, and Go to File follows a typed @ or :.
    fn palette_input_changed(&mut self) {
        let Some(mode) = self.palette.as_ref().map(|p| p.mode) else { return };
        if mode == Mode::Find {
            self.find_live();
        }
        if mode == Mode::Search {
            let input = self.palette.as_ref().map(|p| p.input.clone()).unwrap_or_default();
            let items = self.search_items(&input);
            if let Some(p) = self.palette.as_mut() {
                p.items = items;
                p.filter();
            }
        }
        if mode == Mode::Replace
            && let Some(p) = self.palette.as_ref()
        {
            self.replace_text = p.input.clone();
        }
        self.palette_retarget();
    }

    // ---- actions ---------------------------------------------------------------------

    pub fn run(&mut self, action: Action) {
        let confirmed = self.confirm.take() == Some(action);
        if self.zen_before(action) {
            return;
        }
        if action.is_editing() && (self.focus != Focus::Editor || self.tabs.is_empty()) {
            return;
        }
        self.follow_cursor = true;
        let page = self.layout.text.height.max(1) as usize;
        match action {
            Action::NewFile => {
                self.tabs.push(Editor::new(File::untitled()));
                self.active = self.tabs.len() - 1;
                self.focus = Focus::Editor;
            }
            Action::Save => self.save(),
            Action::SaveAs => {
                if !self.tabs.is_empty() {
                    self.open_palette(Mode::SaveAs);
                }
            }
            Action::CloseEditor => self.close_editor(false),
            Action::Quit => self.quit(false),
            Action::CommandPalette => self.open_palette(Mode::Commands),
            Action::ShowShortcuts => {
                // Context first: the sections for where the user is, before the palette closes.
                let context = Help::context_of(self);
                self.palette = None;
                self.help = Some(Help::new(context));
            }
            Action::ToggleVimMode => self.toggle_vim(),
            Action::ShowUndoTree => self.open_undo_tree(),
            Action::UndoOlder | Action::UndoNewer => self.undo_time(action == Action::UndoNewer, 1),
            Action::SpellNext | Action::SpellPrevious | Action::SpellSuggest | Action::SpellAddWord | Action::SpellMarkWrong => self.run_spell(action),
            Action::SplitEditor => self.split_editor(),
            Action::FocusNextEditor => self.focus_pane((self.pane + 1) % self.panes.len().max(1)),
            Action::FocusPreviousEditor => {
                let n = self.panes.len().max(1);
                self.focus_pane((self.pane + n - 1) % n);
            }
            Action::CloseSplit => self.close_split(),
            Action::RunTest => self.run_test(crate::testrun::Scope::Here),
            Action::RunFileTests => self.run_test(crate::testrun::Scope::File),
            Action::RerunTest => self.rerun_test(),
            Action::CloseTestResults => self.test = None,
            Action::SendRequest => self.send_request(),
            Action::PickHttpEnvironment => self.pick_http_env(),
            Action::RunStatement => self.run_statement(),
            Action::SelectPythonInterpreter => self.pick_python(),
            Action::PickDatabase => self.pick_connection(crate::toolbox::Picker::DbConnection),
            Action::BrowseDatabase => self.browse_database(),
            Action::RunTask => self.pick_task(),
            Action::RerunTask => self.rerun_task(),
            Action::ToggleZen => self.toggle_zen(),
            Action::ToggleRichUi => self.toggle_rich_ui(),
            Action::ToggleMaximize => self.toggle_maximize(),
            Action::StartDebugging => self.start_debugging(),
            Action::StopDebugging => self.stop_debugging(),
            Action::StepOver => self.step("next"),
            Action::StepInto => self.step("stepIn"),
            Action::StepOut => self.step("stepOut"),
            Action::ToggleBreakpoint => self.toggle_breakpoint_here(),
            Action::ToggleReadDocs
                if self.current().and_then(|e| e.file.language).and_then(crate::csv::separator).is_some() =>
            {
                let here = self.current().and_then(|e| e.file.path.clone().map(|p| (p, e.file.revision())));
                let on = self.csv_table.as_ref().is_some_and(|t| Some(t) == here.as_ref());
                self.csv_table = if on { None } else { here };
                self.message = Some(
                    if self.csv_table.is_some() { "Table view: Space m (or an edit) shows the text" } else { "Text view" }.into(),
                );
                if !on && self.csv_table.is_none() {
                    self.message = Some("Save the file first to see it as a table".into());
                }
            }
            Action::ToggleReadDocs if self.current().and_then(|e| e.file.language) == Some(crate::syntax::Language::Markdown) => {
                self.read_docs = !self.read_docs;
                self.message = Some(
                    if self.read_docs { "Markdown: reading view (the cursor's line stays editable)" } else { "Markdown: text" }.into(),
                );
            }
            Action::OpenPreviewToSide => self.open_preview(),
            Action::ToggleReadDocs => {
                self.read_docs = !self.read_docs;
                self.message = Some(
                    if self.read_docs { "Doc comments: reading mode (the one at the cursor stays editable)" } else { "Doc comments: editing mode" }
                        .into(),
                );
            }
            Action::GoToDefinition => self.go_to_definition(),
            Action::FindReferences => self.find_references(),
            Action::ShowCallHierarchy => self.show_call_hierarchy(),
            Action::Hover => self.hover(),
            Action::TriggerCompletion => self.trigger_completion(),
            Action::RenameSymbol => self.start_rename(),
            Action::CodeActions => self.code_actions(),
            Action::JoinArguments
            | Action::SplitArguments
            | Action::MoveArgumentLeft
            | Action::MoveArgumentRight
            | Action::MoveStatementUp
            | Action::MoveStatementDown
            | Action::RemoveSurrounding => self.structural_edit(action),
            Action::SurroundWith => self.surround_with(),
            Action::ShowProblems => self.show_problems(),
            Action::NextProblem => self.jump_diagnostic(true, 1, false),
            Action::ShowTodos => self.show_todos(),
            Action::NextTodo => self.jump_todo(true, 1),
            Action::PreviousTodo => self.jump_todo(false, 1),
            Action::PreviousProblem => self.jump_diagnostic(false, 1, false),
            Action::ShowLineDiagnostics => self.show_line_diagnostics(),
            Action::ShowQuickfix => {
                self.quickfix_ex("copen");
            }
            Action::NextQuickfix => self.quickfix_step(true, 1),
            Action::PreviousQuickfix => self.quickfix_step(false, 1),
            Action::ProblemsToQuickfix => self.quickfix_from_diagnostics(),
            Action::ShowDiagnostics => self.open_picker(Mode::Diagnostics { severity: 0 }),
            Action::ShowKeymaps => self.open_picker(Mode::Keymaps),
            Action::ShowRegisters => self.open_picker(Mode::Registers),
            Action::ShowMarks => self.open_picker(Mode::Marks),
            Action::ShowJumps => self.open_picker(Mode::Jumps),
            Action::ShowCommandHistory => self.open_picker(Mode::History),
            Action::ResumePicker => self.resume_picker(),
            Action::PinFile => self.toggle_pin(),
            Action::ShowPins => self.show_pins(),
            Action::ToggleOutline => self.toggle_outline(),
            Action::GoToFile => self.open_palette(Mode::Files),
            Action::GoToOpenEditor => self.open_palette(Mode::Buffers),
            Action::PickTheme => self.open_palette(Mode::Themes),
            Action::AnnotateLines => self.annotate_prompt(),
            Action::RemoveAnnotations => self.annotations_remove_here(),
            Action::ReviewAgentWork => {
                if self.git.top.is_none() {
                    self.message = Some("Not a Git repository".into());
                } else {
                    self.open_palette(Mode::Review);
                }
            }
            Action::FileHistory => self.file_history(),
            Action::GitLog => self.git_log(),
            Action::CompareWithBranch => self.compare_picker(),
            Action::Branches => self.branch_picker(),
            Action::Worktrees => self.worktree_picker(),
            Action::StashChanges => self.stash_prompt(),
            Action::StashList => self.stash_list(),
            Action::Lazygit => self.open_lazygit(),
            Action::PullRequests => self.pull_requests(false),
            Action::CheckoutPullRequest => self.pull_requests(true),
            Action::GoToLine => {
                if !self.tabs.is_empty() {
                    self.open_palette(Mode::Line);
                }
            }
            Action::Find => {
                if !self.tabs.is_empty() {
                    self.focus = Focus::Editor;
                    self.replacing = false;
                    self.open_palette(Mode::Find);
                }
            }
            Action::FindInProject => {
                self.replacing_project = false;
                self.open_palette(Mode::Search);
            }
            Action::ReplaceInProject => self.replace_in_project(),
            Action::OpenSettings => self.open_settings(),
            Action::ConflictYours | Action::ConflictTheirs | Action::ConflictBoth | Action::ConflictBase => {
                use crate::conflict::Choice;
                let choice = match action {
                    Action::ConflictYours => Choice::Yours,
                    Action::ConflictTheirs => Choice::Theirs,
                    Action::ConflictBoth => Choice::Both,
                    _ => Choice::Base,
                };
                if !self.resolve_conflict(Some(choice)) {
                    self.message = Some("The cursor is not in a merge conflict".into());
                }
            }
            Action::NextConflict | Action::PreviousConflict => {
                if !self.jump_conflict(action == Action::NextConflict) {
                    self.message = Some("No merge conflicts in this file".into());
                }
            }
            Action::NewPath => self.new_path(),
            Action::FormatDocument => self.format_document(),
            Action::Fold => self.with_editor(Editor::fold),
            Action::Unfold => self.with_editor(Editor::unfold),
            Action::ToggleFold => self.with_editor(Editor::toggle_fold),
            Action::FoldAll => self.with_editor(Editor::fold_all),
            Action::UnfoldAll => self.with_editor(|e| e.folds.clear()),
            Action::OpenRecent => self.open_recent(),
            Action::ToggleTerminal => self.toggle_terminal(),
            Action::NewTerminal => self.new_terminal(),
            Action::KillTerminal => self.kill_terminal(),
            Action::ShowSourceControl => self.toggle_scm(),
            Action::ToggleBlame => self.toggle_blame(),
            Action::GitPull => self.git_sync(false),
            Action::GitPush => self.git_sync(true),
            Action::Discard => self.discard(confirmed),
            Action::StageHunk => self.stage_hunk(),
            Action::PreviewHunk => self.preview_hunk(),
            Action::ResetHunk => self.reset_hunk(),
            Action::NextHunk | Action::PreviousHunk => self.jump_hunk(action == Action::NextHunk, 1),
            Action::ToggleInlayHints => {
                self.lsp.inlay_on = !self.lsp.inlay_on;
                if !self.lsp.inlay_on {
                    for e in self.tabs.iter_mut() {
                        e.inlay.clear();
                    }
                }
                self.lsp.inlay_asked.clear();
                self.message = Some(if self.lsp.inlay_on { "Inlay hints on" } else { "Inlay hints off" }.into());
            }
            Action::ToggleScmTree => {
                self.scm.list = !self.scm.list;
                let keep = self.scm.selected_file().map(|(r, s, _)| (r.to_string(), s));
                self.scm.rebuild();
                self.scm.selected = keep
                    .and_then(|(rel, staged)| self.scm.rows.iter().position(|r| matches!(r, crate::scm::Row::File { rel: r2, staged: s2, .. } if *r2 == rel && *s2 == staged)))
                    .unwrap_or(0)
                    .min(self.scm.rows.len().saturating_sub(1));
                self.message = Some(if self.scm.list { "Source Control as a list" } else { "Source Control as a tree" }.into());
            }
            Action::ToggleDiffLayout => {
                self.diff_layout = self.diff_layout.toggled(self.diff_split_shown);
                self.follow_cursor = true;
                self.message = Some(match self.diff_layout {
                    crate::diffview::Layout::Split => "Diffs side by side (t switches)",
                    _ => "Diffs in one column (t switches)",
                }
                .into());
            }
            Action::ToggleWrap => {
                self.wrap = !self.wrap;
                for e in self.tabs.iter_mut() {
                    e.scroll_col = 0;
                    e.forget_column();
                }
                self.follow_cursor = true;
                self.message = Some(if self.wrap { "Word wrap on" } else { "Word wrap off" }.into());
            }
            Action::GoToImplementation => self.go_to("textDocument/implementation", "implementation"),
            Action::GoToTypeDefinition => self.go_to("textDocument/typeDefinition", "type definition"),
            Action::SignatureHelp => self.request_signature(),
            Action::RenamePath => self.rename_path(),
            Action::DeletePath => self.delete_path(confirmed),
            Action::Replace => {
                if !self.tabs.is_empty() {
                    self.focus = Focus::Editor;
                    self.replacing = true;
                    self.open_palette(Mode::Find);
                }
            }
            Action::FindNext => self.find_step(true),
            Action::FindPrevious => self.find_step(false),
            Action::ToggleExplorer => {
                self.show_explorer = !self.show_explorer;
                self.focus = if self.show_explorer && self.tabs.is_empty() { Focus::Explorer } else { Focus::Editor };
            }
            Action::WidenExplorer | Action::NarrowExplorer => {
                let now = self.explorer_width.unwrap_or(self.layout.explorer_edge.right());
                let step: i32 = if action == Action::WidenExplorer { 4 } else { -4 };
                self.explorer_width = Some((now as i32 + step).max(EXPLORER_MIN as i32) as u16);
                self.show_explorer = true;
            }
            Action::FocusExplorer => {
                self.show_explorer = true;
                self.show_scm = false;
                self.focus = Focus::Explorer;
            }
            // Between the side panel and the file: Source Control when it is the side panel
            // shown (to and from its diff tab), else the Explorer.
            Action::ToggleExplorerFocus => {
                if matches!(self.focus, Focus::Explorer | Focus::SourceControl) {
                    self.run(Action::FocusEditor);
                } else if self.show_scm && self.show_explorer {
                    self.focus = Focus::SourceControl;
                } else {
                    self.run(Action::FocusExplorer);
                }
            }
            Action::FocusEditor => {
                if self.tabs.is_empty() {
                    self.message = Some("No file is open".into());
                } else {
                    self.focus_pane(self.pane);
                }
            }
            Action::FocusLeft => self.focus_left(),
            Action::FocusRight => self.focus_right(),
            Action::NextTab | Action::PreviousTab => {
                if !self.tabs.is_empty() {
                    let n = self.tabs.len();
                    self.active = if action == Action::NextTab { (self.active + 1) % n } else { (self.active + n - 1) % n };
                    self.focus = Focus::Editor;
                }
            }
            Action::Tab1
            | Action::Tab2
            | Action::Tab3
            | Action::Tab4
            | Action::Tab5
            | Action::Tab6
            | Action::Tab7
            | Action::Tab8
            | Action::Tab9 => {
                let n = action.id()[4..].parse::<usize>().unwrap_or(1);
                if !self.tabs.is_empty() {
                    self.active = if n == 9 { self.tabs.len() - 1 } else { (n - 1).min(self.tabs.len() - 1) };
                    self.focus = Focus::Editor;
                }
            }
            Action::Copy => {
                if let Some((text, whole)) = self.current().map(|e| e.copy_text()) {
                    self.clipboard.copy(text, whole);
                }
            }
            Action::Cut => {
                if let Some((text, whole)) = self.editor().map(|e| e.cut()) {
                    self.clipboard.copy(text, whole);
                }
            }
            Action::Paste => {
                let (text, whole) = self.clipboard.paste();
                if let Some(e) = self.editor() {
                    e.paste_each(&text, whole);
                }
            }
            Action::ToggleComment => {
                if let Some(e) = self.editor() {
                    e.single_cursor();
                    if !e.toggle_comment() {
                        self.message = Some("This file type has no line comments".into());
                    }
                }
            }
            Action::GoToSymbol => {
                if !self.tabs.is_empty() {
                    self.open_palette(Mode::Symbols);
                }
            }
            Action::AddNextMatch => {
                if let Some(e) = self.editor()
                    && !e.add_next_match()
                {
                    self.message = Some("No more matches".into());
                }
            }
            _ => {
                let Some(e) = self.tabs.get_mut(self.active) else { return };
                // Typing, deleting and moving happen at every cursor; everything else first
                // goes back to one cursor.
                let per_cursor = matches!(
                    action,
                    Action::Newline
                        | Action::DeleteLeft
                        | Action::DeleteRight
                        | Action::DeleteWordLeft
                        | Action::DeleteToLineStart
                        | Action::Indent
                        | Action::CursorLeft
                        | Action::CursorRight
                        | Action::CursorUp
                        | Action::CursorDown
                        | Action::CursorWordLeft
                        | Action::CursorWordRight
                        | Action::CursorLineStart
                        | Action::CursorLineEnd
                        | Action::SelectLeft
                        | Action::SelectRight
                        | Action::SelectUp
                        | Action::SelectDown
                        | Action::SelectWordLeft
                        | Action::SelectWordRight
                        | Action::SelectLineStart
                        | Action::SelectLineEnd
                        | Action::AddCursorAbove
                        | Action::AddCursorBelow
                );
                if per_cursor {
                    e.each(|e| apply(e, action, page));
                } else {
                    e.single_cursor();
                    apply(e, action, page);
                }
            }
        }
    }

    // ---- input -----------------------------------------------------------------------

    pub fn handle(&mut self, event: Event) {
        match event {
            Event::Key(ev) if ev.kind != KeyEventKind::Release => {
                // A vim macro being recorded keeps every key, Insert mode typing included.
                if let Some(v) = self.vim.as_mut()
                    && !v.macro_playing
                    && let Some((_, keys)) = v.macro_rec.as_mut()
                {
                    keys.push(ev);
                }
                self.key(ev);
                self.leaving_check();
            }
            Event::Paste(text) => self.paste_text(&text),
            Event::Mouse(ev) => {
                self.mouse(ev);
                if matches!(ev.kind, MouseEventKind::Down(_)) {
                    self.leaving_check();
                }
            }
            _ => {}
        }
        self.snippet_check();
    }

    fn paste_text(&mut self, text: &str) {
        if let Some(t) = self.gitv.float.as_mut() {
            t.paste(text);
            return;
        }
        if self.palette.is_none()
            && self.focus == Focus::Terminal
            && let Some(t) = self.terminal()
        {
            t.paste(text);
            return;
        }
        if let Some(p) = self.palette.as_mut() {
            p.insert(text);
            self.palette_input_changed();
            self.palette_preview();
        } else if self.focus == Focus::Editor
            && let Some(e) = self.editor()
        {
            // One line per cursor when the text has as many lines as there are cursors.
            e.paste_each(text, false);
            self.follow_cursor = true;
        }
    }

    pub(crate) fn key(&mut self, ev: KeyEvent) {
        // A diff: the cursor rests on one line of each row (see diffview::snap).
        let diff_before = (self.focus == Focus::Editor)
            .then(|| self.current().filter(|e| crate::diffview::is_view(e)).map(|e| (e.line_of(e.cursor), e.file.text.clone())))
            .flatten();
        self.key_dispatch(ev);
        if let Some((before, text)) = diff_before
            && self.focus == Focus::Editor
            && self.vim.as_ref().is_none_or(|v| v.mode == crate::vim::Mode::Normal)
            && self.current().is_some_and(crate::diffview::is_view)
        {
            let split = self.diff_split_shown;
            let Some(e) = self.editor() else { return };
            // In another text (lines opened, a hunk staged) the line before says nothing.
            let before = e.file.text.is_instance(&text).then_some(before);
            crate::diffview::snap(e, before, split);
        }
    }

    fn key_dispatch(&mut self, ev: KeyEvent) {
        // lazygit's floating window takes every key until it quits.
        if let Some(t) = self.gitv.float.as_mut() {
            t.key(ev);
            return;
        }
        let chord = Chord::from_event(&ev);
        self.message = None;
        // A popup closes on any key; Esc does nothing else.
        if self.popup.take().is_some() && ev.code == KeyCode::Esc {
            return;
        }
        if self.help.is_some() {
            self.help_key(chord, &ev);
            return;
        }
        // q stops a macro being recorded wherever the focus went, not only in the file.
        if chord.mods == 0
            && chord.key == KeyCode::Char('q')
            && self.palette.is_none()
            && !(self.focus == Focus::Editor && !self.tabs.is_empty())
            && self.focus != Focus::Terminal
            && self.vim.as_ref().is_some_and(|v| v.macro_rec.is_some())
        {
            self.stop_macro();
            return;
        }
        // Spelling suggestions (z=) and the Undo Tree take the keys while they show.
        if self.palette.is_none() && (self.spell_popup_key(ev) || self.undo_tree_key(ev)) {
            return;
        }
        // The Terminal panel takes every key but Cmd shortcuts, the one that hides it, and Esc
        // at the shell's prompt.
        if self.focus == Focus::Terminal && self.palette.is_none() && self.terminal_open {
            let action = self.keymap.get(&chord);
            if matches!(action, Some(Action::NextTab | Action::PreviousTab)) {
                // In the panel, ⌃PgDn and ⌃PgUp move between the terminals.
                self.switch_terminal(action == Some(Action::NextTab));
            } else if chord.key == KeyCode::Esc && chord.mods == 0 && self.terminal().is_some_and(|t| t.at_prompt()) {
                // Esc at the shell's prompt goes back to the editor; the panel stays open.
                // With a program running in the shell (vim, fzf, a REPL), Esc is its key.
                self.run(Action::FocusEditor);
            } else if matches!(action, Some(Action::ToggleTerminal | Action::NewTerminal | Action::KillTerminal))
                || (chord.mods & CMD != 0 && action.is_some())
            {
                if let Some(a) = action {
                    self.run(a);
                }
            } else if let Some(t) = self.terminal() {
                t.key(ev);
            }
            return;
        }
        if self.palette.is_none() && self.completion_key(chord) {
            return;
        }
        // An AI suggestion takes Tab and Alt+Right (only with no completion list open).
        if self.palette.is_none() && self.focus == Focus::Editor && self.ai_key(chord) {
            return;
        }
        if self.snippet_key(chord) {
            return;
        }
        // Esc closes parameter hints, and still does its usual job.
        if chord.key == KeyCode::Esc {
            self.signature = None;
        }
        // While stopped in the debugger, F10 steps over (it opens the shortcuts otherwise).
        if chord.mods == 0 && chord.key == KeyCode::F(10) && self.debug_stopped() && self.palette.is_none() {
            self.step("next");
            return;
        }
        // An ended debug session's panel closes with Esc.
        if chord.mods == 0 && chord.key == KeyCode::Esc && self.debug.as_ref().is_some_and(|d| !d.is_live()) && self.palette.is_none() {
            self.debug = None;
            return;
        }
        // Esc closes Test Results when the Editor has nothing of its own to clear.
        if self.focus == Focus::TestResults && self.test.is_none() {
            self.focus = Focus::Editor;
        }
        if self.focus == Focus::TestResults && self.palette.is_none() && self.test_results_key(chord) {
            return;
        }
        if chord.mods == 0 && chord.key == KeyCode::Esc && self.test.is_some() && self.palette.is_none() {
            let plain = self.current().is_none_or(|e| e.extra.is_empty() && e.selection().is_none());
            let vim_idle = self.vim.as_ref().is_none_or(|v| v.mode == vim::Mode::Normal);
            if plain && vim_idle {
                self.test = None;
                return;
            }
        }
        if self.palette.is_some() {
            self.confirm = None;
            self.palette_key(chord, &ev);
            // Back in vim Normal mode a found match is a cursor, not a selection.
            if self.palette.is_none() && self.vim.as_ref().is_some_and(|v| v.mode == vim::Mode::Normal) {
                self.vim_collapse_to_start();
            }
            return;
        }
        // Without a file to type in (welcome screen, Explorer) plain letters are commands,
        // so they work in every terminal, whatever it keeps for itself.
        let no_editor = self.focus != Focus::SourceControl && (self.focus == Focus::Explorer || self.tabs.is_empty());
        // In vim mode Space is the leader there too, with the same hint window, and in
        // Source Control (which stages with s).
        if (no_editor || self.focus == Focus::SourceControl) && let Some(v) = self.vim.as_mut() {
            if v.pending == " " {
                v.pending.clear();
                if let KeyCode::Char(c) = ev.code
                    && chord.mods & (CMD | CTRL | ALT) == 0
                {
                    let c = if chord.mods & SHIFT != 0 { c.to_ascii_uppercase() } else { c };
                    match vim::leader_action(c) {
                        Some(a) => self.run(a),
                        // Space 1 to Space 9: the pinned files.
                        None if matches!(c, '1'..='9') => self.open_pin(c as usize - '0' as usize),
                        None => self.message = Some(format!("Space {c} is not bound. Press ? for all keys")),
                    }
                }
                return;
            }
            if chord.mods == 0 && chord.key == KeyCode::Char(' ') {
                v.pending = " ".into();
                return;
            }
        }
        if no_editor
            && chord.mods & (CMD | CTRL | ALT) == 0
            && let KeyCode::Char(c) = ev.code
            && let Some(action) = letter_command(c, self.tabs.is_empty())
        {
            self.confirm = None;
            self.run(action);
            return;
        }
        // Explorer: a new file or folder, r rename or move, d move to the Trash.
        if self.focus == Focus::Explorer
            && chord.mods == 0
            && let KeyCode::Char(c @ ('a' | 'r' | 'd')) = chord.key
        {
            self.run(match c {
                'a' => Action::NewPath,
                'r' => Action::RenamePath,
                _ => Action::DeletePath,
            });
            return;
        }
        // Any diff tab: F7 and ⇧F7 go to the next and previous change, as ]c and [c do.
        if self.focus == Focus::Editor
            && matches!(chord.mods, 0 | crate::keymap::SHIFT)
            && chord.key == KeyCode::F(7)
            && self.current().is_some_and(crate::diffview::is_view)
        {
            self.jump_diff_hunk(chord.mods == 0, 1);
            return;
        }
        // Any diff tab: Enter on a row of unchanged lines opens them.
        if self.focus == Focus::Editor
            && chord.mods == 0
            && chord.key == KeyCode::Enter
            && self.vim.as_ref().is_none_or(|v| v.mode == crate::vim::Mode::Normal && v.idle())
            && self.diff_unfold()
        {
            return;
        }
        // Merge conflicts: in a conflict ⌥1 ⌥2 ⌥3 ⌥0 ⌥⏎ choose (they go to tabs and Code
        // Actions elsewhere); in a file with conflicts F7 and ⇧F7 move between them.
        if self.focus == Focus::Editor && self.conflict_key(chord) {
            self.confirm = None;
            return;
        }
        // Source Control or a diff tab: d discards (asking first, so it keeps the confirm).
        if chord.mods == 0
            && chord.key == KeyCode::Char('d')
            && (self.focus == Focus::SourceControl
                || (self.focus == Focus::Editor && self.current().is_some_and(|e| e.file.diff_of.is_some())))
        {
            self.run(Action::Discard);
            return;
        }
        // A review tab: a accepts, x rejects (A, X the whole file), c comments, r reads it again. Only
        // with no vim keys pending, so `fa` or `"a` still mean what they say.
        if self.focus == Focus::Editor
            && chord.mods & (CMD | CTRL | ALT) == 0
            && self.current().is_some_and(|e| e.file.review_of.is_some())
            && self.vim.as_ref().is_none_or(|v| v.mode == crate::vim::Mode::Normal && v.idle())
            && let KeyCode::Char(c) = ev.code
            && self.review_key(c)
        {
            return;
        }
        // A history, commit or compare tab: Enter follows a file row or a diff line, r reads it again.
        if self.focus == Focus::Editor
            && chord.mods & (CMD | CTRL | ALT) == 0
            && self.vim.as_ref().is_none_or(|v| v.mode == crate::vim::Mode::Normal && v.idle())
            && let Some(c) = match ev.code {
                KeyCode::Enter => Some('\n'),
                KeyCode::Char(c) => Some(c),
                _ => None,
            }
            && self.git_view_key(c)
        {
            return;
        }
        // Any diff tab: t switches between side by side and one column.
        if self.focus == Focus::Editor
            && chord.mods == 0
            && chord.key == KeyCode::Char('t')
            && self.current().is_some_and(crate::diffview::is_view)
            && self.vim.as_ref().is_none_or(|v| v.mode == crate::vim::Mode::Normal && v.idle())
        {
            self.run(Action::ToggleDiffLayout);
            return;
        }
        // A Source Control diff tab: Enter opens the file at the line under the cursor.
        if self.focus == Focus::Editor
            && chord.mods == 0
            && chord.key == KeyCode::Enter
            && self.current().is_some_and(|e| e.file.diff_of.is_some())
            && self.vim.as_ref().is_none_or(|v| v.mode == crate::vim::Mode::Normal && v.idle())
        {
            self.scm_diff_enter();
            return;
        }
        // A diff tab: s stages (or unstages) the hunk under the cursor.
        if self.focus == Focus::Editor
            && chord.mods == 0
            && chord.key == KeyCode::Char('s')
            && self.current().is_some_and(|e| e.file.diff_of.is_some())
        {
            self.stage_hunk();
            return;
        }
        // vim's : works from the lists beside and under the editors too (:cclose from the
        // Quickfix list), as it does in Neovim's windows.
        if self.vim.is_some()
            && self.palette.is_none()
            && chord.key == KeyCode::Char(':')
            && chord.mods & (CTRL | ALT | CMD) == 0
            && matches!(self.focus, Focus::Quickfix | Focus::Outline | Focus::TestResults | Focus::SourceControl | Focus::Explorer)
        {
            self.run(Action::GoToLine);
            return;
        }
        if self.focus == Focus::Outline && self.outline_key(chord) {
            self.confirm = None;
            return;
        }
        if self.focus == Focus::Quickfix && self.quickfix_key(chord) {
            self.confirm = None;
            return;
        }
        if self.focus == Focus::SourceControl && self.scm_key(chord) {
            self.confirm = None;
            return;
        }
        if self.focus == Focus::Explorer && self.explorer_key(chord) {
            self.confirm = None;
            return;
        }
        // init.lua's mappings for the default (non-vim) keys; vim_key has its own.
        if self.vim.is_none() && self.script_key(ev, 'd') {
            self.confirm = None;
            return;
        }
        if self.focus == Focus::Editor && !self.tabs.is_empty() && self.vim_key(ev) {
            self.confirm = None;
            return;
        }
        let mut bound = self.keymap.get(&chord);
        // In vim Insert mode ⌃H deletes the character before the cursor, and ⌃L does nothing.
        if self.focus == Focus::Editor && self.vim.as_ref().is_some_and(|v| v.mode.typing()) {
            bound = match bound {
                Some(Action::FocusLeft) => Some(Action::DeleteLeft),
                Some(Action::FocusRight) => None,
                other => other,
            };
        }
        if let Some(action) = bound {
            self.run(action);
            // Deleting filters the suggestions again; anything else but typing closes them.
            match action {
                Action::DeleteLeft => {
                    self.after_deleted();
                    if self.signature.is_some() {
                        self.request_signature();
                    }
                }
                Action::TriggerCompletion => {}
                Action::SignatureHelp => self.completion = None,
                _ => {
                    self.completion = None;
                    self.signature = None;
                }
            }
            return;
        }
        self.confirm = None;
        match ev.code {
            KeyCode::Char(c) if chord.mods & (CMD | CTRL | ALT) == 0 => {
                if self.focus == Focus::Editor
                    && let Some(e) = self.editor()
                {
                    e.each(|e| e.type_char(c));
                    self.follow_cursor = true;
                    self.after_typed(c);
                    self.signature_after_typed(c);
                }
            }
            KeyCode::Esc => {
                // Esc drops the extra cursors first, then the selection.
                if let Some(e) = self.editor() {
                    if e.extra.is_empty() {
                        e.anchor = None;
                    } else {
                        e.single_cursor();
                    }
                }
                if !self.tabs.is_empty() {
                    self.focus = Focus::Editor;
                }
            }
            _ => {}
        }
    }

    /// Keys while the Keyboard Shortcuts overlay is open: typing filters it.
    fn help_key(&mut self, chord: Chord, ev: &KeyEvent) {
        let page = (self.layout.text.height as usize).max(5);
        let Some(h) = self.help.as_mut() else { return };
        match (chord.mods, chord.key) {
            (_, KeyCode::Esc) => self.help = None,
            (_, KeyCode::F(10)) => self.help = None,
            (0, KeyCode::Up) => h.scroll = h.scroll.saturating_sub(1),
            (0, KeyCode::Down) => h.scroll += 1,
            (0, KeyCode::PageUp) => h.scroll = h.scroll.saturating_sub(page),
            (0, KeyCode::PageDown) => h.scroll += page,
            (0, KeyCode::Home) => h.scroll = 0,
            (_, KeyCode::Backspace) => {
                h.query.pop();
                h.scroll = 0;
            }
            (m, KeyCode::Char(c)) if m & (CMD | CTRL | ALT) == 0 => {
                let c = match ev.code {
                    KeyCode::Char(original) => original,
                    _ => c,
                };
                // ? closes it again when nothing is typed.
                if c == '?' && h.query.is_empty() {
                    self.help = None;
                } else {
                    h.query.push(c);
                    h.scroll = 0;
                }
            }
            _ => {}
        }
    }

    /// Keys the Explorer handles itself while it has focus.
    /// Source Control's keys: move, Enter diff, s stage or unstage (Space too outside vim
    /// mode; in vim mode Space is the leader), a stage all,
    /// c commit, r refresh, Esc back to the Editor.
    /// zh and zl in a side panel: sideways by half its width, as vim scrolls a long line. True
    /// when the key was part of one.
    fn side_scroll_key(&mut self, chord: Chord) -> bool {
        if chord.mods != 0 {
            self.side_z = false;
            return false;
        }
        if std::mem::take(&mut self.side_z) {
            match chord.key {
                KeyCode::Char('h') => self.side_scroll(-1),
                KeyCode::Char('l') => self.side_scroll(1),
                _ => {}
            }
            return true;
        }
        if chord.key == KeyCode::Char('z') {
            self.side_z = true;
            return true;
        }
        false
    }

    /// Moves the side panel sideways by half its width, left (-1) or right (1). Drawing keeps
    /// it within the widest row.
    pub fn side_scroll(&mut self, way: isize) {
        let step = (self.layout.explorer.width as usize / 2).max(1);
        self.side_left = if way < 0 { self.side_left.saturating_sub(step) } else { self.side_left + step };
    }

    fn scm_key(&mut self, chord: Chord) -> bool {
        if self.side_scroll_key(chord) {
            return true;
        }
        // P (p with Shift) pushes; other keys take no modifier.
        if chord.mods == SHIFT && chord.key == KeyCode::Char('p') {
            self.git_sync(true);
            return true;
        }
        if chord.mods != 0 {
            return false;
        }
        match chord.key {
            KeyCode::Up | KeyCode::Char('k') => self.scm.up(),
            KeyCode::Down | KeyCode::Char('j') => self.scm.down(),
            // A folder of the tree: Enter opens or closes it, l opens, h closes.
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right if self.scm.selected_folder().is_some() => {
                if let Some((dir, staged, open)) = self.scm.selected_folder().map(|(d, s, o)| (d.to_string(), s, o)) {
                    self.scm.set_open(&dir, staged, chord.key != KeyCode::Enter || !open);
                }
            }
            KeyCode::Char('h') | KeyCode::Left => {
                if let Some((dir, staged, _)) = self.scm.selected_folder().map(|(d, s, o)| (d.to_string(), s, o)) {
                    self.scm.set_open(&dir, staged, false);
                } else if let Some(parent) = self.scm.parent_row() {
                    // From a file to its folder.
                    self.scm.selected = parent;
                }
            }
            KeyCode::Enter | KeyCode::Char('l') => {
                // Into the diff, where s stages a hunk.
                self.scm_open_diff();
                if self.current().is_some_and(|e| e.file.diff_of.is_some()) {
                    self.focus = Focus::Editor;
                }
            }
            KeyCode::Char('s' | ' ') => self.scm_toggle_stage(),
            KeyCode::Char('a') => self.scm_stage_all(),
            KeyCode::Char('c') => self.scm_commit_prompt(),
            KeyCode::Char('r') => self.scm_refresh(),
            KeyCode::Char('p') => self.git_sync(false),
            KeyCode::Esc => self.focus = Focus::Editor,
            _ => return false,
        }
        true
    }

    fn explorer_key(&mut self, chord: Chord) -> bool {
        if self.side_scroll_key(chord) {
            return true;
        }
        let last = self.explorer.rows.len().saturating_sub(1);
        // G arrives as g with Shift.
        if chord.mods == SHIFT && chord.key == KeyCode::Char('g') {
            self.explorer.selected = last;
            return true;
        }
        if chord.mods != 0 {
            return false;
        }
        match chord.key {
            KeyCode::Up | KeyCode::Char('k') => self.explorer.up(),
            KeyCode::Down | KeyCode::Char('j') => self.explorer.down(),
            KeyCode::Left | KeyCode::Char('h') => self.explorer.collapse(),
            KeyCode::Right => self.explorer.expand(),
            // l opens a folder, or the file itself.
            KeyCode::Char('l') => {
                if self.explorer.rows.get(self.explorer.selected).is_some_and(|r| r.dir) {
                    self.explorer.expand();
                } else {
                    self.explorer_open(self.explorer.selected);
                }
            }
            KeyCode::Home | KeyCode::Char('g') => self.explorer.selected = 0,
            KeyCode::End => self.explorer.selected = last,
            KeyCode::Enter | KeyCode::Char(' ') => self.explorer_open(self.explorer.selected),
            KeyCode::Esc => {
                if !self.tabs.is_empty() {
                    self.focus = Focus::Editor;
                }
            }
            KeyCode::Char(_) | KeyCode::Tab | KeyCode::Backspace | KeyCode::Delete => {}
            _ => return false,
        }
        true
    }

    fn explorer_open(&mut self, row: usize) {
        let Some(r) = self.explorer.rows.get(row) else { return };
        if r.dir {
            self.explorer.toggle(row);
        } else {
            let path = r.path.clone();
            self.open(&path);
        }
    }

    /// Lights up a clicked area for a moment.
    fn flash_at(&mut self, rect: Rect) {
        self.flash = Some((rect, std::time::Instant::now()));
    }

    /// Whether a click flash just ended, so the screen needs drawing again.
    pub fn flash_ended(&mut self) -> bool {
        match self.flash {
            Some((_, at)) if at.elapsed() >= crate::ui::FLASH => {
                self.flash = None;
                true
            }
            _ => false,
        }
    }

    fn mouse(&mut self, ev: MouseEvent) {
        // Nothing under lazygit's floating window is clicked through it.
        if self.gitv.float.is_some() {
            return;
        }
        let at = Position::new(ev.column, ev.row);
        let shift = ev.modifiers.contains(ratatui::crossterm::event::KeyModifiers::SHIFT);
        // A palette with a list (Go to File, Find in Project) takes the wheel. One without
        // (Find in File, Go to Line) is a bar over the file, and the wheel scrolls the file.
        let list_palette = self.palette.as_ref().is_some_and(|p| p.mode.has_list());
        match ev.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                self.message = None;
                if let Some(p) = &self.palette {
                    let list = self.layout.palette_list;
                    if list.contains(at) && p.mode.has_list() {
                        let i = p.scroll + (ev.row - list.y) as usize;
                        self.flash = Some((Rect::new(list.x, ev.row, list.width, 1), std::time::Instant::now()));
                        if let Some(p) = self.palette.as_mut()
                            && i < p.matches.len()
                        {
                            p.selected = i;
                            self.palette_accept(false);
                        }
                    } else {
                        self.palette = None;
                    }
                    return;
                }
                if let Some(&(_, tab)) = self.layout.terminal_tabs.iter().find(|(r, _)| r.contains(at)) {
                    match tab {
                        Some(i) => {
                            self.terminal_active = i;
                            self.focus = Focus::Terminal;
                        }
                        None => self.new_terminal(),
                    }
                    return;
                }
                if self.layout.terminal.contains(at) {
                    self.focus = Focus::Terminal;
                    return;
                }
                if self.layout.quickfix.contains(at) && self.quickfix_click(ev.row) {
                    return;
                }
                if self.layout.test.contains(at) && self.test.is_some() {
                    self.focus = Focus::TestResults;
                    return;
                }
                // The side panel's border (or the column next to it) starts a resize.
                let edge = self.layout.explorer_edge;
                if edge.width > 0 && (ev.column == edge.x || ev.column == edge.x + 1) && ev.row >= edge.y && ev.row < edge.bottom() {
                    self.resizing_explorer = true;
                    return;
                }
                // A click anywhere else leaves the Terminal for the Editor.
                if self.focus == Focus::Terminal {
                    self.focus = Focus::Editor;
                }
                if let Some(&(r, i)) = self.layout.tab_close.iter().find(|(r, _)| r.contains(at)) {
                    self.flash_at(r);
                    self.active = i;
                    self.close_editor(false);
                } else if let Some(&(r, i)) = self.layout.tabs.iter().find(|(r, _)| r.contains(at)) {
                    self.flash_at(r);
                    self.active = i;
                    self.focus = Focus::Editor;
                    self.follow_cursor = true;
                } else if self.show_scm && self.layout.explorer.contains(at) {
                    // Source Control: a click selects the file and opens its diff.
                    self.focus = Focus::SourceControl;
                    let row = self.scm.scroll + (ev.row - self.layout.explorer.y) as usize;
                    if let Some(crate::scm::Row::Folder { dir, staged, open, .. }) = self.scm.rows.get(row).cloned() {
                        // A folder of the tree: a click opens or closes it.
                        self.scm.selected = row;
                        self.scm.set_open(&dir, staged, !open);
                    } else if matches!(self.scm.rows.get(row), Some(crate::scm::Row::File { .. })) {
                        let e = self.layout.explorer;
                        self.flash_at(Rect::new(e.x, ev.row, e.width, 1));
                        self.scm.selected = row;
                        self.scm_open_diff();
                        self.focus = Focus::SourceControl;
                    }
                } else if self.layout.explorer.contains(at) {
                    self.focus = Focus::Explorer;
                    let row = self.explorer.scroll + (ev.row - self.layout.explorer.y) as usize;
                    if row < self.explorer.rows.len() {
                        let e = self.layout.explorer;
                        self.flash_at(Rect::new(e.x, ev.row, e.width, 1));
                        self.explorer.selected = row;
                        self.explorer_open(row);
                    }
                } else if let Some(&(r, k)) = self.layout.panes.iter().find(|(r, _)| r.contains(at))
                    && k != self.pane
                {
                    self.flash_at(Rect::new(r.x, r.y, r.width, 1));
                    // A click in another split focuses it; the next click places the cursor.
                    self.focus_pane(k);
                } else if let Some((_, tab, crumb)) = self.layout.crumbs.iter().find(|(r, _, _)| r.contains(at)).cloned() {
                    // A breadcrumb lists what is beside it.
                    self.crumb_picker(tab, &crumb);
                } else if self.layout.outline.contains(at) {
                    self.outline_click(ev.row);
                } else if self.layout.sticky.contains(at) {
                    // A click on a pinned scope header jumps to it.
                    if let Some(&(line, _)) = self.layout.rows.get((at.y - self.layout.sticky.y) as usize) {
                        self.focus = Focus::Editor;
                        if let Some(e) = self.editor() {
                            let pos = e.line_start(line);
                            e.place(pos, false);
                        }
                        self.follow_cursor = true;
                    }
                } else if self.layout.gutter.contains(at) {
                    // A click on a line number sets or clears a breakpoint.
                    self.flash_at(Rect::new(self.layout.gutter.x, ev.row, self.layout.gutter.width, 1));
                    if self.current().is_some() {
                        let row = (ev.row - self.layout.gutter.y) as usize;
                        if let Some(&(line, _)) = self.layout.rows.get(row) {
                            // The fold arrow and the space after it, at the gutter's left: a click
                            // folds (▾) or unfolds (▸). The number and the sign set a breakpoint.
                            if ev.column < self.layout.gutter.x + 2 {
                                if let Some(e) = self.editor() {
                                    e.toggle_fold_at(line);
                                }
                            } else {
                                self.toggle_breakpoint(line);
                            }
                        }
                    }
                } else if let Some(&(_, i)) = self.layout.frames.iter().find(|(r, _)| r.contains(at)) {
                    self.flash_at(Rect::new(self.layout.frames[0].0.x, ev.row, self.layout.frames[0].0.width, 1));
                    self.select_frame(i);
                } else if let Some(&(_, line, click)) = self.layout.lens.iter().find(|(r, _, _)| r.contains(at)) {
                    self.focus = Focus::Editor;
                    self.lens_click(line, click);
                } else if self.layout.text.contains(at) {
                    self.focus = Focus::Editor;
                    // A new click ends a selection made before, vim's Visual mode included.
                    if !shift && self.vim.as_ref().is_some_and(|v| matches!(v.mode, crate::vim::Mode::Visual | crate::vim::Mode::VisualLine | crate::vim::Mode::VisualBlock)) {
                        self.vim_escape();
                    }
                    if let Some(e) = self.editor() {
                        e.single_cursor();
                    }
                    self.click_text(at, shift);
                    self.drag_from = self.current().map_or(0, |e| e.anchor.unwrap_or(e.cursor));
                    self.dragging = true;
                }
            }
            MouseEventKind::Drag(MouseButton::Left) if self.resizing_explorer => {
                // The border follows the pointer; ui.rs keeps room for the editor.
                self.explorer_width = Some(ev.column.saturating_add(1).max(EXPLORER_MIN));
            }
            MouseEventKind::Drag(MouseButton::Left) if self.dragging => {
                let text = self.layout.text;
                let clamped = Position::new(
                    ev.column.clamp(text.x, text.right().saturating_sub(1)),
                    ev.row.clamp(text.y, text.bottom().saturating_sub(1)),
                );
                self.click_text(clamped, true);
                // Alt+drag selects a block: one selection per line, the same columns.
                let block = ev.modifiers.contains(ratatui::crossterm::event::KeyModifiers::ALT);
                let (from, to) = (self.drag_from, self.current().map_or(0, |e| e.cursor));
                if self.vim.is_some() {
                    self.vim_mouse_select(from, to, block);
                } else if block && let Some(e) = self.editor() {
                    e.column_select(from, to);
                }
                if ev.row < text.y {
                    self.scroll(-1);
                } else if ev.row >= text.bottom() {
                    self.scroll(1);
                }
            }
            MouseEventKind::Down(MouseButton::Middle) => {
                if let Some(&(_, i)) = self.layout.tabs.iter().find(|(r, _)| r.contains(at)) {
                    self.active = i;
                    self.close_editor(false);
                }
            }
            MouseEventKind::Up(_) => {
                self.dragging = false;
                self.resizing_explorer = false;
            }
            // Sideways over the side panel: a trackpad's sideways swipe, or the wheel with Shift.
            MouseEventKind::ScrollLeft | MouseEventKind::ScrollRight | MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                if !list_palette
                    && self.help.is_none()
                    && self.layout.explorer.contains(at)
                    && (shift || matches!(ev.kind, MouseEventKind::ScrollLeft | MouseEventKind::ScrollRight)) =>
            {
                let back = matches!(ev.kind, MouseEventKind::ScrollLeft | MouseEventKind::ScrollUp);
                self.side_left = if back { self.side_left.saturating_sub(4) } else { self.side_left + 4 };
            }
            // Sideways over a split, the same way; the cursor stays where it is.
            MouseEventKind::ScrollLeft | MouseEventKind::ScrollRight | MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                if !list_palette
                    && self.help.is_none()
                    && (shift || matches!(ev.kind, MouseEventKind::ScrollLeft | MouseEventKind::ScrollRight))
                    && let Some(&(rect, k)) = self.layout.panes.iter().find(|(r, _)| r.contains(at)) =>
            {
                let back = matches!(ev.kind, MouseEventKind::ScrollLeft | MouseEventKind::ScrollUp);
                if let Some(e) = self.panes.get(k).copied().and_then(|t| self.tabs.get_mut(t)) {
                    e.scroll_sideways(if back { -4 } else { 4 }, rect.height as usize, rect.width as usize);
                }
                if k == self.pane {
                    self.follow_cursor = false;
                }
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let lines = if ev.kind == MouseEventKind::ScrollUp { -3 } else { 3 };
                if let Some(h) = self.help.as_mut() {
                    // The Keyboard Shortcuts overlay is drawn over everything else.
                    h.scroll = (h.scroll as isize + lines).max(0) as usize;
                } else if list_palette && let Some(p) = self.palette.as_mut() {
                    // The palette is drawn over the rest: the wheel moves through its list.
                    if lines < 0 { p.up() } else { p.down() }
                } else if self.layout.terminal.contains(at) {
                    if let Some(t) = self.terminal() {
                        t.scroll(-lines);
                    }
                } else if self.layout.popup.contains(at)
                    && let Some(p) = self.popup.as_mut()
                {
                    // Drawing stops it where the last row reaches the bottom.
                    p.scroll = (p.scroll as isize + lines).max(0) as usize;
                } else if self.layout.test.contains(at) && self.test.is_some() {
                    self.scroll_test_results(-lines);
                } else if let Some(col) = self.layout.debug.iter().position(|r| r.contains(at))
                    && let Some(d) = self.debug.as_mut()
                {
                    let height = self.layout.debug[col].height as usize;
                    let (len, step) = match col {
                        0 => (d.frames.len(), lines),
                        1 => (d.variables.len(), lines),
                        // The output counts up from its newest line.
                        _ => (d.output.len(), -lines),
                    };
                    d.scroll[col] = crate::ui::wheel_scroll(d.scroll[col], step, len, height);
                } else if self.layout.quickfix.contains(at) {
                    let q = &mut self.quickfix;
                    q.scroll = crate::ui::wheel_scroll(q.scroll, lines, q.entries.len(), self.layout.quickfix.height as usize);
                } else if self.layout.outline.contains(at) {
                    let o = &mut self.outline;
                    o.scroll = crate::ui::wheel_scroll(o.scroll, lines, o.rows.len(), self.layout.outline.height as usize);
                } else if self.layout.explorer.contains(at) {
                    // The side panel shows Source Control or the Explorer.
                    let height = self.layout.explorer.height as usize;
                    if self.show_scm {
                        let s = &mut self.scm;
                        s.scroll = crate::ui::wheel_scroll(s.scroll, lines, s.rows.len(), height.saturating_sub(1));
                    } else {
                        let e = &mut self.explorer;
                        e.scroll = crate::ui::wheel_scroll(e.scroll, lines, e.rows.len(), height);
                    }
                } else if let Some(&(_, k)) = self.layout.panes.iter().find(|(r, _)| r.contains(at)) {
                    // The split under the mouse, which need not be the one with focus.
                    if let Some(e) = self.panes.get(k).copied().and_then(|t| self.tabs.get_mut(t)) {
                        e.scroll_by(lines);
                    }
                    if k == self.pane {
                        self.follow_cursor = false;
                    }
                } else {
                    self.scroll(lines);
                }
            }
            _ => {}
        }
    }

    /// Scrolls the Test Results output: up (positive) shows older lines. Its `scroll` counts
    /// lines up from the bottom, and stops where the first line reaches the top.
    fn scroll_test_results(&mut self, lines: isize) {
        let height = self.layout.test.height as usize;
        if let Some(run) = self.test.as_mut() {
            let max = run.lines.len().saturating_sub(height) as isize;
            run.scroll = (run.scroll as isize + lines).clamp(0, max) as usize;
        }
    }

    /// Keys while the Test Results panel has focus: j k and the page keys scroll, g G go to
    /// the top and bottom, Esc goes back to the editor and q closes the panel.
    fn test_results_key(&mut self, chord: Chord) -> bool {
        let page = (self.layout.test.height as isize).max(1);
        let shift = chord.mods == SHIFT;
        let ctrl = chord.mods == CTRL;
        if chord.mods != 0 && !shift && !ctrl {
            return false;
        }
        // Ctrl+W then a window key (k back up to the editor, h, l, w), as in the editor.
        if let Some(v) = self.vim.as_mut() {
            if v.pending.ends_with(vim::WINDOW) {
                v.pending.clear();
                if let KeyCode::Char(k) = chord.key {
                    self.vim_window(k);
                }
                return true;
            }
            if ctrl && chord.key == KeyCode::Char('w') {
                v.pending.push(vim::WINDOW);
                return true;
            }
        }
        match chord.key {
            KeyCode::Char('j') | KeyCode::Down if chord.mods == 0 => self.scroll_test_results(-1),
            KeyCode::Char('k') | KeyCode::Up if chord.mods == 0 => self.scroll_test_results(1),
            KeyCode::Char('d') if ctrl => self.scroll_test_results(-page / 2),
            KeyCode::Char('u') if ctrl => self.scroll_test_results(page / 2),
            KeyCode::PageDown if chord.mods == 0 => self.scroll_test_results(-page),
            KeyCode::PageUp if chord.mods == 0 => self.scroll_test_results(page),
            KeyCode::Char('g') if shift => self.scroll_test_results(isize::MIN / 2),
            KeyCode::End if chord.mods == 0 => self.scroll_test_results(isize::MIN / 2),
            KeyCode::Char('g') | KeyCode::Home if chord.mods == 0 => self.scroll_test_results(isize::MAX / 2),
            KeyCode::Esc if chord.mods == 0 => self.focus = Focus::Editor,
            KeyCode::Char('q') if chord.mods == 0 => {
                self.test = None;
                self.focus = Focus::Editor;
            }
            _ => return false,
        }
        true
    }

    fn scroll(&mut self, lines: isize) {
        if let Some(e) = self.editor() {
            e.scroll_by(lines);
            self.follow_cursor = false;
        }
    }

    fn click_text(&mut self, at: Position, select: bool) {
        let text = self.layout.text;
        // The row's line and first column, as drawn (folds and wrapping).
        let row = self.layout.rows.get((at.y - text.y) as usize).copied();
        let Some(e) = self.editor() else { return };
        let pos = match row {
            Some((line, left)) => {
                let x = left + (at.x - text.x) as usize;
                let x = if left == 0 && e.wrap_width.is_none() { e.col_without_hints(line, x) } else { x };
                e.pos_at_screen_col(line, x)
            }
            None => e.len(),
        };
        e.place(pos, select);
        self.follow_cursor = true;
    }
}

/// What an editing action does to one cursor of an Editor.
fn apply(e: &mut Editor, action: Action, page: usize) {
    match action {
        Action::Undo => {
            e.undo();
        }
        Action::Redo => {
            e.redo();
        }
        Action::SelectAll => e.select_all(),
        Action::MoveLineUp => e.move_lines(true),
        Action::MoveLineDown => e.move_lines(false),
        Action::DuplicateLine => e.duplicate_lines(),
        Action::DeleteLine => e.delete_lines(),
        Action::Indent => e.indent(),
        Action::Outdent => e.outdent(),
        Action::Newline => e.newline(),
        Action::DeleteLeft => e.backspace(),
        Action::DeleteRight => e.delete_forward(),
        Action::DeleteWordLeft => e.delete_word_left(),
        Action::DeleteToLineStart => e.delete_to_line_start(),
        Action::ExpandSelection => e.expand_selection(),
        Action::ShrinkSelection => e.shrink_selection(),
        Action::AddCursorAbove => e.add_cursor_vertical(true),
        Action::AddCursorBelow => e.add_cursor_vertical(false),
        Action::CursorLeft => e.left(false),
        Action::CursorRight => e.right(false),
        Action::CursorUp => e.up(false),
        Action::CursorDown => e.down(false),
        Action::CursorWordLeft => e.word_left(false),
        Action::CursorWordRight => e.word_right(false),
        Action::CursorLineStart => e.line_home(false),
        Action::CursorLineEnd => e.line_end_move(false),
        Action::CursorTop => e.top(false),
        Action::CursorBottom => e.bottom(false),
        Action::CursorPageUp => e.page_up(page, false),
        Action::CursorPageDown => e.page_down(page, false),
        Action::SelectLeft => e.left(true),
        Action::SelectRight => e.right(true),
        Action::SelectUp => e.up(true),
        Action::SelectDown => e.down(true),
        Action::SelectWordLeft => e.word_left(true),
        Action::SelectWordRight => e.word_right(true),
        Action::SelectLineStart => e.line_home(true),
        Action::SelectLineEnd => e.line_end_move(true),
        Action::SelectTop => e.top(true),
        Action::SelectBottom => e.bottom(true),
        Action::SelectPageUp => e.page_up(page, true),
        Action::SelectPageDown => e.page_down(page, true),
        _ => {}
    }
}

/// The checked-out branch, read from .git/HEAD.
/// The one-letter commands on the welcome screen and in the Explorer. The welcome screen
/// lists the same table.
pub const LETTERS: &[(char, Action)] = &[
    ('?', Action::ShowShortcuts),
    ('p', Action::GoToFile),
    ('c', Action::CommandPalette),
    ('n', Action::NewFile),
    ('e', Action::FocusExplorer),
    ('b', Action::ToggleExplorer),
    ('q', Action::Quit),
];

fn letter_command(c: char, welcome: bool) -> Option<Action> {
    // q quits only from the welcome screen, never with files open.
    if c == 'q' && !welcome {
        return None;
    }
    LETTERS.iter().find(|(k, _)| *k == c).map(|(_, a)| *a)
}

pub fn git_branch(root: &Path) -> Option<String> {
    let mut dir = Some(root);
    while let Some(d) = dir {
        if let Ok(head) = std::fs::read_to_string(d.join(".git/HEAD")) {
            let head = head.trim();
            return Some(match head.strip_prefix("ref: refs/heads/") {
                Some(branch) => branch.to_string(),
                None => head.chars().take(7).collect(),
            });
        }
        dir = d.parent();
    }
    None
}

/// The file of a :vsplit / :vs / :split / :sp command ("" for none); None for other commands.
fn split_file(cmd: &str) -> Option<&str> {
    let (name, rest) = cmd.split_once(' ').unwrap_or((cmd, ""));
    matches!(name, "vs" | "vsp" | "vsplit" | "sp" | "split").then(|| rest.trim())
}
