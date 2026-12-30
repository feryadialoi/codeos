//! Actions, the keys bound to them, and the user's keybindings.toml.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

macro_rules! actions {
    ($($name:ident = $id:literal, $title:literal;)*) => {
        /// Everything a key can do. The id is what keybindings.toml uses.
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub enum Action { $($name),* }

        impl Action {
            pub const ALL: &[Action] = &[$(Action::$name),*];

            pub fn id(self) -> &'static str {
                match self { $(Action::$name => $id),* }
            }

            pub fn title(self) -> &'static str {
                match self { $(Action::$name => $title),* }
            }
        }
    };
}

actions! {
    NewFile = "file.new", "File: New File";
    Save = "file.save", "File: Save";
    SaveAs = "file.saveAs", "File: Save As...";
    CloseEditor = "editor.close", "View: Close Editor";
    Quit = "app.quit", "Quit CodeOS";
    Undo = "edit.undo", "Edit: Undo";
    Redo = "edit.redo", "Edit: Redo";
    Copy = "edit.copy", "Edit: Copy";
    Cut = "edit.cut", "Edit: Cut";
    Paste = "edit.paste", "Edit: Paste";
    SelectAll = "edit.selectAll", "Selection: Select All";
    MoveLineUp = "edit.moveLineUp", "Edit: Move Line Up";
    MoveLineDown = "edit.moveLineDown", "Edit: Move Line Down";
    JoinArguments = "edit.joinArguments", "Edit: Put Arguments on One Line";
    SplitArguments = "edit.splitArguments", "Edit: Put Arguments on Separate Lines";
    MoveArgumentLeft = "edit.moveArgumentLeft", "Edit: Move Argument Left";
    MoveArgumentRight = "edit.moveArgumentRight", "Edit: Move Argument Right";
    MoveStatementUp = "edit.moveStatementUp", "Edit: Move Statement Up";
    MoveStatementDown = "edit.moveStatementDown", "Edit: Move Statement Down";
    SurroundWith = "edit.surroundWith", "Edit: Surround With...";
    RemoveSurrounding = "edit.removeSurrounding", "Edit: Remove Surrounding";
    DuplicateLine = "edit.duplicateLine", "Edit: Duplicate Line";
    DeleteLine = "edit.deleteLine", "Edit: Delete Line";
    ToggleComment = "edit.toggleComment", "Edit: Toggle Line Comment";
    Indent = "edit.indent", "Edit: Indent Line";
    Outdent = "edit.outdent", "Edit: Outdent Line";
    Newline = "edit.newline", "Edit: New Line";
    DeleteLeft = "edit.deleteLeft", "Edit: Delete Left";
    DeleteRight = "edit.deleteRight", "Edit: Delete Right";
    DeleteWordLeft = "edit.deleteWordLeft", "Edit: Delete Word Left";
    DeleteToLineStart = "edit.deleteToLineStart", "Edit: Delete to Line Start";
    Find = "find.inFile", "Find in File";
    FindNext = "find.next", "Find Next";
    Replace = "find.replace", "Replace in File";
    FindInProject = "find.inProject", "Find in Project...";
    FormatDocument = "editor.format", "Format Document";
    ToggleWrap = "view.toggleWordWrap", "View: Toggle Word Wrap";
    OpenRecent = "file.openRecent", "File: Open Recent...";
    ToggleTerminal = "view.toggleTerminal", "View: Toggle Terminal";
    NewTerminal = "terminal.new", "Terminal: New Terminal";
    KillTerminal = "terminal.kill", "Terminal: Kill the Active Terminal";
    ToggleInlayHints = "view.toggleInlayHints", "View: Toggle Inlay Hints";
    ShowSourceControl = "view.sourceControl", "View: Source Control";
    ToggleBlame = "git.toggleBlame", "Git: Toggle Blame";
    GitPull = "git.pull", "Git: Pull";
    GitPush = "git.push", "Git: Push";
    ReplaceInProject = "search.replaceInProject", "Replace in Project";
    OpenSettings = "preferences.settings", "Preferences: Settings";
    ConflictYours = "merge.acceptYours", "Merge: Keep Yours (Alt+1 in a conflict)";
    ConflictTheirs = "merge.acceptTheirs", "Merge: Keep Theirs (Alt+2 in a conflict)";
    ConflictBoth = "merge.acceptBoth", "Merge: Keep Both (Alt+3 in a conflict)";
    ConflictBase = "merge.acceptBase", "Merge: Keep the Base (Alt+0 in a conflict)";
    NextConflict = "merge.next", "Merge: Next Conflict (F7 in a file with conflicts)";
    PreviousConflict = "merge.previous", "Merge: Previous Conflict";
    Discard = "git.discard", "Git: Discard Changes (Source Control row or diff hunk)";
    StageHunk = "git.stageHunk", "Git: Stage Hunk (a diff tab unstages a staged hunk)";
    PreviewHunk = "git.previewHunk", "Git: Preview Hunk";
    ResetHunk = "git.resetHunk", "Git: Reset Hunk";
    NextHunk = "git.nextHunk", "Git: Next Change";
    PreviousHunk = "git.previousHunk", "Git: Previous Change";
    Fold = "fold.fold", "Fold";
    Unfold = "fold.unfold", "Unfold";
    ToggleFold = "fold.toggle", "Toggle Fold";
    FoldAll = "fold.all", "Fold All";
    UnfoldAll = "fold.unfoldAll", "Unfold All";
    GoToImplementation = "go.toImplementation", "Go to Implementation";
    GoToTypeDefinition = "go.toTypeDefinition", "Go to Type Definition";
    SignatureHelp = "editor.signatureHelp", "Show Parameter Hints";
    NewPath = "file.newPath", "File: New File or Folder...";
    RenamePath = "file.rename", "File: Rename / Move...";
    DeletePath = "file.delete", "File: Move to Trash";
    FindPrevious = "find.previous", "Find Previous";
    GoToFile = "go.toFile", "Go to File...";
    GoToOpenEditor = "go.toOpenEditor", "Go to Open Editor...";
    ReviewAgentWork = "git.reviewAgentWork", "Git: Review Agent Work...";
    AnnotateLines = "agent.annotate", "Agent: Annotate Lines...";
    RemoveAnnotations = "agent.removeAnnotations", "Agent: Remove Annotations on Line";
    FileHistory = "git.fileHistory", "Git: File History";
    GitLog = "git.log", "Git: Log";
    CompareWithBranch = "git.compareWithBranch", "Git: Compare with Branch...";
    Branches = "git.branches", "Git: Branches...";
    Worktrees = "git.worktrees", "Git: Worktrees...";
    StashChanges = "git.stash", "Git: Stash Changes...";
    StashList = "git.stashList", "Git: Stash List...";
    Lazygit = "git.lazygit", "Git: Open lazygit";
    PullRequests = "git.pullRequests", "Git: Pull Requests...";
    CheckoutPullRequest = "git.checkoutPullRequest", "Git: Check Out Pull Request...";
    PickTheme = "preferences.colorTheme", "Preferences: Color Theme...";
    GoToLine = "go.toLine", "Go to Line...";
    GoToSymbol = "go.toSymbol", "Go to Symbol in File...";
    GoToDefinition = "go.toDefinition", "Go to Definition";
    FindReferences = "go.toReferences", "Find All References";
    ShowCallHierarchy = "references.callHierarchy", "Show Call Hierarchy";
    Hover = "editor.hover", "Show Hover";
    TriggerCompletion = "editor.complete", "Trigger Suggest";
    RenameSymbol = "refactor.rename", "Rename Symbol";
    CodeActions = "refactor.actions", "Refactor / Quick Fix...";
    ShowProblems = "view.problems", "View: Problems";
    ShowTodos = "search.todos", "Find: TODO Comments";
    NextTodo = "go.nextTodo", "Go to Next TODO Comment";
    PreviousTodo = "go.previousTodo", "Go to Previous TODO Comment";
    NextProblem = "go.nextProblem", "Go to Next Problem";
    PreviousProblem = "go.previousProblem", "Go to Previous Problem";
    ShowLineDiagnostics = "editor.lineDiagnostics", "Show Line Diagnostics";
    ShowQuickfix = "quickfix.open", "View: Quickfix List";
    NextQuickfix = "quickfix.next", "Go to Next Quickfix Entry";
    PreviousQuickfix = "quickfix.previous", "Go to Previous Quickfix Entry";
    ProblemsToQuickfix = "quickfix.fromProblems", "Quickfix: Fill with Problems";
    ShowDiagnostics = "palette.diagnostics", "Go to Diagnostic in Workspace...";
    ShowKeymaps = "palette.keymaps", "Help: Keymaps...";
    ShowRegisters = "palette.registers", "Paste from Register...";
    ShowMarks = "palette.marks", "Go to Mark...";
    ShowJumps = "palette.jumps", "Go to Jump List...";
    ShowCommandHistory = "palette.commandHistory", "Command History...";
    ResumePicker = "palette.resume", "Resume Last Picker";
    PinFile = "go.pinFile", "Go: Pin or Unpin File";
    ShowPins = "go.pinnedFiles", "Go: Pinned Files...";
    ToggleOutline = "view.toggleOutline", "View: Outline";
    AddNextMatch = "selection.addNextMatch", "Selection: Add Next Occurrence";
    AddCursorAbove = "selection.addCursorAbove", "Selection: Add Cursor Above";
    AddCursorBelow = "selection.addCursorBelow", "Selection: Add Cursor Below";
    ExpandSelection = "selection.expand", "Selection: Expand Selection";
    ShrinkSelection = "selection.shrink", "Selection: Shrink Selection";
    ShowUndoTree = "view.undoTree", "View: Undo Tree";
    UndoOlder = "edit.undoOlder", "Edit: Go to the Older Text State (g-)";
    UndoNewer = "edit.undoNewer", "Edit: Go to the Newer Text State (g+)";
    SpellNext = "spell.next", "Spell: Next Misspelled Word";
    SpellPrevious = "spell.previous", "Spell: Previous Misspelled Word";
    SpellSuggest = "spell.suggest", "Spell: Suggestions for the Word";
    SpellAddWord = "spell.addWord", "Spell: Add the Word to spell.txt";
    SpellMarkWrong = "spell.markWrong", "Spell: Mark the Word Wrong";
    CommandPalette = "palette.open", "Show All Commands";
    ShowShortcuts = "help.shortcuts", "Help: Keyboard Shortcuts";
    ToggleVimMode = "vim.toggle", "Vim Mode: Toggle";
    ToggleExplorer = "explorer.toggle", "View: Toggle Explorer";
    FocusExplorer = "explorer.focus", "View: Focus Explorer";
    ToggleExplorerFocus = "explorer.focusToggle", "View: Toggle Focus Between Explorer or Source Control and File";
    FocusEditor = "editor.focus", "View: Focus Editor";
    FocusLeft = "view.focusLeft", "View: Focus Left (Explorer or Split)";
    FocusRight = "view.focusRight", "View: Focus Right (Split or Editor)";
    WidenExplorer = "explorer.widen", "View: Widen Explorer";
    NarrowExplorer = "explorer.narrow", "View: Narrow Explorer";
    SplitEditor = "view.splitEditor", "View: Split Editor";
    FocusNextEditor = "view.focusNextEditor", "View: Focus Next Split";
    FocusPreviousEditor = "view.focusPreviousEditor", "View: Focus Previous Split";
    CloseSplit = "view.closeSplit", "View: Close Split";
    RunTest = "test.run", "Test: Run Test at Cursor";
    RunFileTests = "test.runFile", "Test: Run Tests in File";
    RerunTest = "test.rerun", "Test: Rerun Last Run";
    CloseTestResults = "test.close", "Test: Close Test Results";
    SendRequest = "http.send", "HTTP: Send Request";
    PickHttpEnvironment = "http.environment", "HTTP: Select Environment...";
    RunStatement = "db.run", "Database: Run Statement";
    PickDatabase = "db.connection", "Database: Choose Connection...";
    BrowseDatabase = "db.browse", "Database: Browse";
    SelectPythonInterpreter = "python.selectInterpreter", "Python: Select Interpreter...";
    RunTask = "task.run", "Task: Run Task...";
    RerunTask = "task.rerun", "Task: Rerun Last";
    ToggleZen = "view.zen", "View: Zen Mode";
    ToggleRichUi = "view.toggleRichUi", "View: Toggle Rich UI";
    ToggleDiffLayout = "view.diffLayout", "View: Diff Side by Side or One Column";
    ToggleScmTree = "scm.viewAsTree", "Source Control: View as Tree or List";
    ToggleMaximize = "view.maximizeSplit", "View: Maximize Split";
    ToggleReadDocs = "view.toggleReadDocs", "View: Toggle Reading Mode for Doc Comments";
    OpenPreviewToSide = "markdown.showPreviewToSide", "Markdown: Open Preview to the Side";
    StartDebugging = "debug.start", "Debug: Start or Continue";
    StopDebugging = "debug.stop", "Debug: Stop";
    StepOver = "debug.stepOver", "Debug: Step Over";
    StepInto = "debug.stepInto", "Debug: Step Into";
    StepOut = "debug.stepOut", "Debug: Step Out";
    ToggleBreakpoint = "debug.toggleBreakpoint", "Debug: Toggle Breakpoint";
    NextTab = "tab.next", "View: Next Tab";
    PreviousTab = "tab.previous", "View: Previous Tab";
    Tab1 = "tab.1", "View: Open Tab 1";
    Tab2 = "tab.2", "View: Open Tab 2";
    Tab3 = "tab.3", "View: Open Tab 3";
    Tab4 = "tab.4", "View: Open Tab 4";
    Tab5 = "tab.5", "View: Open Tab 5";
    Tab6 = "tab.6", "View: Open Tab 6";
    Tab7 = "tab.7", "View: Open Tab 7";
    Tab8 = "tab.8", "View: Open Tab 8";
    Tab9 = "tab.9", "View: Open Last Tab";
    CursorLeft = "cursor.left", "Cursor Left";
    CursorRight = "cursor.right", "Cursor Right";
    CursorUp = "cursor.up", "Cursor Up";
    CursorDown = "cursor.down", "Cursor Down";
    CursorWordLeft = "cursor.wordLeft", "Cursor Word Left";
    CursorWordRight = "cursor.wordRight", "Cursor Word Right";
    CursorLineStart = "cursor.lineStart", "Cursor Line Start";
    CursorLineEnd = "cursor.lineEnd", "Cursor Line End";
    CursorTop = "cursor.top", "Go to Top";
    CursorBottom = "cursor.bottom", "Go to Bottom";
    CursorPageUp = "cursor.pageUp", "Page Up";
    CursorPageDown = "cursor.pageDown", "Page Down";
    SelectLeft = "select.left", "Select Left";
    SelectRight = "select.right", "Select Right";
    SelectUp = "select.up", "Select Up";
    SelectDown = "select.down", "Select Down";
    SelectWordLeft = "select.wordLeft", "Select Word Left";
    SelectWordRight = "select.wordRight", "Select Word Right";
    SelectLineStart = "select.lineStart", "Select to Line Start";
    SelectLineEnd = "select.lineEnd", "Select to Line End";
    SelectTop = "select.top", "Select to Top";
    SelectBottom = "select.bottom", "Select to Bottom";
    SelectPageUp = "select.pageUp", "Select Page Up";
    SelectPageDown = "select.pageDown", "Select Page Down";
}

impl Action {
    pub fn from_id(id: &str) -> Option<Action> {
        Action::ALL.iter().copied().find(|a| a.id() == id)
    }

    /// Actions that change or move inside the file in the Editor.
    pub fn is_editing(self) -> bool {
        let id = self.id();
        (id.starts_with("edit.")
            || id.starts_with("cursor.")
            || id.starts_with("select.")
            || id.starts_with("selection.")
            || id.starts_with("find."))
            // Find and the project-wide searches work without a file open.
            && !matches!(self, Action::Find | Action::FindInProject | Action::ReplaceInProject)
    }

    /// Whether the Command Palette lists it. Plain cursor moves are left out.
    pub fn in_palette(self) -> bool {
        let id = self.id();
        !(id.starts_with("cursor.") || id.starts_with("select.") || id.starts_with("tab."))
            && !matches!(self, Action::Newline | Action::DeleteLeft | Action::DeleteRight | Action::Indent | Action::Outdent)
    }
}

pub const CMD: u8 = 1;
pub const CTRL: u8 = 2;
pub const ALT: u8 = 4;
pub const SHIFT: u8 = 8;

/// A key with its modifiers, like ⌘⇧P.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Chord {
    pub mods: u8,
    pub key: KeyCode,
}

impl Chord {
    pub fn from_event(ev: &KeyEvent) -> Chord {
        let m = ev.modifiers;
        let mut mods = 0;
        if m.contains(KeyModifiers::SUPER) || m.contains(KeyModifiers::META) {
            mods |= CMD;
        }
        if m.contains(KeyModifiers::CONTROL) {
            mods |= CTRL;
        }
        if m.contains(KeyModifiers::ALT) {
            mods |= ALT;
        }
        if m.contains(KeyModifiers::SHIFT) {
            mods |= SHIFT;
        }
        let key = match ev.code {
            KeyCode::Char(c) if c.is_ascii_uppercase() => {
                mods |= SHIFT;
                KeyCode::Char(c.to_ascii_lowercase())
            }
            KeyCode::Char(c) => {
                // A shifted symbol already says shift in its character (? rather than /).
                // An unshifted one with Shift (the kitty protocol's ⌃⇧` or ⌃⇧[) keeps it.
                if !c.is_alphabetic() && c != ' ' && !"`1234567890-=[]\\;',./".contains(c) {
                    mods &= !SHIFT;
                }
                KeyCode::Char(c)
            }
            KeyCode::BackTab => {
                mods |= SHIFT;
                KeyCode::Tab
            }
            code => code,
        };
        Chord { mods, key }
    }

    pub fn parse(text: &str) -> Option<Chord> {
        let text = text.trim().to_ascii_lowercase();
        // The key is after the last +, unless the key itself is + ("cmd++").
        let (mods_part, key_part) = match text.strip_suffix("++") {
            Some(rest) => (rest, "+"),
            None => match text.rsplit_once('+') {
                Some((m, k)) => (m, k),
                None => ("", text.as_str()),
            },
        };
        let mut mods = 0;
        for m in mods_part.split('+').filter(|m| !m.is_empty()) {
            mods |= match m {
                "cmd" | "super" | "meta" | "⌘" => CMD,
                "ctrl" | "control" | "⌃" => CTRL,
                "alt" | "opt" | "option" | "⌥" => ALT,
                "shift" | "⇧" => SHIFT,
                _ => return None,
            };
        }
        let key = match key_part {
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            "pageup" => KeyCode::PageUp,
            "pagedown" => KeyCode::PageDown,
            "enter" | "return" => KeyCode::Enter,
            "tab" => KeyCode::Tab,
            "backspace" => KeyCode::Backspace,
            "delete" | "del" => KeyCode::Delete,
            "esc" | "escape" => KeyCode::Esc,
            "space" => KeyCode::Char(' '),
            k if k.starts_with('f') && k.len() > 1 => KeyCode::F(k[1..].parse().ok()?),
            k if k.chars().count() == 1 => KeyCode::Char(k.chars().next()?),
            _ => return None,
        };
        Some(Chord { mods, key })
    }
}

impl fmt::Display for Chord {
    /// In words, as Ctrl+Alt+Shift+Cmd+P.
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for (bit, sym) in [(CTRL, "Ctrl+"), (ALT, "Alt+"), (SHIFT, "Shift+"), (CMD, "Cmd+")] {
            if self.mods & bit != 0 {
                f.write_str(sym)?;
            }
        }
        match self.key {
            KeyCode::Char(' ') => f.write_str("Space"),
            KeyCode::Char(c) => write!(f, "{}", c.to_ascii_uppercase()),
            KeyCode::F(n) => write!(f, "F{n}"),
            KeyCode::Up => f.write_str("↑"),
            KeyCode::Down => f.write_str("↓"),
            KeyCode::Left => f.write_str("←"),
            KeyCode::Right => f.write_str("→"),
            KeyCode::Enter => f.write_str("Enter"),
            KeyCode::Tab => f.write_str("Tab"),
            KeyCode::Backspace => f.write_str("Backspace"),
            KeyCode::Delete => f.write_str("Delete"),
            KeyCode::Esc => f.write_str("Esc"),
            KeyCode::Home => f.write_str("Home"),
            KeyCode::End => f.write_str("End"),
            KeyCode::PageUp => f.write_str("PgUp"),
            KeyCode::PageDown => f.write_str("PgDn"),
            other => write!(f, "{other:?}"),
        }
    }
}

/// The default keys. Each ⌘ key has a Ctrl twin for terminals that keep ⌘ to themselves.
const DEFAULTS: &[(&str, Action)] = &[
    ("cmd+n", Action::NewFile),
    ("ctrl+n", Action::NewFile),
    ("cmd+s", Action::Save),
    ("ctrl+s", Action::Save),
    ("cmd+shift+s", Action::SaveAs),
    ("ctrl+shift+s", Action::SaveAs),
    ("cmd+w", Action::CloseEditor),
    ("ctrl+w", Action::CloseEditor),
    ("cmd+q", Action::Quit),
    ("ctrl+q", Action::Quit),
    ("cmd+z", Action::Undo),
    ("ctrl+z", Action::Undo),
    ("cmd+shift+z", Action::Redo),
    ("ctrl+shift+z", Action::Redo),
    ("ctrl+y", Action::Redo),
    ("cmd+c", Action::Copy),
    ("ctrl+c", Action::Copy),
    ("cmd+x", Action::Cut),
    ("ctrl+x", Action::Cut),
    ("cmd+v", Action::Paste),
    ("ctrl+v", Action::Paste),
    ("cmd+a", Action::SelectAll),
    ("ctrl+a", Action::SelectAll),
    ("alt+shift+up", Action::MoveLineUp),
    ("alt+shift+down", Action::MoveLineDown),
    ("cmd+shift+d", Action::DuplicateLine),
    ("ctrl+shift+d", Action::DuplicateLine),
    ("cmd+shift+k", Action::DeleteLine),
    ("ctrl+shift+k", Action::DeleteLine),
    ("cmd+/", Action::ToggleComment),
    ("ctrl+/", Action::ToggleComment),
    ("ctrl+7", Action::ToggleComment),
    ("tab", Action::Indent),
    ("shift+tab", Action::Outdent),
    ("enter", Action::Newline),
    ("backspace", Action::DeleteLeft),
    ("shift+backspace", Action::DeleteLeft),
    ("delete", Action::DeleteRight),
    ("alt+backspace", Action::DeleteWordLeft),
    ("ctrl+backspace", Action::DeleteWordLeft),
    ("cmd+backspace", Action::DeleteToLineStart),
    ("cmd+f", Action::Find),
    ("ctrl+f", Action::Find),
    ("f3", Action::FindNext),
    ("cmd+g", Action::FindNext),
    ("shift+f3", Action::FindPrevious),
    ("cmd+shift+g", Action::FindPrevious),
    ("cmd+p", Action::GoToFile),
    ("ctrl+p", Action::GoToFile),
    ("ctrl+g", Action::GoToLine),
    ("cmd+shift+o", Action::GoToSymbol),
    ("ctrl+shift+o", Action::GoToSymbol),
    ("cmd+d", Action::AddNextMatch),
    ("ctrl+d", Action::AddNextMatch),
    ("cmd+alt+up", Action::AddCursorAbove),
    ("cmd+alt+down", Action::AddCursorBelow),
    ("ctrl+alt+up", Action::AddCursorAbove),
    ("ctrl+alt+down", Action::AddCursorBelow),
    ("alt+up", Action::ExpandSelection),
    ("alt+down", Action::ShrinkSelection),
    ("cmd+shift+p", Action::CommandPalette),
    ("ctrl+shift+p", Action::CommandPalette),
    ("f1", Action::CommandPalette),
    ("f10", Action::ShowShortcuts),
    ("cmd+\\", Action::SplitEditor),
    ("ctrl+\\", Action::SplitEditor),
    ("f6", Action::FocusNextEditor),
    ("f7", Action::RunTest),
    ("cmd+alt+f", Action::Replace),
    ("cmd+shift+f", Action::FindInProject),
    ("shift+alt+f", Action::FormatDocument),
    ("alt+z", Action::ToggleWrap),
    ("ctrl+r", Action::OpenRecent),
    ("ctrl+`", Action::ToggleTerminal),
    ("ctrl+shift+`", Action::NewTerminal),
    ("cmd+j", Action::ToggleTerminal),
    ("cmd+,", Action::OpenSettings),
    ("ctrl+,", Action::OpenSettings),
    ("cmd+shift+h", Action::ReplaceInProject),
    ("ctrl+shift+h", Action::ReplaceInProject),
    ("cmd+shift+g", Action::ShowSourceControl),
    ("ctrl+shift+g", Action::ShowSourceControl),
    ("cmd+alt+b", Action::ToggleBlame),
    ("ctrl+alt+b", Action::ToggleBlame),
    ("cmd+alt+[", Action::Fold),
    ("cmd+alt+]", Action::Unfold),
    ("ctrl+shift+[", Action::Fold),
    ("ctrl+shift+]", Action::Unfold),
    ("cmd+f12", Action::GoToImplementation),
    ("ctrl+f12", Action::GoToImplementation),
    ("cmd+shift+space", Action::SignatureHelp),
    ("ctrl+shift+space", Action::SignatureHelp),
    ("ctrl+shift+f", Action::FindInProject),
    ("ctrl+alt+f", Action::Replace),
    ("f5", Action::StartDebugging),
    ("shift+f5", Action::StopDebugging),
    ("f11", Action::StepInto),
    ("shift+f11", Action::StepOut),
    ("ctrl+f8", Action::ToggleBreakpoint),
    ("ctrl+alt+q", Action::ToggleReadDocs),
    ("cmd+alt+q", Action::ToggleReadDocs),
    ("ctrl+alt+v", Action::OpenPreviewToSide),
    ("cmd+alt+v", Action::OpenPreviewToSide),
    ("shift+f7", Action::RunFileTests),
    ("ctrl+f7", Action::RerunTest),
    ("shift+f6", Action::FocusPreviousEditor),
    ("f12", Action::GoToDefinition),
    ("shift+f12", Action::FindReferences),
    ("shift+alt+h", Action::ShowCallHierarchy),
    ("f9", Action::Hover),
    ("ctrl+space", Action::TriggerCompletion),
    ("f2", Action::RenameSymbol),
    ("cmd+.", Action::CodeActions),
    ("ctrl+.", Action::CodeActions),
    ("alt+enter", Action::CodeActions),
    ("f8", Action::ShowProblems),
    ("cmd+shift+m", Action::ShowProblems),
    ("ctrl+shift+m", Action::ShowProblems),
    ("cmd+b", Action::ToggleExplorer),
    ("ctrl+b", Action::ToggleExplorer),
    ("cmd+shift+e", Action::FocusExplorer),
    ("ctrl+shift+e", Action::FocusExplorer),
    ("ctrl+h", Action::FocusLeft),
    ("ctrl+l", Action::FocusRight),
    ("ctrl+pagedown", Action::NextTab),
    ("ctrl+pageup", Action::PreviousTab),
    ("cmd+alt+right", Action::NextTab),
    ("cmd+alt+left", Action::PreviousTab),
    ("cmd+1", Action::Tab1),
    ("cmd+2", Action::Tab2),
    ("cmd+3", Action::Tab3),
    ("cmd+4", Action::Tab4),
    ("cmd+5", Action::Tab5),
    ("cmd+6", Action::Tab6),
    ("cmd+7", Action::Tab7),
    ("cmd+8", Action::Tab8),
    ("cmd+9", Action::Tab9),
    ("alt+1", Action::Tab1),
    ("alt+2", Action::Tab2),
    ("alt+3", Action::Tab3),
    ("alt+4", Action::Tab4),
    ("alt+5", Action::Tab5),
    ("alt+6", Action::Tab6),
    ("alt+7", Action::Tab7),
    ("alt+8", Action::Tab8),
    ("alt+9", Action::Tab9),
    ("left", Action::CursorLeft),
    ("right", Action::CursorRight),
    ("up", Action::CursorUp),
    ("down", Action::CursorDown),
    ("alt+left", Action::CursorWordLeft),
    ("alt+right", Action::CursorWordRight),
    ("alt+b", Action::CursorWordLeft),
    ("alt+f", Action::CursorWordRight),
    ("ctrl+left", Action::CursorWordLeft),
    ("ctrl+right", Action::CursorWordRight),
    ("home", Action::CursorLineStart),
    ("end", Action::CursorLineEnd),
    ("cmd+left", Action::CursorLineStart),
    ("cmd+right", Action::CursorLineEnd),
    ("cmd+up", Action::CursorTop),
    ("cmd+down", Action::CursorBottom),
    ("ctrl+home", Action::CursorTop),
    ("ctrl+end", Action::CursorBottom),
    ("pageup", Action::CursorPageUp),
    ("pagedown", Action::CursorPageDown),
    ("shift+left", Action::SelectLeft),
    ("shift+right", Action::SelectRight),
    ("shift+up", Action::SelectUp),
    ("shift+down", Action::SelectDown),
    ("alt+shift+left", Action::SelectWordLeft),
    ("alt+shift+right", Action::SelectWordRight),
    ("ctrl+shift+left", Action::SelectWordLeft),
    ("ctrl+shift+right", Action::SelectWordRight),
    ("shift+home", Action::SelectLineStart),
    ("shift+end", Action::SelectLineEnd),
    ("cmd+shift+left", Action::SelectLineStart),
    ("cmd+shift+right", Action::SelectLineEnd),
    ("cmd+shift+up", Action::SelectTop),
    ("cmd+shift+down", Action::SelectBottom),
    ("ctrl+shift+home", Action::SelectTop),
    ("ctrl+shift+end", Action::SelectBottom),
    ("shift+pageup", Action::SelectPageUp),
    ("shift+pagedown", Action::SelectPageDown),
];

pub struct Keymap {
    bindings: HashMap<Chord, Action>,
    /// Whether ⌘ keys reach CodeOS, which decides the keys shown in menus.
    pub cmd_works: bool,
}

impl Keymap {
    pub fn defaults() -> Keymap {
        let bindings = DEFAULTS.iter().filter_map(|(k, a)| Some((Chord::parse(k)?, *a))).collect();
        Keymap { bindings, cmd_works: false }
    }

    /// Defaults with the user's keybindings.toml on top. Returns problems found in the file.
    pub fn load(path: &Path) -> (Keymap, Vec<String>) {
        let mut keymap = Keymap::defaults();
        let mut problems = Vec::new();
        let Ok(text) = std::fs::read_to_string(path) else { return (keymap, problems) };
        match text.parse::<toml::Table>() {
            Ok(table) => {
                let bindings = table.get("bindings").and_then(|b| b.as_table());
                for (key, value) in bindings.into_iter().flatten() {
                    let Some(chord) = Chord::parse(key) else {
                        problems.push(format!("unknown key {key:?}"));
                        continue;
                    };
                    match value.as_str() {
                        Some("none") => {
                            keymap.bindings.remove(&chord);
                        }
                        Some(id) => match Action::from_id(id) {
                            Some(action) => {
                                keymap.bindings.insert(chord, action);
                            }
                            None => problems.push(format!("unknown action {id:?}")),
                        },
                        None => problems.push(format!("{key:?} needs an action id")),
                    }
                }
            }
            Err(e) => problems.push(format!("{}: {}", path.display(), e.message())),
        }
        (keymap, problems)
    }

    /// Every key and its action, for the Keymaps picker.
    pub fn bindings(&self) -> impl Iterator<Item = (Chord, Action)> + '_ {
        self.bindings.iter().map(|(c, a)| (*c, *a))
    }

    pub fn get(&self, chord: &Chord) -> Option<Action> {
        self.bindings.get(chord).copied()
    }

    /// The key to show for an action: a ⌘ key when ⌘ works here, else the first other one.
    pub fn shortcut(&self, action: Action) -> Option<Chord> {
        let mut keys: Vec<Chord> =
            self.bindings.iter().filter(|(_, a)| **a == action).map(|(c, _)| *c).collect();
        keys.sort_by_key(|c| (c.mods.count_ones(), c.mods, format!("{c}")));
        let works = |c: &&Chord| self.cmd_works || c.mods & CMD == 0;
        let preferred = keys.iter().filter(works).find(|c| (c.mods & CMD != 0) == self.cmd_works);
        preferred.or_else(|| keys.iter().find(works)).copied()
    }

    /// Every key bound to an action, ⌘ keys left out where ⌘ does not reach CodeOS.
    pub fn all_shortcuts(&self, action: Action) -> Vec<Chord> {
        let mut keys: Vec<Chord> = self
            .bindings
            .iter()
            .filter(|(c, a)| **a == action && (self.cmd_works || c.mods & CMD == 0))
            .map(|(c, _)| *c)
            .collect();
        keys.sort_by_key(|c| (c.mods.count_ones(), c.mods, format!("{c}")));
        keys
    }

    pub fn shortcut_label(&self, action: Action) -> String {
        self.shortcut(action).map(|c| c.to_string()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyEventKind;

    fn ev(code: KeyCode, m: KeyModifiers) -> KeyEvent {
        KeyEvent::new_with_kind(code, m, KeyEventKind::Press)
    }

    #[test]
    fn every_default_parses() {
        for (k, _) in DEFAULTS {
            assert!(Chord::parse(k).is_some(), "{k}");
        }
    }

    #[test]
    fn events_match_parsed_chords() {
        let p = Chord::from_event(&ev(KeyCode::Char('P'), KeyModifiers::SUPER | KeyModifiers::SHIFT));
        assert_eq!(p, Chord::parse("cmd+shift+p").unwrap());
        let tab = Chord::from_event(&ev(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!(tab, Chord::parse("shift+tab").unwrap());
        let q = Chord::from_event(&ev(KeyCode::Char('?'), KeyModifiers::SHIFT));
        assert_eq!(q, Chord::parse("?").unwrap());
    }

    #[test]
    fn user_file_rebinds_and_unbinds() {
        let dir = std::env::temp_dir().join(format!("codeos-keys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("keybindings.toml");
        std::fs::write(&path, "[bindings]\n\"cmd+k\" = \"file.save\"\n\"cmd+p\" = \"none\"\n\"cmd+j\" = \"nope\"\n")
            .unwrap();
        let (keymap, problems) = Keymap::load(&path);
        assert_eq!(keymap.get(&Chord::parse("cmd+k").unwrap()), Some(Action::Save));
        assert_eq!(keymap.get(&Chord::parse("cmd+p").unwrap()), None);
        assert_eq!(problems.len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn shortcut_prefers_cmd_only_when_it_works() {
        let mut keymap = Keymap::defaults();
        assert_eq!(keymap.shortcut_label(Action::GoToFile), "Ctrl+P");
        keymap.cmd_works = true;
        assert_eq!(keymap.shortcut_label(Action::GoToFile), "Cmd+P");
    }
}
