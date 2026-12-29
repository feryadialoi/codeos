//! The Keyboard Shortcuts overlay (`?`, F10): every key CodeOS knows, grouped, and
//! filtered as you type.

use crate::app::App;
use crate::keymap::Action;

pub struct Help {
    pub query: String,
    pub scroll: usize,
    /// Headings (by prefix) of the sections for where `?` was pressed, shown first.
    pub context: &'static [&'static str],
}

/// One row: a section heading (no keys) or keys with what they do.
pub struct Row {
    pub keys: String,
    pub what: String,
    pub heading: bool,
}

impl Help {
    pub fn new(context: &'static [&'static str]) -> Help {
        Help { query: String::new(), scroll: 0, context }
    }

    /// The sections that matter where the user is now.
    pub fn context_of(app: &App) -> &'static [&'static str] {
        use crate::app::Focus;
        use crate::vim::Mode;
        if app.palette.is_some() {
            return &["All Commands", "Find"];
        }
        if app.focus == Focus::TestResults {
            return &["Test Results Panel"];
        }
        if app.focus == Focus::Explorer {
            return &["Explorer", "View and Tabs", "Files"];
        }
        if app.tabs.is_empty() {
            return &["Explorer", "Files", "Go to and Commands"];
        }
        match app.vim.as_ref().map(|v| v.mode) {
            Some(Mode::Normal) => &["Vim: Space", "Vim: Moving", "Vim: Changing", "Vim: Modes"],
            Some(Mode::Visual | Mode::VisualLine | Mode::VisualBlock) => &["Vim: Visual", "Vim: Text Objects", "Vim: Moving"],
            Some(Mode::Insert | Mode::Replace) => &["Editing", "Selection and", "Vim: Modes"],
            None => &["Editing", "Selection and", "Go to and Commands", "Find"],
        }
    }
}

fn heading(rows: &mut Vec<Row>, title: &str) {
    rows.push(Row { keys: String::new(), what: title.to_string(), heading: true });
}

fn row(rows: &mut Vec<Row>, keys: &str, what: &str) {
    rows.push(Row { keys: keys.to_string(), what: what.to_string(), heading: false });
}

/// The section an action is listed under.
fn section(action: Action) -> &'static str {
    let id = action.id();
    match id.split('.').next().unwrap_or("") {
        "file" | "editor" | "app" => "Files",
        "palette" | "go" | "help" | "vim" => "Go to and Commands",
        "find" => "Find",
        "edit" => "Editing",
        "selection" => "Selection and Multiple Cursors",
        "cursor" => "Moving the Cursor",
        "select" => "Selecting",
        "http" | "db" | "task" => "Tools",
        _ => "View and Tabs",
    }
}

const SECTIONS: &[&str] = &[
    "Files",
    "Go to and Commands",
    "Find",
    "Editing",
    "Selection and Multiple Cursors",
    "Moving the Cursor",
    "Selecting",
    "View and Tabs",
    "Tools",
];

fn vim_rows(rows: &mut Vec<Row>) {
    heading(rows, "Vim: Space Commands (Normal mode)");
    for (key, action) in crate::vim::LEADER {
        let key = if *key == ' ' { "Space".to_string() } else { key.to_string() };
        row(rows, &format!("Space {key}"), action.title());
    }
    row(rows, "Space 1 … Space 9", "Open pinned file 1 to 9 (Space M pins, Space ' lists: J/K move, dd removes)");
    row(rows, "gd  gr  K", "Go to Definition, References, Hover");
    row(rows, "]d  [d  ]e  [e", "Next / previous diagnostic, error (a count steps that many)");
    row(rows, "]t  [t", "Next / previous TODO comment (TODO FIXME HACK WARN PERF NOTE TEST)");
    row(rows, "gl", "Show this line's diagnostics");
    row(rows, "Space h  Space l", "Focus the split to the left / right (Ctrl+H Ctrl+L also reach the Explorer)");
    row(rows, "Shift+Tab  Tab", "Back / forward in the jump list (also Ctrl+O Ctrl+I)");
    row(rows, "g1  g2  g3  g0", "In a merge conflict: keep yours, theirs, both, the base (g Enter: the part the cursor is in)");
    row(rows, "Space o", "Toggle focus between the Explorer (or Source Control, when shown) and the open file or diff");
    row(rows, "gf  gx", "Open the file (path:line) / the URL under the cursor");
    row(rows, "]]  [[", "Next / previous function or type");
    row(rows, "g;  g,", "Previous / next change");
    row(rows, "]s  [s", "Next / previous misspelled word (spell setting: Markdown, commit messages, comments)");
    row(rows, "z=  zg  zw", "Spelling suggestions (1-9 or Enter picks); add the word to spell.txt; mark it wrong");

    heading(rows, "Vim: Windows (Space keys, gw, or Ctrl+W then a key)");
    row(rows, "Space \\  Space c", "Split the editor, close the split (the editor when there is one)");
    row(rows, "gw w", "Next window, wrapping (the Explorer when shown)");
    row(rows, ":vs file  :sp file", "Split the editor and open the file there (path from the project root)");
    row(rows, "gw o", "Close the other splits");
    row(rows, "gw m", "Maximize the split; again restores the others");

    heading(rows, "Vim: Several Cursors");
    row(rows, "gn", "Add a cursor at the next match of the word (also Cmd+D)");
    row(rows, "gj  gk", "Add a cursor below / above (also Ctrl+Alt+↓ ↑)");
    row(rows, "i a I A c s d x y p P", "Act at every cursor; h j k l w b 0 ^ $ move them all");
    row(rows, "v", "Turn the cursors into one Visual Block: e $ grow it, y d c I A act on it");
    row(rows, "Esc", "Back to one cursor");

    heading(rows, "Vim: Modes");
    row(rows, "i  a", "Type before / after the cursor");
    row(rows, "I  A", "Type at the line start / end");
    row(rows, "o  O", "Open a new line below / above");
    row(rows, "v  V", "Select characters / whole lines (Visual)");
    row(rows, "Esc  Ctrl+[  Ctrl+C", "Back to Normal mode");
    row(rows, "Insert: Ctrl+H Ctrl+W Ctrl+U", "Delete the character, word, or line start before the cursor");
    row(rows, "Insert: Ctrl+R reg  Ctrl+O", "Put in a register; run one Normal command");
    row(rows, "Insert: Tab  Alt+→ (Ctrl+→)", "Take the AI suggestion / its next word (ai_completion in config.toml)");
    row(rows, ":", "Go to Line (type a number)");

    heading(rows, "Vim: Moving");
    row(rows, "h j k l  ← ↓ ↑ →", "Left, down, up, right");
    row(rows, "w  b  e", "Next word, previous word, end of word");
    row(rows, "W  B  E", "The same over WORDS (split by spaces only)");
    row(rows, "0  ^  $", "Line start, first character, line end");
    row(rows, "gg  G", "First line, last line (5G: line 5)");
    row(rows, "{  }", "Previous / next blank line");
    row(rows, "%", "Matching bracket");
    row(rows, "f t F T + char", "To (or before) a character on the line");
    row(rows, ";  ,", "Repeat the last f t F T, forward / back");
    row(rows, "s + chars + label", "Jump to a match on screen by its label (also after d c > <, and in Visual; Enter: the nearest)");
    row(rows, "Enter  +", "First character of the next line");
    row(rows, "zj  zk", "Half a page down / up (also Ctrl+D Ctrl+U)");
    row(rows, "zz  zt  zb", "Scroll the line to the middle / top / bottom");
    row(rows, "gt  gT", "Next / previous tab");
    row(rows, "3j  5w ...", "A number repeats a move");

    heading(rows, "Vim: Changing Text");
    row(rows, "d + move", "Delete (dw, d$, dj, dgg, dt) ...)");
    row(rows, "c + move", "Change: delete, then type (cw, c$ ...)");
    row(rows, "y + move", "Copy (yw, y$ ...)");
    row(rows, ">  < + move", "Indent / outdent lines");
    row(rows, "gc + move", "Toggle line comments");
    row(rows, "dd cc yy >> << gcc", "The operator on the whole line (3dd: three lines)");
    row(rows, "x  X", "Delete the character under / before the cursor");
    row(rows, "D  C  Y", "Delete / change to line end, copy the line");
    row(rows, "cl  S", "Change one character (s is jump labels) / the whole line");
    row(rows, "r + char", "Replace the character under the cursor");
    row(rows, "J", "Join the next line onto this one");
    row(rows, "~", "Switch upper / lower case");
    row(rows, "p  P", "Paste after / before (lines go below / above)");
    row(rows, "u  U", "Undo, redo (also Ctrl+R)");
    row(rows, "g-  g+", "Older / newer text state, across undo branches");
    row(rows, "Space u", "Undo Tree: j k preview a state, Enter keeps it, Esc goes back");
    row(rows, ".", "Repeat the last change");

    heading(rows, "Vim: Text Objects (after d c y, or in Visual)");
    row(rows, "iw  aw", "Inside a word / a word with its space");
    row(rows, "i\"  a\"  i'  i`", "Inside / around quotes");
    row(rows, "i(  i[  i{  i<", "Inside brackets (ib = i(, iB = i{)");
    row(rows, "a(  a[  a{  a<", "Brackets included");
    row(rows, "ip  ap", "A paragraph");
    row(rows, "af  if", "A function or method / its body (2af: the one around it)");
    row(rows, "ac  ic", "A class, struct, impl, interface or type / its body");
    row(rows, "aa  ia", "An argument or parameter, with / without its comma");

    heading(rows, "Vim: Visual Mode");
    row(rows, "any move", "Grow the selection");
    row(rows, "d  x  c  y", "Delete, delete, change, copy the selection");
    row(rows, ">  <", "Indent / outdent the selected lines");
    row(rows, "~  u  U", "Switch case, lower case, upper case");
    row(rows, "p", "Replace the selection with the clipboard");
    row(rows, "o", "Jump to the other end of the selection");
    row(rows, "gj gk then v", "Visual Block over the cursors: the same columns on every line (also Ctrl+V, Alt+drag); I A type on every line");
    row(rows, "iw  i( ...", "Select a text object");

    heading(rows, "Vim: Find");
    row(rows, "/  Space f", "Find in file");
    row(rows, "n  N", "Next / previous match");
    row(rows, "*  #", "Find the word under the cursor, forward / back");

    heading(rows, "Vim: Quickfix List");
    row(rows, ":grep pat  :vimgrep /pat/", "Fill it with the project's matching lines");
    row(rows, "Ctrl+Q in a picker", "Fill it with the picker's places (Find in Project, References, Problems)");
    row(rows, ":cdiag", "Fill it with every diagnostic");
    row(rows, ":copen  :cclose", "Show / hide the list under the editors (Enter opens, q closes)");
    row(rows, "]q  [q  :cn  :cp", "Next / previous entry (a count steps that many)");
    row(rows, ":cfirst  :clast  :cc N", "First, last, or entry N");
    row(rows, ":cdo cmd  :cfdo cmd", "Run an ex command (s/a/b/, normal ...) at each entry / once per file");

    heading(rows, "Vim: Outline (Space E)");
    row(rows, "j  k  g  G", "Move through the file's symbols (the one at the cursor is marked)");
    row(rows, "Enter  click", "Go to the symbol");
    row(rows, "za  h  l", "Fold / unfold a symbol's children (h on a child goes up to its parent)");
    row(rows, "Esc  q", "Back to the file / hide the Outline");
    row(rows, "Breadcrumb click", "List what is beside that part: the folder's files, or the sibling symbols");

    heading(rows, "Test Results Panel");
    row(rows, "Mouse wheel", "Scroll the output (the panel does not need focus)");
    row(rows, "Click  gw j", "Focus the panel");
    row(rows, "j  k  Ctrl+D  Ctrl+U", "Scroll a line / half a page");
    row(rows, "g  G", "Top / bottom of the output");
    row(rows, "Esc  Ctrl+W k", "Back to the editor (the panel stays)");
    row(rows, "q", "Close the panel");
}

/// Moves the sections whose heading starts with one of `first` to the top, in that order.
pub fn lift(rows: Vec<Row>, first: &[&str]) -> Vec<Row> {
    let mut sections: Vec<Vec<Row>> = Vec::new();
    for r in rows {
        if r.heading || sections.is_empty() {
            sections.push(Vec::new());
        }
        sections.last_mut().unwrap().push(r);
    }
    let rank = |s: &Vec<Row>| first.iter().position(|p| s[0].what.starts_with(p)).unwrap_or(first.len());
    // A stable sort keeps every other section in its usual place.
    sections.sort_by_key(rank);
    sections.into_iter().flatten().collect()
}

/// Every row of the overlay, the sections for where the user is first.
pub fn rows(app: &App) -> Vec<Row> {
    let context = app.help.as_ref().map_or(&[][..], |h| h.context);
    lift(all_rows(app), context)
}

/// A chord vim handles itself in Normal and Insert alike.
fn vim_takes(c: &crate::keymap::Chord) -> bool {
    c.mods == crate::keymap::CTRL && matches!(c.key, ratatui::crossterm::event::KeyCode::Char('w' | 'u' | 'r' | 'o'))
}

fn all_rows(app: &App) -> Vec<Row> {
    let mut rows = Vec::new();
    let vim = app.vim_enabled();
    if vim {
        vim_rows(&mut rows);
    }

    for title in SECTIONS {
        let mut part = Vec::new();
        for &action in Action::ALL {
            if section(action) != *title {
                continue;
            }
            // In vim mode ⌃W ⌃U ⌃R ⌃O belong to vim in both Normal and Insert, so a shortcut on
            // one of them never reaches the action there.
            let keys: Vec<String> = app
                .keymap
                .all_shortcuts(action)
                .iter()
                .filter(|c| !(vim && vim_takes(c)))
                .map(|c| c.to_string())
                .collect();
            let keys = if keys.is_empty() { "All Commands".to_string() } else { keys.join("  ") };
            let what = action.title().split_once(": ").map_or(action.title(), |(_, t)| t);
            row(&mut part, &keys, what);
        }
        if !part.is_empty() {
            let name = if vim { format!("{title} (Insert mode, and Ctrl / Cmd keys in Normal)") } else { title.to_string() };
            heading(&mut rows, &name);
            rows.extend(part);
        }
    }

    heading(&mut rows, "All Commands and Go to File");
    row(&mut rows, "type", "Filter by fuzzy match");
    row(&mut rows, "↑ ↓  Enter", "Choose, open");
    row(&mut rows, "@ name", "In Go to File: jump to a symbol in this file");
    row(&mut rows, ": number", "In Go to File: go to line (12 or 12:5 for a column)");
    row(&mut rows, "Enter  Shift+Enter", "In Find: next / previous match");
    row(&mut rows, "Esc", "Close (Go to Symbol puts the cursor back)");
    row(&mut rows, "Ctrl+Q", "Send the listed places to the quickfix list");
    row(&mut rows, "Tab  Shift+Tab", "In Workspace Diagnostics: all, errors, warnings, information");
    row(&mut rows, "Space ;", "Resume Last Picker: its query and selection as you left them");

    heading(&mut rows, "Explorer and Welcome Screen");
    row(&mut rows, "↑ ↓  j k", "Move");
    row(&mut rows, "← →  h l", "Collapse / expand a folder (l opens a file)");
    row(&mut rows, "Enter  Space", "Open the file, or open / close the folder");
    row(&mut rows, "Home  End  g G", "First / last entry");
    row(&mut rows, "Esc", "Back to the Editor");
    row(&mut rows, "Ctrl+L  Space o", "To the open file (Ctrl+H from the first split comes back here)");
    row(&mut rows, "zh  zl", "Scroll a long name sideways (also Shift+wheel or a sideways swipe; the panel follows the selected row on its own)");
    for (key, action) in crate::app::LETTERS {
        let what = action.title().split_once(": ").map_or(action.title(), |(_, t)| t);
        let what = if *key == 'q' { "Quit (welcome screen only)".to_string() } else { what.to_string() };
        row(&mut rows, &key.to_string(), &what);
    }

    heading(&mut rows, "Git: History, Branches, Stash, Pull Requests");
    row(&mut rows, "Space L", "File History: the file's commits; moving shows each one's diff, Enter the whole commit");
    row(&mut rows, "F7  Shift+F7", "In any diff: the next and previous change (also ]c and [c)");
    row(&mut rows, "Enter  t", "In any diff: on \"unchanged lines\" shows them, on a line opens the file there; side by side or one column");
    row(&mut rows, "Enter  r", "In a commit or compare tab: a file row jumps to its diff; read again");
    row(&mut rows, "Space V", "Branches: Enter switches (refused if changes would be overwritten), Ctrl+N new from the typed name, Ctrl+D or dd deletes after asking");
    row(&mut rows, "Ctrl+T", "In Branches: a worktree of the selected branch, in a folder beside the project");
    row(&mut rows, "Enter  Ctrl+N  Ctrl+D", "In Git: Worktrees: open it in place of this folder, new from the typed name, delete its folder after asking");
    row(&mut rows, "Ctrl+R", "In Git: Worktrees: review its work here, hunk by hunk (Review Agent Work)");
    row(&mut rows, "Enter  p  dd", "In Git: Stash List: apply, pop, drop (asks first)");
    row(&mut rows, "Space J", "lazygit in a floating window (brew install lazygit); quitting it reloads git state and files");
    row(&mut rows, "c  S  r", "In a pull request (Git: Pull Requests): comment on the line, submit the review (comment, approve, request changes), read it again");

    heading(&mut rows, "Mouse");
    row(&mut rows, "click", "Place the cursor, pick a file or tab");
    row(&mut rows, "Shift+click  drag", "Select");
    row(&mut rows, "wheel", "Scroll");
    row(&mut rows, "× or middle click", "Close a tab");

    if !vim {
        heading(&mut rows, "Vim Mode");
        row(&mut rows, "All Commands: Vim Mode: Toggle", "Turn vim keys on (or mode = \"vim\" in config.toml)");
        row(&mut rows, "why", "Space commands need no Cmd, which Rex and iTerm2 keep for themselves");
        vim_rows(&mut rows);
    }

    heading(&mut rows, "Tools: REST Client, Database, Tasks");
    row(&mut rows, "Space t  ▶ Send", "In a .http / .rest file: send the request under the cursor; the response opens beside it");
    row(&mut rows, "{{var}}  @var = v", "Variables, http-client.env.json environments, {{$uuid}} {{$timestamp}} {{$randomInt}}");
    row(&mut rows, "# @name x  {{x.response.body.$.id}}", "Use a value from an earlier named request's response");
    row(&mut rows, "Space t  ▶ Run", "In a .sql file: run the statement under the cursor (or the selection); the result opens beside it as a table");
    row(&mut rows, "Space .", "Tasks: package.json scripts, cargo, go, make, just, Taskfile, [[task]] in config.toml; Enter runs one in a terminal tab");
    row(&mut rows, "All Commands: Database: Browse", "Connections, then tables: Enter shows the first 100 rows, d (or Tab) the columns and indexes");

    heading(&mut rows, "This Help");
    row(&mut rows, "type", "Filter");
    row(&mut rows, "↑ ↓  PgUp PgDn", "Scroll");
    row(&mut rows, "Esc  F10", "Close");

    heading(&mut rows, "Settings (~/.config/codeos)");
    row(&mut rows, "config.toml", "mode = \"vim\" | \"default\", icons = \"nerd\" | \"none\"");
    row(&mut rows, "keybindings.toml", "[bindings] \"ctrl+e\" = \"go.toFile\", or \"none\" to unbind");
    rows
}

/// The rows matching the filter: a heading stays when anything under it matches, and
/// matching a heading keeps its whole section.
pub fn filtered(rows: Vec<Row>, query: &str) -> Vec<Row> {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
    if words.is_empty() {
        return rows;
    }
    let hit = |text: &str| {
        let text = text.to_lowercase();
        words.iter().all(|w| text.contains(w.as_str()))
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        // One section: a heading and its rows.
        let start = i;
        i += 1;
        while i < rows.len() && !rows[i].heading {
            i += 1;
        }
        let section = &rows[start..i];
        let whole = section[0].heading && hit(&section[0].what);
        let matching: Vec<usize> = (start..i)
            .filter(|&r| !rows[r].heading && (whole || hit(&format!("{} {} {}", rows[r].keys, rows[r].what, rows[start].what))))
            .collect();
        if matching.is_empty() {
            continue;
        }
        out.push(start);
        out.extend(matching);
    }
    let mut rows: Vec<Option<Row>> = rows.into_iter().map(Some).collect();
    out.into_iter().filter_map(|r| rows[r].take()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_keeps_heading_of_matches() {
        let mut rows = Vec::new();
        heading(&mut rows, "Files");
        row(&mut rows, "Ctrl+S", "Save");
        row(&mut rows, "Ctrl+N", "New File");
        heading(&mut rows, "Find");
        row(&mut rows, "Ctrl+F", "Find in File");
        let out = filtered(rows, "save");
        let names: Vec<&str> = out.iter().map(|r| r.what.as_str()).collect();
        assert_eq!(names, ["Files", "Save"]);
    }

    #[test]
    fn lift_puts_context_first() {
        let mut rows = Vec::new();
        heading(&mut rows, "Files");
        row(&mut rows, "Ctrl+S", "Save");
        heading(&mut rows, "Explorer");
        row(&mut rows, "↑ ↓", "Move");
        heading(&mut rows, "Mouse");
        let out = lift(rows, &["Explorer"]);
        let names: Vec<&str> = out.iter().map(|r| r.what.as_str()).collect();
        assert_eq!(names, ["Explorer", "Move", "Files", "Save", "Mouse"]);
    }

    #[test]
    fn every_action_is_listed() {
        // Each action falls in a listed section, so the overlay shows them all.
        for &a in Action::ALL {
            assert!(SECTIONS.contains(&section(a)), "{a:?}");
        }
    }
}
