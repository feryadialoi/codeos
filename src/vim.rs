//! Vim mode: Normal, Insert and Visual modes on top of the Editor. Commands get a Space
//! leader, so none of them needs ⌘, which terminals such as Rex and iTerm2 keep for
//! themselves. Insert mode is the ordinary editor.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::App;
use crate::editor::Editor;
use crate::keymap::Action;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Normal,
    Insert,
    Visual,
    VisualLine,
    /// ⌃v: a rectangle of columns over several lines, drawn and edited as one cursor per line.
    VisualBlock,
    /// R: typing writes over the characters under the cursor.
    Replace,
}

impl Mode {
    /// Insert and Replace: keys type text.
    pub fn typing(self) -> bool {
        matches!(self, Mode::Insert | Mode::Replace)
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::Normal => "NORMAL",
            Mode::Insert => "INSERT",
            Mode::Visual => "VISUAL",
            Mode::VisualLine => "V-LINE",
            Mode::VisualBlock => "V-BLOCK",
            Mode::Replace => "REPLACE",
        }
    }
}

pub struct Vim {
    pub mode: Mode,
    /// Keys of the command being typed, like "2d" or "ci".
    pub pending: String,
    /// Key events of the change being typed, for `.`.
    recording: Vec<KeyEvent>,
    last_change: Vec<KeyEvent>,
    replaying: bool,
    /// Whether the change being recorded went into Insert mode (it ends at Esc).
    insert_change: bool,
    /// The last f, F, t or T and its character, for ; and ,.
    last_find: Option<(char, char)>,
    visual_anchor: usize,
    /// A Visual Block extended with `$`: every line to its own end, however long.
    block_eol: bool,
    /// The cursor in Visual mode; the Editor's own cursor sits one past it in a forward
    /// selection.
    vcursor: usize,
    /// q, @, m, ' or ` typed, waiting for its register or mark letter; with @, its count.
    wait: Option<(char, usize)>,
    /// The macro being recorded: its register and the keys so far.
    pub macro_rec: Option<(char, Vec<KeyEvent>)>,
    macros: std::collections::HashMap<char, Vec<KeyEvent>>,
    last_macro: Option<char>,
    pub macro_playing: bool,
    /// The last Visual selection, for gv: its mode, anchor and cursor.
    last_visual: Option<(Mode, usize, usize)>,
    /// Places jumped from (G, %, n, marks ...), for ⌃o and ⌃i, and where in them ⌃o is.
    jumps: Vec<(Option<std::path::PathBuf>, usize)>,
    jump_at: usize,
    /// Where changes were made (for g; and g,), and the one g; last went to.
    changes: Vec<(Option<std::path::PathBuf>, usize)>,
    change_at: usize,
    /// Insert mode's ⌃R waits for a register name.
    insert_wait: bool,
    /// Insert mode's ⌃O: 1 right after it, 2 once its one Normal command is being typed.
    one_shot: u8,
    one_shot_eol: bool,
    /// `s`: jump labels being typed (flash.rs).
    pub flash: Option<crate::flash::Flash>,
}

impl Vim {
    pub fn new() -> Vim {
        Vim {
            mode: Mode::Normal,
            pending: String::new(),
            recording: Vec::new(),
            last_change: Vec::new(),
            replaying: false,
            insert_change: false,
            last_find: None,
            visual_anchor: 0,
            block_eol: false,
            vcursor: 0,
            wait: None,
            macro_rec: None,
            macros: std::collections::HashMap::new(),
            last_macro: None,
            macro_playing: false,
            last_visual: None,
            jumps: Vec::new(),
            jump_at: 0,
            changes: Vec::new(),
            change_at: 0,
            insert_wait: false,
            one_shot: 0,
            one_shot_eol: false,
            flash: None,
        }
    }

    /// The places jumped from (⌃o's list), oldest first: file and character index.
    pub fn jump_list(&self) -> &[(Option<std::path::PathBuf>, usize)] {
        &self.jumps
    }

    /// No command half typed and no register or mark letter awaited.
    pub fn idle(&self) -> bool {
        self.pending.is_empty() && self.wait.is_none() && self.flash.is_none()
    }
}

// ---- parsing -------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Motion {
    Left,
    Right,
    Down,
    Up,
    Word(bool),
    Back(bool),
    End(bool),
    LineStart,
    FirstNonBlank,
    LineEnd,
    Top,
    Bottom,
    ParaForward,
    ParaBack,
    Find(char, char),
    RepeatFind(bool),
    Match,
    NextLine,
    /// 'a (the mark's line) and `a (its exact spot).
    Mark(char, char),
    /// H, M, L: the top, middle or bottom line on screen.
    Screen(char),
    /// ge, gE: back to the end of the previous word.
    EndBack(bool),
    /// g_: the line's last non-blank character.
    LastNonBlank,
    /// _ (the line, count - 1 down) and - (count up): the first non-blank character.
    Underscore,
    LineUp,
    /// |: a column.
    Column,
    /// A place picked with jump labels (s): exclusive, like a search.
    Goto(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Target {
    Motion(Motion),
    /// dd, cc, yy, >>, <<, gcc.
    Line,
    /// iw, a", i( ...
    Object(bool, char),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Motion(Motion),
    Operator(char, Target),
    Simple(char),
    G(char),
    Replace(char),
    Leader(char),
    Z(char),
    /// ]x [x: the next and previous merge conflict.
    Bracket(char, char),
    /// ⌃W then a key: a window command.
    Window(char),
    /// ys{target}{char}: surround the target (Target::Line is yss: the line without its indent).
    Ys(Target, char),
    /// cs{old}{new}: change a surrounding.
    Cs(char, char),
    /// ds{char}: delete a surrounding.
    Ds(char),
    /// Visual S{char}: surround the selection.
    VisualS(char),
    /// s: jump labels, for an operator or not, maybe with the pattern's first character.
    Flash(Option<char>, Option<char>),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Command {
    count: Option<usize>,
    kind: Kind,
}

#[derive(PartialEq, Eq, Debug)]
enum Parsed {
    Need,
    Bad,
    Done(Command),
}

fn read_count(s: &[char], i: &mut usize) -> Option<usize> {
    let start = *i;
    if *i < s.len() && s[*i].is_ascii_digit() && s[*i] != '0' {
        while *i < s.len() && s[*i].is_ascii_digit() {
            *i += 1;
        }
    }
    (*i > start).then(|| s[start..*i].iter().collect::<String>().parse().unwrap_or(1))
}

enum MotionParse {
    Need,
    No,
    Yes(Motion),
}

fn parse_motion(c: char, s: &[char], i: &mut usize) -> MotionParse {
    use MotionParse::*;
    Yes(match c {
        'h' => Motion::Left,
        'l' => Motion::Right,
        'j' => Motion::Down,
        'k' => Motion::Up,
        'w' => Motion::Word(false),
        'W' => Motion::Word(true),
        'b' => Motion::Back(false),
        'B' => Motion::Back(true),
        'e' => Motion::End(false),
        'E' => Motion::End(true),
        '0' => Motion::LineStart,
        '^' => Motion::FirstNonBlank,
        '$' => Motion::LineEnd,
        'G' => Motion::Bottom,
        '}' => Motion::ParaForward,
        '{' => Motion::ParaBack,
        '%' => Motion::Match,
        ';' => Motion::RepeatFind(false),
        ',' => Motion::RepeatFind(true),
        '\r' | '+' => Motion::NextLine,
        'H' | 'M' | 'L' => Motion::Screen(c),
        '_' => Motion::Underscore,
        '-' => Motion::LineUp,
        '|' => Motion::Column,
        '\'' | '`' => {
            if *i >= s.len() {
                return Need;
            }
            let reg = s[*i];
            *i += 1;
            Motion::Mark(c, reg)
        }
        'f' | 't' | 'F' | 'T' => {
            if *i >= s.len() {
                return Need;
            }
            let target = s[*i];
            *i += 1;
            Motion::Find(c, target)
        }
        'g' => {
            if *i >= s.len() {
                return Need;
            }
            let m = match s[*i] {
                'g' => Motion::Top,
                'e' => Motion::EndBack(false),
                'E' => Motion::EndBack(true),
                '_' => Motion::LastNonBlank,
                _ => return No,
            };
            *i += 1;
            m
        }
        _ => return No,
    })
}

fn parse(text: &str) -> Parsed {
    let s: Vec<char> = text.chars().collect();
    let mut i = 0;
    let count = read_count(&s, &mut i);
    if i >= s.len() {
        return Parsed::Need;
    }
    let c = s[i];
    i += 1;
    let done = |kind| Parsed::Done(Command { count, kind });
    match c {
        'd' | 'c' | 'y' | '>' | '<' => {
            let count2 = read_count(&s, &mut i);
            let count = match (count, count2) {
                (Some(a), Some(b)) => Some(a * b),
                (a, b) => a.or(b),
            };
            if i >= s.len() {
                return Parsed::Need;
            }
            let t = s[i];
            i += 1;
            // ds and cs with a surrounding's name, and ys, are surround; s otherwise jumps
            // to a label (ds ab, then the label, deletes to there).
            if t == 's' {
                return match (c, s.get(i)) {
                    ('d' | 'c', None) => Parsed::Need,
                    ('d' | 'c', Some(&ch)) if !is_surround_name(ch) => Parsed::Done(Command { count, kind: Kind::Flash(Some(c), Some(ch)) }),
                    ('y' | 'c' | 'd', _) => parse_surround(c, count, &s, i),
                    _ => Parsed::Done(Command { count, kind: Kind::Flash(Some(c), None) }),
                };
            }
            let target = if t == c {
                Target::Line
            } else if t == 'i' || t == 'a' {
                if i >= s.len() {
                    return Parsed::Need;
                }
                Target::Object(t == 'i', s[i])
            } else {
                match parse_motion(t, &s, &mut i) {
                    MotionParse::Need => return Parsed::Need,
                    MotionParse::No => return Parsed::Bad,
                    MotionParse::Yes(m) => Target::Motion(m),
                }
            };
            Parsed::Done(Command { count, kind: Kind::Operator(c, target) })
        }
        'g' => {
            if i >= s.len() {
                return Parsed::Need;
            }
            match s[i] {
                'g' => done(Kind::Motion(Motion::Top)),
                'e' => done(Kind::Motion(Motion::EndBack(false))),
                'E' => done(Kind::Motion(Motion::EndBack(true))),
                '_' => done(Kind::Motion(Motion::LastNonBlank)),
                op @ ('~' | 'u' | 'U') => {
                    // g~~ guu gUU (or g~g~ ...) for the line; else a motion or a text object.
                    i += 1;
                    if i >= s.len() {
                        return Parsed::Need;
                    }
                    let t = s[i];
                    i += 1;
                    if t == 's' {
                        let op = match op {
                            '~' => 'T',
                            'u' => 'L',
                            _ => 'R',
                        };
                        return done(Kind::Flash(Some(op), None));
                    }
                    let target = if t == op || (t == 'g' && s.get(i) == Some(&op)) {
                        Target::Line
                    } else if t == 'i' || t == 'a' {
                        match s.get(i) {
                            Some(&o) => Target::Object(t == 'i', o),
                            None => return Parsed::Need,
                        }
                    } else {
                        match parse_motion(t, &s, &mut i) {
                            MotionParse::Need => return Parsed::Need,
                            MotionParse::No => return Parsed::Bad,
                            MotionParse::Yes(m) => Target::Motion(m),
                        }
                    };
                    // The case operators: ~ toggles, u lowers, U raises (as op T, L, R).
                    let op = match op {
                        '~' => 'T',
                        'u' => 'L',
                        _ => 'R',
                    };
                    done(Kind::Operator(op, target))
                }
                'c' => {
                    // gcc comments the line; gc then a motion comments those lines.
                    i += 1;
                    if i >= s.len() {
                        return Parsed::Need;
                    }
                    let t = s[i];
                    i += 1;
                    if t == 'c' {
                        return done(Kind::Operator('g', Target::Line));
                    }
                    if t == 's' {
                        return done(Kind::Flash(Some('g'), None));
                    }
                    match parse_motion(t, &s, &mut i) {
                        MotionParse::Need => Parsed::Need,
                        MotionParse::No => Parsed::Bad,
                        MotionParse::Yes(m) => done(Kind::Operator('g', Target::Motion(m))),
                    }
                }
                // gw then a key: the window commands of ⌃W that have no Space key (Space \ h l
                // c split, move and close): w next window, o close the others, m maximize,
                // j into the panel below.
                'w' => match s.get(i + 1) {
                    Some(&k @ ('w' | 'o' | 'm' | 'j')) => done(Kind::Window(k)),
                    Some(_) => Parsed::Bad,
                    None => Parsed::Need,
                },
                other => done(Kind::G(other)),
            }
        }
        'r' => match s.get(i) {
            Some(&r) => done(Kind::Replace(r)),
            None => Parsed::Need,
        },
        ' ' => match s.get(i) {
            Some(&k) => done(Kind::Leader(k)),
            None => Parsed::Need,
        },
        'z' => match s.get(i) {
            Some(&k) => done(Kind::Z(k)),
            None => Parsed::Need,
        },
        WINDOW => match s.get(i) {
            Some(&k) => done(Kind::Window(k)),
            None => Parsed::Need,
        },
        'Z' => match s.get(i) {
            Some(&k) => done(Kind::Bracket('Z', k)),
            None => Parsed::Need,
        },
        ']' | '[' => match s.get(i) {
            Some(&k) => done(Kind::Bracket(c, k)),
            None => Parsed::Need,
        },
        's' => done(Kind::Flash(None, None)),
        'x' | 'X' | 'D' | 'C' | 'S' | 'Y' | 'p' | 'P' | 'J' | 'u' | 'U' | '~' | 'i' | 'a' | 'I' | 'A' | 'o'
        | 'O' | 'v' | 'V' | 'n' | 'N' | 'K' | '*' | '#' | '.' | ':' | '/' | '?' | 'R' | '&' => done(Kind::Simple(c)),
        _ => match parse_motion(c, &s, &mut i) {
            MotionParse::Need => Parsed::Need,
            MotionParse::No => Parsed::Bad,
            MotionParse::Yes(m) => done(Kind::Motion(m)),
        },
    }
}

fn is_path_break(c: char) -> bool {
    c.is_whitespace() || "\"'`()<>[]{},;|*?".contains(c)
}

fn is_url_break(c: char) -> bool {
    c.is_whitespace() || "\"'`()<>[]{}|".contains(c)
}

/// The run of characters around column `col` (in characters) that `is_break` does not split.
fn token_at(line: &str, col: usize, is_break: fn(char) -> bool) -> Option<String> {
    let chars: Vec<char> = line.chars().collect();
    let col = col.min(chars.len().saturating_sub(1));
    if chars.is_empty() || is_break(chars[col]) {
        return None;
    }
    let mut a = col;
    while a > 0 && !is_break(chars[a - 1]) {
        a -= 1;
    }
    let mut b = col;
    while b + 1 < chars.len() && !is_break(chars[b + 1]) {
        b += 1;
    }
    Some(chars[a..=b].iter().collect())
}

/// `src/a.rs:12:5` as the name, the line and the column. A trailing colon is dropped.
fn split_location(token: &str) -> (String, Option<usize>, Option<usize>) {
    let mut name = token.trim_end_matches(':');
    let mut nums = Vec::new();
    while nums.len() < 2
        && let Some((rest, tail)) = name.rsplit_once(':')
        && let Ok(n) = tail.parse::<usize>()
    {
        nums.push(n);
        name = rest;
    }
    nums.reverse();
    (name.to_string(), nums.first().copied(), nums.get(1).copied())
}

/// ys, cs and ds (vim-surround): `i` is just after the s.
fn parse_surround(op: char, count: Option<usize>, s: &[char], mut i: usize) -> Parsed {
    let kind = match op {
        'd' => match s.get(i) {
            Some(&ch) => Kind::Ds(ch),
            None => return Parsed::Need,
        },
        'c' => match (s.get(i), s.get(i + 1)) {
            (Some(&old), Some(&new)) => Kind::Cs(old, new),
            _ => return Parsed::Need,
        },
        _ => {
            let Some(&t) = s.get(i) else { return Parsed::Need };
            i += 1;
            let target = if t == 's' {
                Target::Line
            } else if t == 'i' || t == 'a' {
                let Some(&o) = s.get(i) else { return Parsed::Need };
                i += 1;
                Target::Object(t == 'i', o)
            } else {
                match parse_motion(t, s, &mut i) {
                    MotionParse::Need => return Parsed::Need,
                    MotionParse::No => return Parsed::Bad,
                    MotionParse::Yes(m) => Target::Motion(m),
                }
            };
            match s.get(i) {
                Some(&ch) => Kind::Ys(target, ch),
                None => return Parsed::Need,
            }
        }
    };
    Parsed::Done(Command { count, kind })
}

/// What ds and cs take as a surrounding: brackets, quotes and t for tags. Any other letter
/// starts jump labels with it, so `ds` then a word jumps (the b r B a aliases stay for ys).
fn is_surround_name(ch: char) -> bool {
    matches!(ch, '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '"' | '\'' | '`' | 't')
}

/// ⌃W in the pending keys.
pub const WINDOW: char = '\u{17}';

/// What Space then a key runs in Normal mode. The Help overlay lists the same table.
pub const LEADER: &[(char, Action)] = &[
    ('p', Action::GoToFile),
    // Find in File: Space / became Toggle Comment; Space F is Find in Project.
    ('f', Action::Find),
    (',', Action::OpenSettings),
    ('!', Action::RerunTest),
    ('A', Action::ReviewAgentWork),
    ('N', Action::AnnotateLines),
    ('C', Action::PickTheme),
    (' ', Action::CommandPalette),
    ('o', Action::ToggleExplorerFocus),
    ('s', Action::GoToSymbol),
    ('/', Action::ToggleComment),
    ('g', Action::GoToLine),
    ('e', Action::ToggleExplorer),
    ('b', Action::GoToOpenEditor),
    ('w', Action::Save),
    ('W', Action::SaveAs),
    ('n', Action::NewFile),
    ('q', Action::CloseEditor),
    ('Q', Action::Quit),
    (']', Action::NextTab),
    ('[', Action::PreviousTab),
    ('?', Action::ShowShortcuts),
    ('r', Action::RenameSymbol),
    ('a', Action::CodeActions),
    ('\\', Action::SplitEditor),
    ('l', Action::FocusNextEditor),
    ('h', Action::FocusPreviousEditor),
    ('c', Action::CloseSplit),
    ('t', Action::RunTest),
    ('T', Action::RunFileTests),
    ('m', Action::ToggleReadDocs),
    ('v', Action::OpenPreviewToSide),
    ('B', Action::ToggleBreakpoint),
    ('R', Action::Replace),
    ('F', Action::FindInProject),
    ('=', Action::FormatDocument),
    ('z', Action::ToggleWrap),
    ('O', Action::OpenRecent),
    ('j', Action::ToggleTerminal),
    ('G', Action::ShowSourceControl),
    ('H', Action::ReplaceInProject),
    ('D', Action::StartDebugging),
    ('x', Action::ShowProblems),
    ('k', Action::Hover),
    ('d', Action::GoToDefinition),
    ('I', Action::ShowCallHierarchy),
    ('i', Action::PreviewHunk),
    ('S', Action::StageHunk),
    ('U', Action::ResetHunk),
    ('L', Action::FileHistory),
    ('V', Action::Branches),
    ('J', Action::Lazygit),
    ('X', Action::ShowDiagnostics),
    ('K', Action::ShowKeymaps),
    ('y', Action::ShowRegisters),
    (';', Action::ResumePicker),
    ('M', Action::PinFile),
    ('\'', Action::ShowPins),
    ('E', Action::ToggleOutline),
    ('Y', Action::ShowTodos),
    ('.', Action::RunTask),
    ('Z', Action::ToggleZen),
    ('u', Action::ShowUndoTree),
];

/// The keys that can follow a key that waits for more, for the hint window: Space, g, z.
pub fn follow_ups(pending: &str) -> Option<(&'static str, Vec<(String, String)>)> {
    let short = |a: Action| a.title().split_once(": ").map_or(a.title(), |(_, t)| t).trim_end_matches("...").to_string();
    let list = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, w)| (k.to_string(), w.to_string())).collect();
    // A count before the key does not change what follows.
    match pending.trim_start_matches(|c: char| c.is_ascii_digit()) {
        " " => Some((
            "Space",
            LEADER
                .iter()
                .filter(|(k, _)| !matches!(k, 'f' | 's'))
                .map(|(k, a)| (if *k == ' ' { "Space".into() } else { k.to_string() }, short(*a)))
                .collect(),
        )),
        "g" => Some((
            "g",
            list(&[
                ("g", "First line"),
                ("d", "Go to Definition"),
                ("r", "References"),
                ("i", "Go to Implementation"),
                ("y", "Go to Type Definition"),
                ("b", "Toggle Blame"),
                ("c", "Comment (gcc: this line)"),
                ("t", "Next tab"),
                ("T", "Previous tab"),
                ("f", "Open the file under the cursor (path:line)"),
                ("x", "Open the URL under the cursor"),
                (";", "Previous change"),
                (",", "Next change"),
                ("-", "Older text state (undo tree)"),
                ("+", "Newer text state (undo tree)"),
                ("n", "Add a cursor at the next match"),
                ("j", "Add a cursor below"),
                ("k", "Add a cursor above"),
                ("w", "Window: then w o m j (Space \\ h l c for the rest)"),
                ("1", "Conflict: keep yours"),
                ("2", "Conflict: keep theirs"),
                ("3", "Conflict: keep both"),
                ("0", "Conflict: keep the base"),
                ("Enter", "Conflict: keep the part the cursor is in"),
            ]),
        )),
        "gw" => Some((
            "gw",
            list(&[
                ("w", "Next window"),
                ("o", "Close the other splits"),
                ("m", "Maximize the split (again: restore)"),
                ("j", "Into the panel below"),
            ]),
        )),
        "\u{17}" => Some((
            "Ctrl+W",
            list(&[
                ("h", "Focus left (Explorer or split)"),
                ("l", "Focus right"),
                ("w", "Next window"),
                ("v", "Split"),
                ("s", "Split"),
                ("q", "Close split (or the editor)"),
                ("c", "Close split (or the editor)"),
                ("o", "Close the other splits"),
                ("m", "Maximize the split (again: restore)"),
            ]),
        )),
        "z" => Some((
            "z",
            list(&[
                ("z", "Line to middle"),
                ("t", "Line to top"),
                ("b", "Line to bottom"),
                ("j", "Half a page down"),
                ("k", "Half a page up"),
                ("h", "Scroll left"),
                ("l", "Scroll right"),
                ("a", "Toggle fold"),
                ("c", "Fold"),
                ("o", "Unfold"),
                ("M", "Fold all"),
                ("R", "Unfold all"),
                ("=", "Spelling suggestions"),
                ("g", "Add the word to spell.txt"),
                ("w", "Mark the word wrong"),
            ]),
        )),
        _ => None,
    }
}

/// The vim key of an action, for All Commands: its Space key, or a fold key.
pub fn key_of(action: Action) -> Option<String> {
    let fold = match action {
        Action::ToggleFold => Some("za"),
        Action::Fold => Some("zc"),
        Action::Unfold => Some("zo"),
        Action::FoldAll => Some("zM"),
        Action::UnfoldAll => Some("zR"),
        _ => None,
    };
    fold.map(str::to_string).or_else(|| {
        LEADER.iter().find(|(_, a)| *a == action).map(|(k, _)| if *k == ' ' { "Space Space".into() } else { format!("Space {k}") })
    })
}

pub fn leader_action(k: char) -> Option<Action> {
    LEADER.iter().find(|(c, _)| *c == k).map(|(_, a)| *a)
}

/// Visual mode reads keys a little differently: an operator acts on the selection at once,
/// and i or a starts a text object to select.
fn parse_visual(text: &str) -> Parsed {
    let s: Vec<char> = text.chars().collect();
    let done = |kind| Parsed::Done(Command { count: None, kind });
    match s.as_slice() {
        [op @ ('d' | 'c' | 'y' | '>' | '<')] => done(Kind::Simple(*op)),
        ['g'] => Parsed::Need,
        ['g', 'c'] => done(Kind::Simple('#')),
        ['U'] => done(Kind::Simple('U')),
        ['s'] => done(Kind::Flash(None, None)),
        ['S'] => Parsed::Need,
        ['S', ch] => done(Kind::VisualS(*ch)),
        ['i' | 'a'] => Parsed::Need,
        [ia @ ('i' | 'a'), ch] => done(Kind::Operator('v', Target::Object(*ia == 'i', *ch))),
        _ => parse(text),
    }
}

/// Commands that change the text, which `.` repeats.
fn is_change(kind: Kind) -> bool {
    match kind {
        Kind::Operator(op, _) => op != 'y',
        Kind::Simple(c) => "xXDCsSpPJ~iaIAoOR&".contains(c),
        Kind::Replace(_) | Kind::Ys(..) | Kind::Cs(..) | Kind::Ds(_) => true,
        Kind::G(c) => matches!(c, 'p' | 'P'),
        _ => false,
    }
}

/// A Visual Block's range on each of its lines, top to bottom: the columns between the
/// anchor's and the cursor's, both included, cut short by short lines. With `eol` (the
/// block was extended with `$`) every line's range runs to that line's own end.
fn block_ranges(e: &Editor, anchor: usize, cursor: usize, eol: bool) -> Vec<(usize, usize)> {
    let col = |p: usize| p - e.line_start(e.line_of(p));
    let (left, right) = (col(anchor).min(col(cursor)), col(anchor).max(col(cursor)));
    let (first, last) = (e.line_of(anchor.min(cursor)), e.line_of(anchor.max(cursor)));
    (first..=last)
        .map(|l| {
            let (start, end) = (e.line_start(l), e.line_end(l));
            let len = end - start;
            if eol {
                (start + left.min(len), end)
            } else {
                (start + left.min(len), start + (right + 1).min(len))
            }
        })
        .collect()
}

/// One cursor per line from `first` to `last` at `col`, the first line's as the main one.
/// Lines too short for `col` get none, unless `pad` (A), which fills them with spaces.
fn block_cursors(e: &mut Editor, first: usize, last: usize, col: usize, pad: bool) {
    e.single_cursor();
    let mut cursors = Vec::new();
    for l in (first..=last).rev() {
        let (start, end) = (e.line_start(l), e.line_end(l));
        let len = end - start;
        if len < col {
            if !pad {
                continue;
            }
            e.replace_range(end, end, &" ".repeat(col - len));
        }
        cursors.push(e.line_start(l) + col);
    }
    // Lines were handled bottom up, so the positions found are still right.
    let Some(main) = cursors.pop() else { return };
    e.anchor = None;
    e.set_cursor(main);
    for c in cursors {
        e.extra.push(crate::editor::Cursor::at(c, None));
    }
}

// ---- text helpers --------------------------------------------------------------------

/// 0 blank, 1 word character, 2 punctuation; big words only tell blank from not blank.
fn class(c: char, big: bool) -> u8 {
    if c.is_whitespace() {
        0
    } else if big || c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

fn word_forward(e: &Editor, pos: usize, big: bool) -> usize {
    let len = e.len();
    if pos >= len {
        return len;
    }
    let ch = |p: usize| e.file.text.char(p);
    let mut p = pos;
    let c = class(ch(p), big);
    if c != 0 {
        while p < len && class(ch(p), big) == c {
            p += 1;
        }
    }
    while p < len && ch(p).is_whitespace() {
        if ch(p) == '\n' {
            p += 1;
            // An empty line counts as a word.
            if p < len && ch(p) == '\n' {
                return p;
            }
            continue;
        }
        p += 1;
    }
    p
}

fn word_end(e: &Editor, pos: usize, big: bool) -> usize {
    let len = e.len();
    let ch = |p: usize| e.file.text.char(p);
    let mut p = pos + 1;
    while p < len && ch(p).is_whitespace() {
        p += 1;
    }
    if p >= len {
        return len.saturating_sub(1);
    }
    let c = class(ch(p), big);
    while p + 1 < len && class(ch(p + 1), big) == c {
        p += 1;
    }
    p
}

fn word_back(e: &Editor, pos: usize, big: bool) -> usize {
    let ch = |p: usize| e.file.text.char(p);
    if pos == 0 {
        return 0;
    }
    let mut p = pos - 1;
    while p > 0 && ch(p).is_whitespace() {
        p -= 1;
    }
    let c = class(ch(p), big);
    while p > 0 && class(ch(p - 1), big) == c {
        p -= 1;
    }
    p
}

/// The last line vim counts: the empty one after a final line break is not a line.
fn last_line(e: &Editor) -> usize {
    let n = e.line_count();
    if n > 1 && e.line_start(n - 1) == e.len() { n - 2 } else { n - 1 }
}

fn first_non_blank(e: &Editor, line: usize) -> usize {
    let start = e.line_start(line);
    start + e.line_text(line).chars().take_while(|c| *c == ' ' || *c == '\t').count()
}

fn is_blank_line(e: &Editor, line: usize) -> bool {
    e.line_text(line).trim().is_empty()
}

fn paragraph(e: &Editor, pos: usize, forward: bool) -> usize {
    let mut line = e.line_of(pos);
    let last = e.line_count() - 1;
    if forward {
        while line < last && is_blank_line(e, line) {
            line += 1;
        }
        while line < last && !is_blank_line(e, line) {
            line += 1;
        }
        if line == last && !is_blank_line(e, line) { e.line_end(line) } else { e.line_start(line) }
    } else {
        while line > 0 && is_blank_line(e, line) {
            line -= 1;
        }
        while line > 0 && !is_blank_line(e, line) {
            line -= 1;
        }
        e.line_start(line)
    }
}

const PAIRS: [(char, char); 4] = [('(', ')'), ('[', ']'), ('{', '}'), ('<', '>')];

fn matching(e: &Editor, pos: usize) -> Option<usize> {
    let line_end = e.line_end(e.line_of(pos));
    // The first bracket at or after the cursor on this line.
    let mut p = pos;
    let (open, close, forward) = loop {
        if p >= line_end {
            return None;
        }
        let c = e.file.text.char(p);
        if let Some(&(o, cl)) = PAIRS[..3].iter().find(|(o, cl)| *o == c || *cl == c) {
            break (o, cl, c == o);
        }
        p += 1;
    };
    let mut depth = 0isize;
    if forward {
        for q in p..e.len() {
            match e.file.text.char(q) {
                c if c == open => depth += 1,
                c if c == close => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(q);
                    }
                }
                _ => {}
            }
        }
    } else {
        for q in (0..=p).rev() {
            match e.file.text.char(q) {
                c if c == close => depth += 1,
                c if c == open => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(q);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

fn find_in_line(e: &Editor, pos: usize, kind: char, target: char, count: usize) -> Option<usize> {
    let line = e.line_of(pos);
    let (start, end) = (e.line_start(line), e.line_end(line));
    let mut p = pos;
    let mut found = 0;
    match kind {
        'f' | 't' => {
            // t from right before a match should still move to the next one.
            let mut q = if kind == 't' { pos + 1 } else { pos };
            while q + 1 < end {
                q += 1;
                if e.file.text.char(q) == target {
                    found += 1;
                    if found == count {
                        p = q;
                        break;
                    }
                }
            }
            if found < count {
                return None;
            }
            Some(if kind == 't' { p - 1 } else { p })
        }
        _ => {
            let mut q = if kind == 'T' { pos.saturating_sub(1) } else { pos };
            while q > start {
                q -= 1;
                if e.file.text.char(q) == target {
                    found += 1;
                    if found == count {
                        p = q;
                        break;
                    }
                }
            }
            if found < count {
                return None;
            }
            Some(if kind == 'T' { p + 1 } else { p })
        }
    }
}

/// The range of a text object around `pos`, and whether it is whole lines.
fn object(e: &Editor, pos: usize, inner: bool, ch: char) -> Option<(usize, usize, bool)> {
    let text = &e.file.text;
    match ch {
        'w' | 'W' => {
            let big = ch == 'W';
            let len = e.len();
            if pos >= len {
                return None;
            }
            let c = class(text.char(pos), big);
            let (mut a, mut b) = (pos, pos);
            while a > 0 && class(text.char(a - 1), big) == c && text.char(a - 1) != '\n' {
                a -= 1;
            }
            while b < len && class(text.char(b), big) == c && text.char(b) != '\n' {
                b += 1;
            }
            if !inner {
                let before = b;
                while b < len && matches!(text.char(b), ' ' | '\t') {
                    b += 1;
                }
                if b == before {
                    while a > 0 && matches!(text.char(a - 1), ' ' | '\t') {
                        a -= 1;
                    }
                }
            }
            Some((a, b, false))
        }
        '"' | '\'' | '`' => {
            let line = e.line_of(pos);
            let (start, end) = (e.line_start(line), e.line_end(line));
            let quotes: Vec<usize> = (start..end).filter(|&p| text.char(p) == ch).collect();
            let pair = quotes.chunks(2).find(|q| q.len() == 2 && q[0] <= pos && pos <= q[1]).or_else(|| {
                quotes.chunks(2).find(|q| q.len() == 2 && q[0] > pos)
            })?;
            let (open, close) = (pair[0], pair[1]);
            Some(if inner { (open + 1, close, false) } else { (open, close + 1, false) })
        }
        'p' => {
            let first_line = e.line_of(pos);
            let blank = is_blank_line(e, first_line);
            let (mut a, mut b) = (first_line, first_line);
            while a > 0 && is_blank_line(e, a - 1) == blank {
                a -= 1;
            }
            while b + 1 < e.line_count() && is_blank_line(e, b + 1) == blank {
                b += 1;
            }
            if !inner {
                while b + 1 < e.line_count() && is_blank_line(e, b + 1) {
                    b += 1;
                }
            }
            let end = if b + 1 < e.line_count() { e.line_start(b + 1) } else { e.len() };
            Some((e.line_start(a), end, true))
        }
        't' => {
            let (os, oe, cs, ce) = tag_pair(e, pos)?;
            Some(if inner { (oe, cs, false) } else { (os, ce, false) })
        }
        _ => {
            let (open, close) = match ch {
                '(' | ')' | 'b' => ('(', ')'),
                '[' | ']' => ('[', ']'),
                '{' | '}' | 'B' => ('{', '}'),
                '<' | '>' => ('<', '>'),
                _ => return None,
            };
            // The nearest unmatched opening bracket at or before the cursor.
            let mut depth = 0;
            let mut a = None;
            let mut p = pos.min(e.len().saturating_sub(1)) + 1;
            while p > 0 {
                p -= 1;
                let c = text.char(p);
                if c == close && p != pos {
                    depth += 1;
                } else if c == open {
                    if depth == 0 {
                        a = Some(p);
                        break;
                    }
                    depth -= 1;
                }
            }
            let a = a?;
            let mut depth = 0;
            let mut b = None;
            for q in a + 1..e.len() {
                let c = text.char(q);
                if c == open {
                    depth += 1;
                } else if c == close {
                    if depth == 0 {
                        b = Some(q);
                        break;
                    }
                    depth -= 1;
                }
            }
            let b = b?;
            if inner {
                // Brackets on their own lines: the lines between them.
                let mut start = a + 1;
                let mut end = b;
                if text.char(start) == '\n' && e.line_of(a) != e.line_of(b) {
                    start += 1;
                    end = e.line_start(e.line_of(b));
                }
                Some((start, end.max(start), false))
            } else {
                Some((a, b + 1, false))
            }
        }
    }
}

/// The nearest pair of HTML, XML or JSX tags around `pos`, as (open start, open end, close
/// start, close end). Nested tags of the same name pair up the way a stack does; void and
/// self-closing tags, comments and doctypes are skipped.
fn tag_pair(e: &Editor, pos: usize) -> Option<(usize, usize, usize, usize)> {
    let chars: Vec<char> = e.file.text.chars().collect();
    let n = chars.len();
    let name_char = |c: char| c.is_alphanumeric() || matches!(c, '_' | ':' | '.' | '-');
    let mut stack: Vec<(String, usize, usize)> = Vec::new();
    let mut best: Option<(usize, usize, usize, usize)> = None;
    let mut i = 0;
    while i < n {
        if chars[i] != '<' {
            i += 1;
            continue;
        }
        let closing = chars.get(i + 1) == Some(&'/');
        let mut j = i + 1 + closing as usize;
        let name_start = j;
        while j < n && name_char(chars[j]) {
            j += 1;
        }
        if j == name_start || !chars[name_start].is_alphabetic() {
            i += 1;
            continue;
        }
        let name: String = chars[name_start..j].iter().collect();
        // To the closing >, skipping quoted values and JSX {braces}.
        let mut quote = None;
        let mut braces = 0;
        let mut end = None;
        while j < n {
            let c = chars[j];
            match quote {
                Some(q) => {
                    if c == q {
                        quote = None;
                    }
                }
                None if braces > 0 => match c {
                    '{' => braces += 1,
                    '}' => braces -= 1,
                    _ => {}
                },
                None => match c {
                    '"' | '\'' => quote = Some(c),
                    '{' => braces += 1,
                    '<' => break,
                    '>' => {
                        end = Some(j + 1);
                        break;
                    }
                    _ => {}
                },
            }
            j += 1;
        }
        let Some(end) = end else {
            i += 1;
            continue;
        };
        if closing {
            if let Some(at) = stack.iter().rposition(|(n, _, _)| *n == name) {
                let (_, os, oe) = stack[at].clone();
                stack.truncate(at);
                if os <= pos && pos < end && best.is_none_or(|(bs, _, _, be)| end - os < be - bs) {
                    best = Some((os, oe, i, end));
                }
            }
        } else if chars[end - 2] != '/' {
            stack.push((name, i, end));
        }
        i = end;
    }
    best
}

/// The keys a Visual command that changes text is repeated with after the selection.
fn visual_change_keys(kind: Kind) -> Option<String> {
    Some(match kind {
        Kind::Simple('x' | 'd' | 'X' | 'D') => "d".into(),
        Kind::Simple('c' | 's' | 'C') => "c".into(),
        Kind::Simple(c @ ('>' | '<' | 'J' | '~' | 'u' | 'U')) => c.to_string(),
        Kind::Simple('#') => "gc".into(),
        Kind::VisualS(ch) => format!("S{ch}"),
        _ => return None,
    })
}

/// Keys that select a region the size of the Visual selection (anchor to cursor) from
/// wherever the cursor is, then `tail`: what `.` replays after a Visual change.
fn visual_repeat_keys(e: &Editor, mode: Mode, anchor: usize, cursor: usize, tail: &str) -> Vec<KeyEvent> {
    let (lo, hi) = (anchor.min(cursor), anchor.max(cursor));
    let (first, last) = (e.line_of(lo), e.line_of(hi));
    let col = |p: usize| p - e.line_start(e.line_of(p));
    let rows = last - first;
    let mut keys = String::new();
    let mut ctrl_v = false;
    match mode {
        Mode::VisualLine => {
            keys.push('V');
            if rows > 0 {
                keys.push_str(&format!("{rows}j"));
            }
        }
        Mode::VisualBlock => {
            ctrl_v = true;
            if rows > 0 {
                keys.push_str(&format!("{rows}j"));
            }
            let width = col(anchor).abs_diff(col(cursor));
            if width > 0 {
                keys.push_str(&format!("{width}l"));
            }
        }
        _ if rows == 0 => {
            keys.push('v');
            if hi > lo {
                keys.push_str(&format!("{}l", hi - lo));
            }
        }
        _ => keys.push_str(&format!("v{rows}j{}|", col(hi) + 1)),
    }
    keys.push_str(tail);
    let plain = |c: char| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
    let mut out = Vec::new();
    if ctrl_v {
        out.push(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL));
    }
    out.extend(keys.chars().map(plain));
    out
}

/// What a surround character puts around text: an opening bracket adds a space inside, a
/// closing one does not, and quotes and other punctuation go on both sides as they are.
fn surround_pair(ch: char) -> Option<(String, String)> {
    let pair = |a: &str, b: &str| Some((a.to_string(), b.to_string()));
    match ch {
        '(' => pair("( ", " )"),
        ')' | 'b' => pair("(", ")"),
        '[' => pair("[ ", " ]"),
        ']' | 'r' => pair("[", "]"),
        '{' => pair("{ ", " }"),
        '}' | 'B' => pair("{", "}"),
        '<' => pair("< ", " >"),
        '>' | 'a' => pair("<", ">"),
        c if c.is_alphanumeric() || c.is_whitespace() || c.is_control() => None,
        c => pair(&c.to_string(), &c.to_string()),
    }
}

/// The surrounding `ch` names around `pos` for cs and ds: the whole span with its
/// delimiters, and how long the opening and closing delimiter are.
fn surround_span(e: &Editor, pos: usize, ch: char) -> Option<(usize, usize, usize, usize)> {
    if ch == 't' {
        let (os, oe, cs, ce) = tag_pair(e, pos)?;
        return Some((os, ce, oe - os, ce - cs));
    }
    let ch = match ch {
        'b' => '(',
        'r' => '[',
        'B' => '{',
        'a' => '<',
        c => c,
    };
    if !matches!(ch, '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '"' | '\'' | '`') {
        return None;
    }
    let (a, b, _) = object(e, pos, false, ch)?;
    Some((a, b, 1, 1))
}

/// Puts `open` on a line of its own above `first` and `close` below `last`, indented like
/// `first`. Returns where the opening line starts.
fn surround_lines(e: &mut Editor, first: usize, last: usize, open: &str, close: &str) -> usize {
    let indent: String = e.line_text(first).chars().take_while(|c| *c == ' ' || *c == '\t').collect();
    let start = e.line_start(first);
    let end = e.line_end(last);
    e.begin_group();
    e.insert_at(end, &format!("\n{indent}{}", close.trim()));
    e.insert_at(start, &format!("{indent}{}\n", open.trim()));
    e.end_group();
    start
}

impl App {
    pub fn vim_enabled(&self) -> bool {
        self.vim.is_some()
    }

    pub fn toggle_vim(&mut self) {
        if self.vim.is_some() {
            self.vim = None;
            if let Some(e) = self.editor() {
                e.display_cursor = None;
                e.end_group();
            }
            self.message = Some("Vim mode off. To turn it on again: F1, then Vim Mode: Turn On".into());
        } else {
            self.vim = Some(Vim::new());
            self.message = Some("Vim mode on: Space for commands, i to type, Esc to stop. To turn it off: F1, then Vim Mode: Turn Off".into());
        }
        // Remembered for the next start.
        if !cfg!(test)
            && let Err(e) = crate::config::Config::save_mode(self.vim.is_some())
        {
            self.message = Some(format!("Could not save the mode in config.toml: {e}"));
        }
    }

    /// Whether the cursor should be a block (vim Normal and Visual) rather than a bar.
    pub fn block_cursor(&self) -> bool {
        self.palette.is_none() && self.vim.as_ref().is_some_and(|v| !v.mode.typing())
    }

    /// Remembers `pos` in the current file as a place jumped from (for ⌃o and ``), and
    /// drops the places ⌃o had stepped back over.
    fn vim_push_jump(&mut self, pos: usize) {
        let path = self.current().and_then(|e| e.file.path.clone());
        let Some(v) = self.vim.as_mut() else { return };
        v.jumps.truncate(v.jump_at);
        v.jumps.retain(|j| !(j.0 == path && j.1 == pos));
        v.jumps.push((path, pos));
        if v.jumps.len() > 100 {
            v.jumps.remove(0);
        }
        v.jump_at = v.jumps.len();
    }

    /// ⌃o (back) and ⌃i (forward) through the places jumped from, across files.
    fn vim_jump(&mut self, back: bool) {
        let here = self.current().map(|e| (e.file.path.clone(), e.cursor));
        let Some(v) = self.vim.as_mut() else { return };
        if back {
            if v.jump_at == 0 {
                return;
            }
            // Leaving the newest place: keep it, so ⌃i can come back.
            if v.jump_at == v.jumps.len()
                && let Some(h) = here.clone()
            {
                v.jumps.push(h);
            }
            v.jump_at -= 1;
        } else {
            if v.jump_at + 1 >= v.jumps.len() {
                return;
            }
            v.jump_at += 1;
        }
        let (path, pos) = v.jumps[v.jump_at].clone();
        if let Some(p) = path
            && here.as_ref().and_then(|h| h.0.as_ref()) != Some(&p)
        {
            self.open(&p);
        }
        if let Some(e) = self.editor() {
            e.set_cursor(pos.min(e.len()));
        }
        self.vim_settle();
    }

    /// ⌃a / ⌃x: adds `delta` to the number at or after the cursor on its line.
    fn vim_increment(&mut self, delta: i64) {
        let Some(e) = self.editor() else { return };
        let line = e.line_of(e.cursor);
        let start = e.line_start(line);
        let text: Vec<char> = e.line_text(line).chars().collect();
        let col = e.cursor - start;
        // The digits under or after the cursor.
        let mut a = col.min(text.len());
        while a < text.len() && !text[a].is_ascii_digit() {
            a += 1;
        }
        if a == text.len() {
            return;
        }
        while a > 0 && text[a - 1].is_ascii_digit() {
            a -= 1;
        }
        let mut b = a;
        while b < text.len() && text[b].is_ascii_digit() {
            b += 1;
        }
        let negative = a > 0 && text[a - 1] == '-';
        let from = if negative { a - 1 } else { a };
        let digits: String = text[from..b].iter().collect();
        let Ok(n) = digits.parse::<i64>() else { return };
        let new = n.saturating_add(delta).to_string();
        e.begin_group();
        e.replace_range(start + from, start + b, &new);
        e.end_group();
        e.set_cursor(start + from + new.chars().count() - 1);
    }

    /// The first and last line (0-based) of the last Visual selection, for `'<` and `'>`.
    pub(crate) fn vim_visual_lines(&self) -> Option<(usize, usize)> {
        let (_, anchor, cursor) = self.vim.as_ref()?.last_visual?;
        let e = self.current()?;
        let (a, b) = (e.line_of(anchor.min(e.len())), e.line_of(cursor.min(e.len())));
        Some((a.min(b), a.max(b)))
    }

    /// Runs `keys` as Normal mode keys, the way a macro replays them (`:normal`). A command
    /// left unfinished, an Insert, is ended with Esc. Not recorded into a macro being recorded.
    pub(crate) fn vim_feed(&mut self, keys: &str) {
        use ratatui::crossterm::event::{Event, KeyEventKind};
        let recording = self.vim.as_mut().and_then(|v| v.macro_rec.take());
        let press = |code, mods| Event::Key(KeyEvent::new_with_kind(code, mods, KeyEventKind::Press));
        for c in keys.chars() {
            let ev = match c {
                '\x1b' => press(KeyCode::Esc, KeyModifiers::NONE),
                '\r' | '\n' => press(KeyCode::Enter, KeyModifiers::NONE),
                '\t' => press(KeyCode::Tab, KeyModifiers::NONE),
                c if (c as u32) < 0x20 => press(KeyCode::Char((c as u8 + 96) as char), KeyModifiers::CONTROL),
                c if c.is_uppercase() => press(KeyCode::Char(c), KeyModifiers::SHIFT),
                c => press(KeyCode::Char(c), KeyModifiers::NONE),
            };
            self.handle(ev);
        }
        if self.vim.as_ref().is_some_and(|v| v.mode != Mode::Normal || !v.pending.is_empty()) {
            self.handle(press(KeyCode::Esc, KeyModifiers::NONE));
        }
        if let Some(v) = self.vim.as_mut() {
            v.macro_rec = recording;
        }
    }

    /// q while a macro records: keeps what was recorded under its register. The q that stops
    /// is not part of the macro.
    pub(crate) fn stop_macro(&mut self) {
        let Some(vim) = self.vim.as_mut() else { return };
        if let Some((reg, mut keys)) = vim.macro_rec.take() {
            keys.pop();
            vim.macros.insert(reg, keys);
            self.message = Some(format!("Recorded @{reg}"));
        }
    }

    /// The letter after q, @, m, ' or `.
    fn vim_register(&mut self, w: char, c: char, count: usize) {
        let Some(vim) = self.vim.as_mut() else { return };
        match w {
            'q' if c.is_ascii_alphanumeric() => {
                vim.macro_rec = Some((c, Vec::new()));
            }
            '@' => {
                let reg = if c == '@' { vim.last_macro } else { Some(c) };
                let Some(reg) = reg else {
                    self.message = Some("No macro played yet".into());
                    return;
                };
                // A macro that plays itself would never end.
                if vim.macro_playing {
                    return;
                }
                let Some(keys) = vim.macros.get(&reg).cloned() else {
                    self.message = Some(format!("Register {reg} has no macro (record one with q{reg})"));
                    return;
                };
                vim.last_macro = Some(reg);
                vim.macro_playing = true;
                for _ in 0..count.max(1) {
                    for ev in &keys {
                        self.handle(ratatui::crossterm::event::Event::Key(*ev));
                    }
                }
                if let Some(v) = self.vim.as_mut() {
                    v.macro_playing = false;
                }
            }
            'm' if c.is_ascii_alphabetic() => {
                if let Some(e) = self.editor() {
                    let at = e.cursor;
                    e.marks.insert(c, at);
                }
            }
            '"' if c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '*') => {
                self.clipboard.register = Some(c);
            }
            _ => {}
        }
    }

    /// Handles a key in vim mode. Returns false to let the ordinary editor have it (Insert
    /// mode, ⌘ keys, and Ctrl keys vim does not use).
    pub fn vim_key(&mut self, ev: KeyEvent) -> bool {
        let handled = self.vim_key_inner(ev);
        self.vim_resume_insert();
        handled
    }

    /// ⌃O in Insert mode: after its one Normal command, back to typing.
    fn vim_resume_insert(&mut self) {
        let Some(v) = self.vim.as_mut() else { return };
        match v.one_shot {
            1 => v.one_shot = 2,
            2 if v.mode != Mode::Normal => v.one_shot = 0,
            2 if v.idle() => {
                v.one_shot = 0;
                v.mode = Mode::Insert;
                let eol = v.one_shot_eol;
                if let Some(e) = self.editor() {
                    let line = e.line_of(e.cursor);
                    if eol && e.cursor + 1 == e.line_end(line) {
                        e.set_cursor(e.cursor + 1);
                    }
                }
            }
            _ => {}
        }
    }

    fn vim_key_inner(&mut self, ev: KeyEvent) -> bool {
        if self.vim.as_ref().is_some_and(|v| v.flash.is_some()) {
            self.flash_key(ev);
            return true;
        }
        // init.lua's mappings come before the built-in keys.
        let user_mode = self.vim.as_ref().filter(|v| v.wait.is_none() && !v.replaying).map(|v| match v.mode {
            Mode::Normal => 'n',
            Mode::Insert => 'i',
            Mode::Visual | Mode::VisualLine | Mode::VisualBlock => 'v',
            Mode::Replace => 'R',
        });
        if let Some(mode) = user_mode
            && self.script_key(ev, mode)
        {
            return true;
        }
        let Some(vim) = self.vim.as_mut() else { return false };
        let mods = ev.modifiers;
        let cmd = mods.intersects(KeyModifiers::SUPER | KeyModifiers::META);
        let ctrl = mods.contains(KeyModifiers::CONTROL);

        if vim.mode.typing() {
            if ev.code == KeyCode::Esc || (ctrl && ev.code == KeyCode::Char('[')) {
                vim.insert_wait = false;
                vim.one_shot = 0;
                let was_change = vim.insert_change && !vim.replaying;
                if vim.insert_change && !vim.replaying {
                    vim.recording.push(ev);
                    vim.last_change = std::mem::take(&mut vim.recording);
                    vim.insert_change = false;
                }
                vim.mode = Mode::Normal;
                if let Some(e) = self.editor() {
                    e.end_group();
                    // Several cursors stay for the next Normal command; Esc again drops them.
                    e.each(|e| {
                        let line_start = e.line_start(e.line_of(e.cursor));
                        if e.cursor > line_start {
                            e.set_cursor(e.cursor - 1);
                        }
                        e.anchor = None;
                    });
                }
                if was_change {
                    self.vim_note_change();
                }
                return true;
            }
            // ⌃R waits for a register name, and puts its text in.
            if vim.insert_wait {
                vim.insert_wait = false;
                if let KeyCode::Char(c) = ev.code
                    && !ctrl
                {
                    self.vim_insert_register(c);
                }
                return true;
            }
            if ctrl {
                // vim's Insert keys: ⌃W a word back, ⌃U the line before the cursor, ⌃R a
                // register, ⌃O one Normal command.
                match ev.code {
                    KeyCode::Char('w') => {
                        self.run(Action::DeleteWordLeft);
                        self.after_deleted();
                        return true;
                    }
                    KeyCode::Char('u') => {
                        self.run(Action::DeleteToLineStart);
                        self.after_deleted();
                        return true;
                    }
                    KeyCode::Char('r') => {
                        vim.insert_wait = true;
                        return true;
                    }
                    KeyCode::Char('o') => {
                        vim.one_shot = 1;
                        vim.mode = Mode::Normal;
                        let eol = self.current().is_some_and(|e| e.cursor == e.line_end(e.line_of(e.cursor)));
                        if let Some(v) = self.vim.as_mut() {
                            v.one_shot_eol = eol;
                        }
                        if let Some(e) = self.editor() {
                            e.end_group();
                        }
                        return true;
                    }
                    _ => {}
                }
            }
            let Some(vim) = self.vim.as_mut() else { return false };
            if vim.insert_change && !vim.replaying {
                vim.recording.push(ev);
            }
            // Replace mode: a typed character takes the place of the one under the cursor.
            if vim.mode == Mode::Replace
                && let KeyCode::Char(ch) = ev.code
                && !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
                && let Some(e) = self.editor()
            {
                let at = e.cursor;
                let end = e.line_end(e.line_of(at));
                e.replace_range(at, if at < end { at + 1 } else { at }, &ch.to_string());
                e.set_cursor(at + 1);
                return true;
            }
            return false;
        }

        if cmd {
            return false;
        }
        if ctrl {
            // ⌃W then ⌃H, ⌃L, ⌃W ...: the same window commands.
            if vim.pending.ends_with(WINDOW)
                && let KeyCode::Char(k) = ev.code
            {
                vim.pending.clear();
                self.vim_window(k);
                return true;
            }
            match ev.code {
                KeyCode::Char('w') => {
                    vim.pending.push(WINDOW);
                    return true;
                }
                KeyCode::Char('r') => {
                    vim.pending.clear();
                    if let Some(e) = self.editor() {
                        e.redo();
                    }
                }
                KeyCode::Char('d') | KeyCode::Char('u') => {
                    vim.pending.clear();
                    self.vim_half_page(ev.code == KeyCode::Char('d'));
                }
                KeyCode::Char('[') | KeyCode::Char('c') => {
                    self.vim_escape();
                }
                KeyCode::Char('f') => {
                    // A page down, keeping two lines of the last page. (⌃b stays Show/Hide
                    // Explorer; ⌃u goes up.)
                    let lines = (self.layout.text.height as isize - 2).max(1);
                    vim.pending.clear();
                    if let Some(e) = self.editor() {
                        e.scroll_by(lines);
                        let target = e.vertical_target(lines);
                        e.set_cursor(target);
                    }
                    self.vim_settle();
                }
                KeyCode::Char('e') | KeyCode::Char('y') => {
                    // One line of scrolling; the cursor stays unless it would leave the screen.
                    vim.pending.clear();
                    let height = (self.layout.text.height as usize).max(1);
                    if let Some(e) = self.editor() {
                        let last = e.line_count().saturating_sub(1);
                        e.scroll_line = if ev.code == KeyCode::Char('e') { (e.scroll_line + 1).min(last) } else { e.scroll_line.saturating_sub(1) };
                        let line = e.line_of(e.cursor);
                        let bottom = e.scroll_line + height - 1;
                        if line < e.scroll_line {
                            e.go_to_line(e.scroll_line, 0);
                        } else if line > bottom {
                            e.go_to_line(bottom.min(last), 0);
                        }
                    }
                    self.vim_settle();
                    return true;
                }
                KeyCode::Char('a') | KeyCode::Char('x') => {
                    let n: i64 = vim.pending.parse().unwrap_or(1);
                    vim.pending.clear();
                    self.vim_increment(if ev.code == KeyCode::Char('a') { n } else { -n });
                }
                KeyCode::Char('o') => {
                    vim.pending.clear();
                    self.vim_jump(true);
                }
                KeyCode::Char('i') => {
                    vim.pending.clear();
                    self.vim_jump(false);
                }
                KeyCode::Char('v') => self.vim_block_toggle(),
                _ => return false,
            }
            self.follow_cursor = true;
            return true;
        }

        let c = match ev.code {
            // With the kitty keyboard protocol, Shift+k can arrive as k with Shift.
            KeyCode::Char(c) if mods.contains(KeyModifiers::SHIFT) && c.is_ascii_lowercase() => c.to_ascii_uppercase(),
            KeyCode::Char(c) => c,
            KeyCode::Esc => {
                self.vim_escape();
                return true;
            }
            // Tab and Shift+Tab: forward and back in the jump list, as ⌃i and ⌃o (Tab is ⌃i in
            // terminals without the kitty keyboard protocol). << outdents.
            KeyCode::Tab if mods.is_empty() => {
                self.vim_jump(false);
                return true;
            }
            KeyCode::BackTab => {
                self.vim_jump(true);
                return true;
            }
            KeyCode::Enter => '\r',
            KeyCode::Left => 'h',
            KeyCode::Right => 'l',
            KeyCode::Up => 'k',
            KeyCode::Down => 'j',
            KeyCode::Backspace => 'h',
            KeyCode::Delete => 'x',
            KeyCode::Home => '0',
            KeyCode::End => '$',
            _ => return false,
        };
        let vim = self.vim.as_mut().unwrap();
        // Macros (q, @) and marks (m, ', `) take a letter after them.
        if let Some((w, count)) = vim.wait.take() {
            self.vim_register(w, c, count);
            return true;
        }
        if c == '"' && vim.pending.chars().all(|d| d.is_ascii_digit()) {
            vim.wait = Some(('"', 1));
            return true;
        }
        if vim.mode == Mode::Normal && vim.pending.is_empty() && !vim.replaying && self.vim_multi(c) {
            return true;
        }
        let vim = self.vim.as_mut().unwrap();
        if !matches!(vim.mode, Mode::Visual | Mode::VisualLine | Mode::VisualBlock) {
            let digits = vim.pending.chars().all(|d| d.is_ascii_digit());
            if c == 'q' && vim.pending.is_empty() && vim.macro_rec.is_some() {
                self.stop_macro();
                return true;
            }
            if matches!(c, 'q' | 'm') && vim.pending.is_empty() || c == '@' && digits {
                let count = vim.pending.parse().unwrap_or(1);
                vim.pending.clear();
                vim.wait = Some((c, count));
                return true;
            }
        }
        if vim.pending.is_empty() && !vim.replaying {
            vim.recording.clear();
        }
        if !vim.replaying {
            vim.recording.push(ev);
        }
        vim.pending.push(c);
        let visual = matches!(vim.mode, Mode::Visual | Mode::VisualLine | Mode::VisualBlock);
        let parsed = if visual { parse_visual(&vim.pending) } else { parse(&vim.pending) };
        let command = match parsed {
            Parsed::Need => return true,
            Parsed::Bad => {
                vim.pending.clear();
                self.clipboard.register = None;
                return true;
            }
            Parsed::Done(command) => command,
        };
        vim.pending.clear();
        self.follow_cursor = true;
        if visual {
            // The selection's size is read before the change moves the text under it.
            let keys = self.vim.as_ref().and_then(|v| {
                let tail = visual_change_keys(command.kind)?;
                Some(visual_repeat_keys(self.current()?, v.mode, v.visual_anchor, v.vcursor, &tail))
            });
            self.vim_visual(command);
            let vim = self.vim.as_mut().unwrap();
            if let (Some(keys), false) = (keys, vim.replaying) {
                vim.recording = keys;
                if vim.mode == Mode::Insert {
                    vim.insert_change = true;
                } else {
                    vim.last_change = std::mem::take(&mut vim.recording);
                }
            }
        } else {
            // A g command after several cursors (vim_multi lets g wait): only gn, gj and gk
            // keep them.
            if !matches!(command.kind, Kind::G('n' | 'j' | 'k'))
                && self.current().is_some_and(|e| !e.extra.is_empty() || e.selection().is_some())
            {
                self.vim_single_cursor();
            }
            let change = is_change(command.kind);
            let enters_insert = self.vim_normal(command);
            let vim = self.vim.as_mut().unwrap();
            if !vim.replaying {
                if change && enters_insert {
                    vim.insert_change = true;
                } else if change {
                    vim.last_change = std::mem::take(&mut vim.recording);
                }
            }
            if change && !enters_insert {
                self.vim_note_change();
            }
        }
        // "a lasts for one command; in Visual mode until the operator ends it.
        if !self.vim.as_ref().is_some_and(|v| matches!(v.mode, Mode::Visual | Mode::VisualLine | Mode::VisualBlock)) {
            self.clipboard.register = None;
        }
        self.vim_settle();
        true
    }

    /// s: jump labels start, from `origin`, for an operator or to move.
    fn flash_start(&mut self, op: Option<char>, first: Option<char>, origin: usize) {
        if let Some(v) = self.vim.as_mut() {
            v.flash = Some(crate::flash::Flash::new(op, origin));
        }
        match first {
            Some(c) => self.flash_type(c),
            None => self.message = Some("Jump: type what to jump to, then its label".into()),
        }
    }

    /// The lines on screen, where jump labels look. Before the first draw (tests), 50 lines.
    fn flash_lines(&self) -> Vec<usize> {
        let height = match self.layout.text.height {
            0 => 50,
            h => h as usize,
        };
        self.current().map(|e| e.view_lines(height)).unwrap_or_default()
    }

    /// A character for the pattern: the matches and labels are found again.
    fn flash_type(&mut self, c: char) {
        let lines = self.flash_lines();
        let Some(e) = self.tabs.get(self.active) else { return };
        let Some(f) = self.vim.as_mut().and_then(|v| v.flash.as_mut()) else { return };
        f.pattern.push(c);
        f.update(e, &lines);
        self.message = Some(match f.matches.len() {
            0 => format!("Jump: {} (no match on screen)", f.pattern),
            n => format!("Jump: {} ({n} on screen)", f.pattern),
        });
    }

    /// A key while jump labels show: a label jumps, other letters search on, Backspace takes
    /// one back, Enter jumps to the nearest match, Esc stops.
    fn flash_key(&mut self, ev: KeyEvent) {
        let Some(f) = self.vim.as_mut().and_then(|v| v.flash.as_mut()) else { return };
        match ev.code {
            KeyCode::Esc => {
                if let Some(v) = self.vim.as_mut() {
                    v.flash = None;
                }
            }
            KeyCode::Enter => {
                let to = f.matches.first().map(|m| m.0);
                self.flash_jump(to);
            }
            KeyCode::Backspace => {
                f.pattern.pop();
                let pattern = std::mem::take(&mut f.pattern);
                for c in pattern.chars() {
                    self.flash_type(c);
                }
            }
            KeyCode::Char(c) if !ev.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) => match f.label_key(c) {
                Some(Some(at)) => self.flash_jump(Some(at)),
                Some(None) => {}
                None => self.flash_type(c),
            },
            _ => {}
        }
    }

    /// Ends the jump labels at `to`: the cursor goes there (Visual grows to it), or the
    /// operator acts from where the cursor was up to it. A jump is kept in the jump list.
    fn flash_jump(&mut self, to: Option<usize>) {
        let Some(f) = self.vim.as_mut().and_then(|v| v.flash.take()) else { return };
        self.message = None;
        let Some(to) = to else { return };
        let mode = self.vim.as_ref().map_or(Mode::Normal, |v| v.mode);
        match f.op {
            Some(op) => {
                self.vim_operator(op, Target::Motion(Motion::Goto(to)), None, f.origin);
            }
            None if matches!(mode, Mode::Visual | Mode::VisualLine | Mode::VisualBlock) => {
                if let Some(v) = self.vim.as_mut() {
                    v.vcursor = to;
                }
                if let Some(e) = self.editor() {
                    e.cursor = to;
                    e.forget_column();
                }
                self.vim_sync();
            }
            None => {
                self.vim_push_jump(f.origin);
                if let Some(e) = self.editor() {
                    e.forget_column();
                    e.set_cursor(to);
                }
            }
        }
        self.follow_cursor = true;
        self.vim_settle();
    }

    /// ⌃R in Insert mode: the text of register `c` goes in.
    fn vim_insert_register(&mut self, c: char) {
        self.clipboard.register = c.is_ascii_alphanumeric().then_some(c);
        let (text, _) = self.clipboard.paste();
        self.clipboard.register = None;
        if let Some(e) = self.editor() {
            e.each(|e| e.insert_text(&text));
        }
    }

    /// ⌃W then `k`.
    pub(crate) fn vim_window(&mut self, k: char) {
        match k {
            'h' | '\u{8}' => self.run(Action::FocusLeft),
            'l' | '\u{c}' => self.run(Action::FocusRight),
            'w' | WINDOW => self.focus_cycle(),
            // Down to the panel under the editors, and back up.
            'j' | '\n' => {
                if self.test.is_some() && self.debug.is_none() {
                    self.focus = crate::app::Focus::TestResults;
                } else if self.quickfix.open {
                    self.focus = crate::app::Focus::Quickfix;
                }
            }
            'k' | '\u{b}' => {
                if matches!(self.focus, crate::app::Focus::TestResults | crate::app::Focus::Quickfix) {
                    self.focus = crate::app::Focus::Editor;
                }
            }
            // One split direction, so both split.
            'v' | 's' | '\u{16}' | '\u{13}' => self.run(Action::SplitEditor),
            'q' | 'c' | '\u{11}' => {
                self.sync_panes();
                if self.panes.len() > 1 {
                    self.close_split();
                } else {
                    self.run(Action::CloseEditor);
                }
            }
            'o' | '\u{f}' => self.close_other_splits(),
            'm' => self.run(Action::ToggleMaximize),
            _ => self.message = Some(format!("Ctrl+W {k} is not bound. Press ? for all keys")),
        }
    }

    /// Remembers where a change was made, for g; and g,.
    fn vim_note_change(&mut self) {
        let Some((path, pos)) = self.current().map(|e| (e.file.path.clone(), e.cursor)) else { return };
        let Some(v) = self.vim.as_mut() else { return };
        v.changes.retain(|c| !(c.0 == path && c.1 == pos));
        v.changes.push((path, pos));
        if v.changes.len() > 100 {
            v.changes.remove(0);
        }
        v.change_at = v.changes.len();
    }

    /// g; (`older`) and g,: to an earlier or later change in this file.
    fn vim_change_step(&mut self, older: bool, n: usize) {
        let Some(path) = self.current().map(|e| e.file.path.clone()) else { return };
        let Some(v) = self.vim.as_mut() else { return };
        let mut at = v.change_at;
        let mut moved = false;
        for _ in 0..n {
            let next = if older {
                (0..at.min(v.changes.len())).rev().find(|&i| v.changes[i].0 == path)
            } else {
                (at + 1..v.changes.len()).find(|&i| v.changes[i].0 == path)
            };
            match next {
                Some(i) => {
                    at = i;
                    moved = true;
                }
                None => break,
            }
        }
        if !moved {
            self.message = Some(if older { "At the oldest change" } else { "At the newest change" }.into());
            return;
        }
        v.change_at = at;
        let pos = v.changes[at].1;
        if let Some(e) = self.editor() {
            e.set_cursor(pos.min(e.len()));
        }
    }

    /// gf: opens the file named under the cursor, `path:line` or `path:line:col` too. It is
    /// looked for beside the current file, then in the project root.
    fn vim_goto_file(&mut self, pos: usize) {
        let Some((token, own)) = self.current().map(|e| {
            let line = e.line_of(pos);
            (token_at(&e.line_text(line), pos - e.line_start(line), is_path_break), e.file.path.clone())
        }) else {
            return;
        };
        let Some(token) = token else {
            self.message = Some("No file name under the cursor".into());
            return;
        };
        let (name, line, col) = split_location(&token);
        let name = name.strip_prefix("file://").unwrap_or(&name).to_string();
        let mut candidates = Vec::new();
        if std::path::Path::new(&name).is_absolute() {
            candidates.push(std::path::PathBuf::from(&name));
        } else {
            if let Some(dir) = own.as_ref().and_then(|p| p.parent()) {
                candidates.push(dir.join(&name));
            }
            candidates.push(self.root.join(&name));
        }
        let Some(found) = candidates.into_iter().find(|c| c.is_file()) else {
            self.message = Some(format!("Can't find {name}"));
            return;
        };
        self.vim_push_jump(pos);
        self.open(&found);
        if let Some(line) = line
            && let Some(e) = self.editor()
        {
            e.go_to_line(line.saturating_sub(1), col.unwrap_or(1).saturating_sub(1));
        }
    }

    /// gx: opens the URL under the cursor with the system opener.
    fn vim_open_url(&mut self, pos: usize) {
        let token = self.current().and_then(|e| {
            let line = e.line_of(pos);
            token_at(&e.line_text(line), pos - e.line_start(line), is_url_break)
        });
        let Some(url) = token.map(|t| t.trim_end_matches(['.', ',', ';', ':', '!', '?']).to_string()).filter(|t| t.contains("://")) else {
            self.message = Some("No URL under the cursor".into());
            return;
        };
        // Tests must not launch a browser.
        if !cfg!(test) {
            let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
            let started = std::process::Command::new(opener)
                .arg(&url)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            if let Err(e) = started {
                self.message = Some(format!("Can't run {opener}: {e}"));
                return;
            }
        }
        self.message = Some(format!("Opening {url}"));
    }

    /// ]] and [[: the start of the next or previous function or type (its definition line),
    /// `n` times. The language server is not asked: this reads the file's own outline.
    fn vim_section(&mut self, forward: bool, n: usize, pos: usize) {
        let Some(e) = self.editor() else { return };
        let here = e.line_of(pos);
        let symbols = e.file.symbols();
        let mut lines: Vec<usize> = symbols
            .iter()
            .filter(|s| !matches!(s.kind.as_str(), "constant" | "variable" | "field" | "property" | "macro" | "const"))
            .map(|s| e.line_of(e.file.text.byte_to_char(s.byte)))
            .collect();
        lines.dedup();
        let mut line = here;
        for _ in 0..n {
            let next = if forward { lines.iter().copied().find(|&l| l > line) } else { lines.iter().rev().copied().find(|&l| l < line) };
            match next {
                Some(l) => line = l,
                None => {
                    line = if forward { e.line_count().saturating_sub(1) } else { 0 };
                    break;
                }
            }
        }
        let target = first_non_blank(e, line);
        e.set_cursor(target);
        self.vim_push_jump(pos);
    }

    /// Back to Normal mode before another file is shown: Insert's typing ends as one undo
    /// step in the file it was typed in.
    pub fn vim_reset(&mut self) {
        let Some(vim) = self.vim.as_mut() else { return };
        if vim.mode == Mode::Normal {
            return;
        }
        if vim.mode.typing() {
            vim.recording.clear();
            vim.insert_change = false;
            if let Some(e) = self.editor() {
                e.end_group();
            }
        }
        self.vim_escape();
    }

    /// Normal mode with several cursors (⌘D, add cursor above or below, Esc after a
    /// multi-cursor insert) or a ⌘D selection: the key acts at every cursor. Insert keys
    /// (i a I A), change (c s), delete (d x), copy (y), paste (p P) and moves (h j k l w b
    /// 0 ^ $). Any other key first goes back to one cursor and runs as usual. Returns
    /// whether the key was handled here.
    fn vim_multi(&mut self, c: char) -> bool {
        let Some(e) = self.current() else { return false };
        let selections = e.selection().is_some() || e.extra.iter().any(|x| x.anchor.is_some_and(|a| a != x.cursor));
        if e.extra.is_empty() && !selections {
            return false;
        }
        let insert = |app: &mut App| {
            if let Some(v) = app.vim.as_mut() {
                v.mode = Mode::Insert;
                v.insert_change = false;
                v.recording.clear();
            }
        };
        match c {
            'i' | 'a' | 'I' | 'A' => {
                let Some(e) = self.editor() else { return false };
                e.begin_group();
                e.each(|e| {
                    let line = e.line_of(e.cursor);
                    let to = match (c, e.selection()) {
                        ('i', Some((a, _))) => a,
                        ('a', Some((_, b))) => b,
                        ('a', None) => (e.cursor + 1).min(e.line_end(line)),
                        ('I', _) => first_non_blank(e, line),
                        ('A', _) => e.line_end(line),
                        _ => e.cursor,
                    };
                    e.anchor = None;
                    e.set_cursor(to);
                });
                insert(self);
            }
            'c' | 's' if selections || c == 's' => {
                let Some(e) = self.editor() else { return false };
                let (text, _) = e.copy_text();
                e.begin_group();
                e.each(|e| match e.selection() {
                    Some((a, b)) => e.replace_range(a, b, ""),
                    None if e.cursor < e.line_end(e.line_of(e.cursor)) => e.replace_range(e.cursor, e.cursor + 1, ""),
                    None => {}
                });
                if selections {
                    self.clipboard.copy(text, false);
                }
                insert(self);
            }
            'd' | 'x' => {
                let Some(e) = self.editor() else { return false };
                let (text, _) = e.copy_text();
                e.each(|e| match e.selection() {
                    Some((a, b)) => e.replace_range(a, b, ""),
                    None if e.cursor < e.line_end(e.line_of(e.cursor)) => e.replace_range(e.cursor, e.cursor + 1, ""),
                    None => {}
                });
                if selections {
                    self.clipboard.copy(text, false);
                }
                self.vim_multi_settle();
            }
            'y' if selections => {
                let Some(e) = self.editor() else { return false };
                let (text, _) = e.copy_text();
                // Each cursor goes to the start of what it copied, as vim's y does.
                e.each(|e| {
                    if let Some((a, _)) = e.selection() {
                        e.anchor = None;
                        e.set_cursor(a);
                    }
                });
                self.clipboard.copy(text, false);
                self.vim_multi_settle();
            }
            'p' | 'P' => {
                let (text, whole) = self.clipboard.paste();
                let Some(e) = self.editor() else { return false };
                let parts = e.parts_for_cursors(&text);
                e.each_indexed(|e, i| {
                    let part = parts.as_ref().map_or(text.as_str(), |p| p[i].as_str());
                    let line = e.line_of(e.cursor);
                    if let Some((a, b)) = e.selection() {
                        e.replace_range(a, b, part);
                        e.set_cursor(a + part.chars().count());
                    } else if whole {
                        let body = format!("{}\n", part.strip_suffix('\n').unwrap_or(part));
                        let at = if c == 'p' { if line + 1 < e.line_count() { e.line_start(line + 1) } else { e.len() } } else { e.line_start(line) };
                        // Below the last line there is no line break to put it after.
                        let body = if c == 'p' && at == e.len() && !e.file.text.to_string().ends_with('\n') { format!("\n{}", body.trim_end_matches('\n')) } else { body };
                        e.insert_at(at, &body);
                        e.set_cursor(at + usize::from(body.starts_with('\n')));
                    } else {
                        let at = if c == 'p' { (e.cursor + 1).min(e.line_end(line)) } else { e.cursor };
                        e.insert_at(at, part);
                        e.set_cursor(at + part.chars().count().saturating_sub(1));
                    }
                    e.anchor = None;
                });
                self.vim_multi_settle();
            }
            'h' | 'l' | 'j' | 'k' | 'w' | 'b' | '0' | '^' | '$' => {
                let Some(e) = self.editor() else { return false };
                e.each(|e| {
                    e.anchor = None;
                    let line = e.line_of(e.cursor);
                    match c {
                        'h' if e.cursor > e.line_start(line) => e.left(false),
                        'l' if e.cursor + 1 < e.line_end(line) => e.right(false),
                        'j' => e.down(false),
                        'k' => e.up(false),
                        'w' => e.word_right(false),
                        'b' => e.word_left(false),
                        '0' => e.set_cursor(e.line_start(line)),
                        '^' => e.set_cursor(first_non_blank(e, line)),
                        '$' => e.set_cursor(e.line_end(line).saturating_sub(1).max(e.line_start(line))),
                        _ => {}
                    }
                });
                self.vim_multi_settle();
            }
            // v on cursors stacked with gj or gk: one Visual Block over all of them, from the
            // cursor farthest from the main one to the main one, so moves grow it as usual and
            // y d c I A act on the block.
            'v' if !selections => {
                let Some(e) = self.current() else { return false };
                let main = e.cursor;
                let first = e.extra.iter().map(|c| c.cursor).fold(main, usize::min);
                let last = e.extra.iter().map(|c| c.cursor).fold(main, usize::max);
                let anchor = if main == first { last } else { first };
                if let Some(e) = self.editor() {
                    e.single_cursor();
                    e.anchor = None;
                    e.set_cursor(main);
                }
                self.vim_start_block(Some((anchor, main)));
            }
            // g and a count wait: gn, gj and gk (2gj too) add a cursor and keep the others.
            // Any other command after them goes back to one cursor when it runs.
            'g' | '1'..='9' => return false,
            _ => {
                // Back to one cursor, and the key runs as usual.
                self.vim_single_cursor();
                return false;
            }
        }
        self.follow_cursor = true;
        true
    }

    /// ⌃d and ⌃u, also zj and zk: half a page down or up, the cursor moving with the view
    /// (in Visual mode the selection grows with it).
    fn vim_half_page(&mut self, down: bool) {
        let Some(vim) = self.vim.as_ref() else { return };
        let visual = matches!(vim.mode, Mode::Visual | Mode::VisualLine | Mode::VisualBlock);
        let vcursor = vim.vcursor;
        let half = (self.layout.text.height as usize / 2).max(1) as isize;
        let lines = if down { half } else { -half };
        let mut moved = None;
        if let Some(e) = self.editor() {
            if visual {
                e.set_cursor(vcursor);
            }
            e.scroll_by(lines);
            let target = e.vertical_target(lines);
            e.set_cursor(target);
            moved = Some(target);
        }
        if visual
            && let (Some(t), Some(v)) = (moved, self.vim.as_mut())
        {
            v.vcursor = t;
        }
        self.vim_sync();
        self.vim_settle();
    }

    /// ⌃v: Visual Block from Normal or another Visual mode; again leaves it.
    fn vim_block_toggle(&mut self) {
        let Some(mode) = self.vim.as_ref().map(|v| v.mode) else { return };
        if mode == Mode::VisualBlock {
            self.vim_escape();
            return;
        }
        // From Normal the block starts at the cursor; from Visual it keeps the selection's ends.
        let pos = self.current().map_or(0, |e| e.cursor);
        self.vim_start_block((mode == Mode::Normal).then_some((pos, pos)));
    }

    /// Enters Visual Block, from `anchor` to `cursor` when given, else over the current
    /// Visual selection's ends.
    fn vim_start_block(&mut self, ends: Option<(usize, usize)>) {
        if let Some(v) = self.vim.as_mut() {
            if let Some((anchor, cursor)) = ends {
                v.visual_anchor = anchor;
                v.vcursor = cursor;
            }
            v.pending.clear();
            v.mode = Mode::VisualBlock;
            v.block_eol = false;
        }
        self.vim_sync();
    }

    /// Back to one cursor, as any key but the multi-cursor ones does first.
    fn vim_single_cursor(&mut self) {
        if let Some(e) = self.editor() {
            e.single_cursor();
            e.anchor = None;
        }
        self.vim_settle();
    }

    /// Every cursor on a character, as Normal mode keeps them: none past a line's end.
    fn vim_multi_settle(&mut self) {
        let Some(e) = self.editor() else { return };
        e.each(|e| {
            let line = e.line_of(e.cursor);
            let (start, end) = (e.line_start(line), e.line_end(line));
            if e.cursor >= end && end > start {
                e.set_cursor(end - 1);
            }
        });
        e.display_cursor = None;
    }

    /// A mouse drag in vim mode: the dragged text becomes the Visual selection (Visual
    /// Block with `block`, from Alt+drag), so y, d, c and the rest work on it. While typing
    /// (Insert mode) the drag stays a plain selection.
    pub(crate) fn vim_mouse_select(&mut self, anchor: usize, cursor: usize, block: bool) {
        let Some(v) = self.vim.as_mut() else { return };
        if v.mode.typing() || anchor == cursor {
            return;
        }
        // The Editor's selection ends before its cursor; vim's includes the character under it.
        let (from, to) = if cursor > anchor { (anchor, cursor - 1) } else { (anchor - 1, cursor) };
        v.visual_anchor = from;
        v.vcursor = to;
        v.pending.clear();
        v.block_eol = false;
        v.mode = if block { Mode::VisualBlock } else { Mode::Visual };
        self.vim_sync();
    }

    pub(crate) fn vim_escape(&mut self) {
        let Some(vim) = self.vim.as_mut() else { return };
        vim.pending.clear();
        vim.mode = Mode::Normal;
        if let Some(e) = self.editor() {
            e.anchor = None;
            e.display_cursor = None;
            e.single_cursor();
        }
        self.vim_settle();
    }

    /// Keeps the Normal mode cursor on a character, never past the end of the line.
    fn vim_settle(&mut self) {
        let Some(mode) = self.vim.as_ref().map(|v| v.mode) else { return };
        let Some(e) = self.editor() else { return };
        if mode == Mode::Normal {
            e.display_cursor = None;
            let line = e.line_of(e.cursor);
            let (start, end) = (e.line_start(line), e.line_end(line));
            if e.cursor >= end && end > start {
                e.set_cursor(end - 1);
            }
        }
    }

    /// Where a motion lands from `pos`, whether it covers whole lines, and whether the
    /// character it lands on is included.
    fn vim_motion(&mut self, pos: usize, motion: Motion, count: Option<usize>) -> Option<(usize, bool, bool)> {
        let n = count.unwrap_or(1);
        let last_find = self.vim.as_ref().and_then(|v| v.last_find);
        let height = (self.layout.text.height as usize).max(1);
        let e = self.tabs.get_mut(self.active)?;
        let line = e.line_of(pos);
        Some(match motion {
            Motion::Left => (pos.saturating_sub(n).max(e.line_start(line)), false, false),
            Motion::Right => (( pos + n).min(e.line_end(line)), false, false),
            Motion::Down | Motion::Up => {
                let saved = e.cursor;
                e.cursor = pos;
                let lines = if motion == Motion::Down {
                    n.min(last_line(e).saturating_sub(line)) as isize
                } else {
                    -(n.min(line) as isize)
                };
                let target = e.vertical_target(lines);
                e.cursor = saved;
                (target, true, false)
            }
            Motion::Word(big) => {
                let mut p = pos;
                for _ in 0..n {
                    p = word_forward(e, p, big);
                }
                (p, false, false)
            }
            Motion::Back(big) => {
                let mut p = pos;
                for _ in 0..n {
                    p = word_back(e, p, big);
                }
                (p, false, false)
            }
            Motion::End(big) => {
                let mut p = pos;
                for _ in 0..n {
                    p = word_end(e, p, big);
                }
                (p, false, true)
            }
            Motion::LineStart => (e.line_start(line), false, false),
            Motion::FirstNonBlank => (first_non_blank(e, line), false, false),
            Motion::LineEnd => (e.line_end((line + n - 1).min(last_line(e).max(line))), false, false),
            Motion::Top => {
                let l = count.map_or(0, |c| c - 1).min(last_line(e));
                (first_non_blank(e, l), true, false)
            }
            Motion::Bottom => {
                let l = count.map_or(last_line(e), |c| c - 1).min(last_line(e));
                (first_non_blank(e, l), true, false)
            }
            Motion::ParaForward | Motion::ParaBack => {
                let mut p = pos;
                for _ in 0..n {
                    p = paragraph(e, p, motion == Motion::ParaForward);
                }
                (p, false, false)
            }
            Motion::Match => (matching(e, pos)?, false, true),
            Motion::EndBack(big) => {
                let ch = |p: usize| e.file.text.char(p);
                let mut p = pos;
                let c0 = if p < e.len() { class(ch(p), big) } else { 0 };
                // Leave the word the cursor is in, then the blanks before it.
                while p > 0 && c0 != 0 && class(ch(p), big) == c0 {
                    p -= 1;
                }
                while p > 0 && ch(p).is_whitespace() {
                    p -= 1;
                }
                for _ in 1..n {
                    let c = class(ch(p), big);
                    while p > 0 && class(ch(p), big) == c {
                        p -= 1;
                    }
                    while p > 0 && ch(p).is_whitespace() {
                        p -= 1;
                    }
                }
                (p, false, true)
            }
            Motion::LastNonBlank => {
                let l = (line + n - 1).min(last_line(e));
                let (start, end) = (e.line_start(l), e.line_end(l));
                let text = e.line_text(l);
                let blanks = text.chars().rev().take_while(|c| c.is_whitespace()).count();
                ((end - blanks).saturating_sub(1).max(start), false, true)
            }
            Motion::Underscore => {
                let l = (line + n - 1).min(last_line(e));
                (first_non_blank(e, l), true, false)
            }
            Motion::LineUp => (first_non_blank(e, line.saturating_sub(n)), true, false),
            Motion::Goto(at) => (at.min(e.len()), false, false),
            Motion::Column => {
                let (start, end) = (e.line_start(line), e.line_end(line));
                ((start + n - 1).min(end.saturating_sub(1).max(start)), false, false)
            }
            Motion::Screen(which) => {
                // The lines on screen, folded ones skipped.
                let last = last_line(e);
                let mut shown = Vec::with_capacity(height);
                let mut l = e.scroll_line.min(last);
                while shown.len() < height && l <= last {
                    if !e.is_hidden(l) {
                        shown.push(l);
                    }
                    l += 1;
                }
                let k = shown.len().max(1);
                let i = match which {
                    // A count counts from the top (H) or the bottom (L).
                    'H' => (n - 1).min(k - 1),
                    'L' => k - 1 - (n - 1).min(k - 1),
                    _ => (k - 1) / 2,
                };
                (first_non_blank(e, shown.get(i).copied().unwrap_or(line)), true, false)
            }
            Motion::Mark(kind, '`' | '\'') => {
                let path = e.file.path.clone();
                let back = self.vim.as_ref().and_then(|v| v.jumps.iter().rev().find(|j| j.0 == path && j.1 != pos).map(|j| j.1));
                let e = self.tabs.get_mut(self.active)?;
                let Some(at) = back else {
                    self.message = Some("No jump to go back to yet".into());
                    return None;
                };
                let at = at.min(e.len());
                if kind == '`' { (at, false, false) } else { (first_non_blank(e, e.line_of(at)), true, false) }
            }
            Motion::Mark(kind, reg) => {
                let Some(&at) = e.marks.get(&reg) else {
                    self.message = Some(format!("Mark {reg} is not set (set it with m{reg})"));
                    return None;
                };
                let at = at.min(e.len());
                if kind == '`' { (at, false, false) } else { (first_non_blank(e, e.line_of(at)), true, false) }
            }
            Motion::NextLine => {
                let l = (line + n).min(last_line(e).max(line));
                (first_non_blank(e, l), true, false)
            }
            Motion::Find(kind, target) => {
                let p = find_in_line(e, pos, kind, target, n)?;
                if let Some(v) = self.vim.as_mut() {
                    v.last_find = Some((kind, target));
                }
                (p, false, matches!(kind, 'f' | 't'))
            }
            Motion::RepeatFind(reverse) => {
                let (kind, target) = last_find?;
                let kind = if reverse {
                    match kind {
                        'f' => 'F',
                        'F' => 'f',
                        't' => 'T',
                        _ => 't',
                    }
                } else {
                    kind
                };
                let p = find_in_line(e, pos, kind, target, n)?;
                (p, false, matches!(kind, 'f' | 't'))
            }
        })
    }

    /// Runs a Normal mode command. Returns whether it went into Insert mode.
    fn vim_normal(&mut self, command: Command) -> bool {
        let count = command.count;
        let n = count.unwrap_or(1);
        let Some(pos) = self.current().map(|e| e.cursor) else { return false };
        match command.kind {
            Kind::Motion(m) => {
                let jump = matches!(
                    m,
                    Motion::Top | Motion::Bottom | Motion::Match | Motion::ParaForward | Motion::ParaBack | Motion::Screen(_) | Motion::Mark(..)
                );
                let moved = self.vim_motion(pos, m, count);
                if jump && moved.is_some_and(|(t, _, _)| t != pos) {
                    self.vim_push_jump(pos);
                }
                if let Some((target, _, _)) = moved
                    && let Some(e) = self.editor()
                {
                    let vertical = matches!(m, Motion::Down | Motion::Up);
                    if !vertical {
                        e.forget_column();
                    }
                    e.set_cursor(target);
                    e.anchor = None;
                }
                false
            }
            Kind::Operator(op, target) => self.vim_operator(op, target, count, pos),
            Kind::Replace(r) => {
                let Some(e) = self.editor() else { return false };
                let end = e.line_end(e.line_of(pos));
                if pos + n <= end {
                    let text: String = std::iter::repeat_n(r, n).collect();
                    e.replace_range(pos, pos + n, &text);
                    e.set_cursor(pos + n - 1);
                }
                false
            }
            Kind::Leader(k) => {
                match leader_action(k) {
                    Some(a) => self.run(a),
                    // Space 1 to Space 9: the pinned files.
                    None if matches!(k, '1'..='9') => self.open_pin(k as usize - '0' as usize),
                    None => self.message = Some(format!("Space {k} is not bound. Press ? for all keys")),
                }
                false
            }
            Kind::Bracket('Z', k) => {
                match k {
                    'Z' => {
                        self.ex_command("x");
                    }
                    'Q' => {
                        self.ex_command("q!");
                    }
                    _ => {}
                }
                false
            }
            Kind::Bracket(dir, 's') => {
                self.spell_jump(dir == ']', n);
                false
            }
            Kind::Bracket(dir, k) => {
                if k == 'x' && !self.jump_conflict(dir == ']') {
                    self.message = Some("No merge conflicts in this file".into());
                }
                // ]d [d: any diagnostic; ]e [e: errors only. A count steps that many.
                if matches!(k, 'd' | 'e') {
                    self.jump_diagnostic(dir == ']', n, k == 'e');
                }
                if k == 'c' {
                    self.jump_hunk(dir == ']', n.max(1));
                }
                // ]q [q: the next / previous quickfix entry.
                if k == 'q' {
                    self.quickfix_step(dir == ']', n.max(1));
                }
                // ]t [t: TODO comments (todo.rs).
                if k == 't' {
                    self.jump_todo(dir == ']', n.max(1));
                }
                if k == dir {
                    self.vim_section(dir == ']', n.max(1), pos);
                }
                false
            }
            Kind::G(k) => {
                match k {
                    'J' => {
                        // gJ: join without touching spaces.
                        if let Some(e) = self.editor() {
                            e.begin_group();
                            for _ in 0..n.max(1) {
                                let line = e.line_of(e.cursor);
                                if line + 1 >= e.line_count() {
                                    break;
                                }
                                let end = e.line_end(line);
                                e.replace_range(end, end + 1, "");
                                e.set_cursor(end);
                            }
                            e.end_group();
                        }
                    }
                    'v' => {
                        let len = self.current().map_or(0, |e| e.len());
                        match self.vim.as_mut().and_then(|v| v.last_visual.map(|l| (v, l))) {
                            Some((v, (mode, anchor, cursor))) => {
                                v.mode = mode;
                                v.visual_anchor = anchor.min(len.saturating_sub(1));
                                v.vcursor = cursor.min(len.saturating_sub(1));
                                self.vim_sync();
                            }
                            None => self.message = Some("No selection yet".into()),
                        }
                    }
                    'p' | 'P' => {
                        self.vim_paste(if k == 'p' { 'p' } else { 'P' }, n, pos, true);
                    }
                    't' => self.run(Action::NextTab),
                    'T' => self.run(Action::PreviousTab),
                    'd' => self.run(Action::GoToDefinition),
                    'r' => self.run(Action::FindReferences),
                    'i' => self.run(Action::GoToImplementation),
                    'y' => self.run(Action::GoToTypeDefinition),
                    'b' => self.run(Action::ToggleBlame),
                    'l' => self.run(Action::ShowLineDiagnostics),
                    'f' => self.vim_goto_file(pos),
                    'x' => self.vim_open_url(pos),
                    ';' | ',' => self.vim_change_step(k == ';', n.max(1)),
                    '-' | '+' => self.undo_time(k == '+', n.max(1)),
                    // Several cursors without ⌘ or Ctrl: gn adds the next match (⌘D), gj and
                    // gk a cursor below and above.
                    'n' | 'j' | 'k' => {
                        let action = match k {
                            'n' => Action::AddNextMatch,
                            'j' => Action::AddCursorBelow,
                            _ => Action::AddCursorAbove,
                        };
                        for _ in 0..n.max(1) {
                            self.run(action);
                        }
                    }
                    // A merge conflict: g1 yours, g2 theirs, g3 both, g0 the base, g⏎ the part
                    // the cursor is in (the ⌥ keys of conflict.rs).
                    '1' => self.run(Action::ConflictYours),
                    '2' => self.run(Action::ConflictTheirs),
                    '3' => self.run(Action::ConflictBoth),
                    '0' => self.run(Action::ConflictBase),
                    '\r' => {
                        let kept = self.resolve_conflict(None);
                        if !kept {
                            self.message = Some("The cursor is not in a merge conflict".into());
                        }
                    }
                    _ => {}
                }
                false
            }
            Kind::Window(k) => {
                self.vim_window(k);
                false
            }
            // Spell check: z= suggestions, zg a good word, zw a wrong one.
            Kind::Z('=') => {
                self.spell_suggest();
                false
            }
            Kind::Z(k @ ('g' | 'w')) => {
                self.spell_mark(k == 'g');
                false
            }
            // zj zk: half a page down and up, as ⌃d and ⌃u.
            Kind::Z(k @ ('j' | 'k')) => {
                for _ in 0..n.max(1) {
                    self.vim_half_page(k == 'j');
                }
                false
            }
            // Sideways by half the view, as in the Explorer: zh and zH left, zl and zL right.
            Kind::Z(k @ ('h' | 'H' | 'l' | 'L')) => {
                let (height, width) = (self.layout.text.height as usize, self.layout.text.width as usize);
                let half = (width / 2).max(1) as isize;
                if let Some(e) = self.editor() {
                    e.scroll_sideways(if matches!(k, 'h' | 'H') { -half } else { half }, height, width);
                }
                self.follow_cursor = false;
                false
            }
            Kind::Z(k) => {
                let height = self.layout.text.height as usize;
                if let Some(e) = self.editor() {
                    let line = e.line_of(e.cursor);
                    e.scroll_line = match k {
                        'z' => e.back(line, height / 2),
                        't' => line,
                        'b' => e.back(line, height.saturating_sub(1)),
                        _ => e.scroll_line,
                    };
                    // Folds: za toggle, zc close, zo open, zM all closed, zR all open.
                    match k {
                        'a' => e.toggle_fold(),
                        'c' => e.fold(),
                        'o' => e.unfold(),
                        'M' => e.fold_all(),
                        'R' => e.folds.clear(),
                        _ => {}
                    }
                }
                self.follow_cursor = matches!(k, 'a' | 'c' | 'o' | 'M' | 'R');
                false
            }
            Kind::Simple(c) => self.vim_simple(c, count, pos),
            Kind::Ys(target, ch) => self.vim_surround(target, ch, count, pos),
            Kind::Cs(old, new) => self.vim_surround_change(old, Some(new), pos),
            Kind::Ds(old) => self.vim_surround_change(old, None, pos),
            Kind::VisualS(_) => false,
            Kind::Flash(op, first) => {
                self.flash_start(op, first, pos);
                false
            }
        }
    }

    /// p and P (and gp, gP with `after`): put the register after or before the cursor, `n`
    /// times. The cursor ends on the last pasted character, or with `after` just past the
    /// pasted text (the start of the next line for whole lines).
    fn vim_paste(&mut self, c: char, n: usize, pos: usize, after: bool) -> bool {
        let (text, whole) = self.clipboard.paste();
        let Some(e) = self.editor() else { return false };
        let text = text.repeat(n);
        if whole {
            let line = e.line_of(pos);
            let mut body = text.clone();
            let at = if c == 'p' {
                if line + 1 < e.line_count() {
                    e.line_start(line + 1)
                } else {
                    // Last line without a line break: add one first.
                    body = format!("\n{}", text.trim_end_matches('\n'));
                    e.len()
                }
            } else {
                e.line_start(line)
            };
            e.insert_at(at, &body);
            let target_line = if c == 'p' { line + 1 } else { line };
            let target_line = if after { target_line + text.trim_end_matches('\n').matches('\n').count() + 1 } else { target_line };
            let p = if after { e.line_start(target_line.min(e.line_count() - 1)) } else { first_non_blank(e, target_line.min(e.line_count() - 1)) };
            e.set_cursor(p);
        } else {
            let line_end = e.line_end(e.line_of(pos));
            let at = if c == 'p' && pos < line_end { pos + 1 } else { pos };
            e.insert_at(at, &text);
            let end = at + text.chars().count();
            e.set_cursor(if after { end } else { end.saturating_sub(1).max(at) });
        }
        false
    }

    fn vim_simple(&mut self, c: char, count: Option<usize>, pos: usize) -> bool {
        let n = count.unwrap_or(1);
        let op = |app: &mut App, op: char, m: Motion| app.vim_operator(op, Target::Motion(m), count, pos);
        match c {
            'x' => op(self, 'd', Motion::Right),
            'X' => op(self, 'd', Motion::Left),
            'D' => op(self, 'd', Motion::LineEnd),
            'C' => op(self, 'c', Motion::LineEnd),
            's' => op(self, 'c', Motion::Right),
            'S' => self.vim_operator('c', Target::Line, count, pos),
            'Y' => self.vim_operator('y', Target::Line, count, pos),
            'p' | 'P' => self.vim_paste(c, n, pos, false),
            'R' => {
                if let Some(e) = self.editor() {
                    e.begin_group();
                }
                if let Some(v) = self.vim.as_mut() {
                    v.mode = Mode::Replace;
                }
                true
            }
            '&' => {
                match self.last_substitute.clone() {
                    Some(cmd) => {
                        self.substitute(&cmd);
                    }
                    None => self.message = Some("No :s to repeat yet".into()),
                }
                false
            }
            'J' => {
                let Some(e) = self.editor() else { return false };
                e.begin_group();
                for _ in 0..n.max(1) {
                    let line = e.line_of(e.cursor);
                    if line + 1 >= e.line_count() {
                        break;
                    }
                    let end = e.line_end(line);
                    let next = e.line_text(line + 1);
                    let trimmed = next.trim_start();
                    let skip = next.chars().count() - trimmed.chars().count();
                    let sep = if trimmed.is_empty() || trimmed.starts_with(')') || end == e.line_start(line) {
                        ""
                    } else {
                        " "
                    };
                    let next_start = e.line_start(line + 1);
                    e.replace_range(end, next_start + skip, sep);
                    e.set_cursor(end);
                }
                e.end_group();
                false
            }
            'u' => {
                if let Some(e) = self.editor() {
                    for _ in 0..n {
                        e.undo();
                    }
                    e.anchor = None;
                }
                false
            }
            // U: redo, as ⌃R, so no key needs Ctrl.
            'U' => {
                if let Some(e) = self.editor() {
                    for _ in 0..n {
                        e.redo();
                    }
                    e.anchor = None;
                }
                false
            }
            '~' => {
                let Some(e) = self.editor() else { return false };
                let end = e.line_end(e.line_of(pos)).min(pos + n);
                if end > pos {
                    let text: String = e
                        .file
                        .text
                        .slice(pos..end)
                        .chars()
                        .map(|ch| {
                            if ch.is_uppercase() {
                                ch.to_lowercase().next().unwrap_or(ch)
                            } else {
                                ch.to_uppercase().next().unwrap_or(ch)
                            }
                        })
                        .collect();
                    e.replace_range(pos, end, &text);
                    e.set_cursor(end);
                }
                false
            }
            'i' | 'a' | 'I' | 'A' | 'o' | 'O' => {
                let Some(e) = self.editor() else { return false };
                e.begin_group();
                let line = e.line_of(pos);
                match c {
                    'a' => {
                        if pos < e.line_end(line) {
                            e.set_cursor(pos + 1);
                        }
                    }
                    'I' => {
                        let p = first_non_blank(e, line);
                        e.set_cursor(p);
                    }
                    'A' => {
                        let p = e.line_end(line);
                        e.set_cursor(p);
                    }
                    'o' => {
                        let p = e.line_end(line);
                        e.set_cursor(p);
                        e.newline();
                    }
                    'O' => {
                        let indent: String =
                            e.line_text(line).chars().take_while(|ch| *ch == ' ' || *ch == '\t').collect();
                        let start = e.line_start(line);
                        e.insert_at(start, &format!("{indent}\n"));
                        e.set_cursor(start + indent.chars().count());
                    }
                    _ => {}
                }
                e.anchor = None;
                if let Some(v) = self.vim.as_mut() {
                    v.mode = Mode::Insert;
                }
                true
            }
            'v' | 'V' => {
                if let Some(v) = self.vim.as_mut() {
                    v.mode = if c == 'v' { Mode::Visual } else { Mode::VisualLine };
                    v.visual_anchor = pos;
                    v.vcursor = pos;
                }
                self.vim_sync();
                false
            }
            'n' => {
                self.vim_push_jump(pos);
                self.run(Action::FindNext);
                self.vim_collapse_to_start();
                false
            }
            'N' => {
                self.vim_push_jump(pos);
                self.run(Action::FindPrevious);
                self.vim_collapse_to_start();
                false
            }
            '*' | '#' => {
                self.vim_push_jump(pos);
                let word = self.current().and_then(|e| {
                    let (a, b, _) = object(e, pos, true, 'w')?;
                    Some(e.file.text.slice(a..b).to_string())
                });
                if let Some(word) = word.filter(|w| w.chars().any(|ch| ch.is_alphanumeric() || ch == '_')) {
                    self.find_query = word;
                    self.run(if c == '*' { Action::FindNext } else { Action::FindPrevious });
                    self.vim_collapse_to_start();
                }
                false
            }
            '.' => {
                let events = self.vim.as_ref().map(|v| v.last_change.clone()).unwrap_or_default();
                if let Some(v) = self.vim.as_mut() {
                    v.replaying = true;
                }
                for ev in events {
                    if self.vim_key(ev) {
                        continue;
                    }
                    // Keys vim passed on are Insert mode typing: give them to the editor.
                    if self.vim.as_ref().is_some_and(|v| v.mode == Mode::Insert)
                        && let KeyCode::Char(ch) = ev.code
                        && !ev.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
                        && let Some(e) = self.editor()
                    {
                        e.insert_char(ch);
                    } else if self.vim.as_ref().is_some_and(|v| v.mode == Mode::Insert) && ev.code == KeyCode::Enter
                    {
                        if let Some(e) = self.editor() {
                            e.newline();
                        }
                    } else if self.vim.as_ref().is_some_and(|v| v.mode == Mode::Insert)
                        && ev.code == KeyCode::Backspace
                        && let Some(e) = self.editor()
                    {
                        e.backspace();
                    }
                }
                if let Some(v) = self.vim.as_mut() {
                    v.replaying = false;
                }
                false
            }
            ':' => {
                self.run(Action::GoToLine);
                false
            }
            '/' => {
                self.run(Action::Find);
                false
            }
            '?' => {
                self.run(Action::ShowShortcuts);
                false
            }
            'K' => {
                self.run(Action::Hover);
                false
            }
            _ => false,
        }
    }

    /// After n, N, * and #: the cursor sits on the start of the match, as in vim.
    pub fn vim_collapse_to_start(&mut self) {
        if let Some(e) = self.editor()
            && let Some((a, _)) = e.selection()
        {
            e.anchor = None;
            e.set_cursor(a);
        }
    }

    /// The range an operator works on for a motion, a line or a text object: start, end,
    /// whether it covers whole lines, and whether the motion included its last character.
    fn vim_range(&mut self, op: char, target: Target, count: Option<usize>, pos: usize) -> Option<(usize, usize, bool, bool)> {
        let n = count.unwrap_or(1);
        match target {
            Target::Line => {
                let e = self.current()?;
                let line = e.line_of(pos);
                let last = (line + n - 1).min(last_line(e).max(line));
                Some((e.line_start(line), e.line_start(last), true, false))
            }
            // Functions, classes and arguments come from the syntax tree.
            Target::Object(inner, ch @ ('f' | 'c' | 'a')) => {
                let e = self.editor()?;
                crate::textobj::find(e, pos, inner, ch, n).map(|(a, b)| (a, b, false, false))
            }
            Target::Object(inner, ch) => {
                let e = self.current()?;
                object(e, pos, inner, ch).map(|(a, b, lines)| (a, b, lines, false))
            }
            Target::Motion(m) => {
                // cw changes to the end of the word, like ce.
                let m = match (op, m) {
                    ('c', Motion::Word(big)) if self.current().and_then(|e| e.char_at(pos)).is_some_and(|c| !c.is_whitespace()) => {
                        Motion::End(big)
                    }
                    _ => m,
                };
                let (target_pos, linewise, inclusive) = self.vim_motion(pos, m, count)?;
                let e = self.current()?;
                let (mut a, mut b) = (pos.min(target_pos), pos.max(target_pos));
                if inclusive {
                    b = (b + 1).min(e.len());
                }
                // dw on the last word of a line stops at the line end.
                if let Motion::Word(_) = m
                    && e.line_of(b) > e.line_of(a)
                    && !linewise
                {
                    b = b.min(e.line_end(e.line_of(a))).max(a);
                }
                if linewise {
                    a = e.line_start(e.line_of(a));
                }
                Some((a, b, linewise, inclusive))
            }
        }
    }

    /// Applies an operator (d c y > < and g for comments) to a motion, a line or a text
    /// object. Returns whether it went into Insert mode.
    fn vim_operator(&mut self, op: char, target: Target, count: Option<usize>, pos: usize) -> bool {
        let range = self.vim_range(op, target, count, pos);
        let Some((start, end, linewise, _)) = range else { return false };
        let Some(e) = self.tabs.get_mut(self.active) else { return false };

        // Whole lines: from the first line's start to the line after the last.
        let (start, end) = if linewise {
            let last = e.line_of(end);
            let end = if last + 1 < e.line_count() { e.line_start(last + 1) } else { e.len() };
            (start, end)
        } else {
            (start, end)
        };
        let text = e.file.text.slice(start..end).to_string();
        match op {
            'T' | 'L' | 'R' => {
                let changed: String = text
                    .chars()
                    .map(|ch| match op {
                        'L' => ch.to_lowercase().next().unwrap_or(ch),
                        'R' => ch.to_uppercase().next().unwrap_or(ch),
                        _ if ch.is_uppercase() => ch.to_lowercase().next().unwrap_or(ch),
                        _ => ch.to_uppercase().next().unwrap_or(ch),
                    })
                    .collect();
                e.replace_range(start, end, &changed);
                let at = if linewise { first_non_blank(e, e.line_of(start)) } else { start };
                e.set_cursor(at);
                false
            }
            'y' => {
                let text = if linewise && !text.ends_with('\n') { format!("{text}\n") } else { text };
                self.clipboard.copy(text, linewise);
                if !linewise && let Some(e) = self.editor() {
                    e.set_cursor(start);
                }
                false
            }
            'd' => {
                let copied = if linewise && !text.ends_with('\n') { format!("{text}\n") } else { text };
                self.clipboard.copy(copied, linewise);
                let Some(e) = self.editor() else { return false };
                // Deleting the last lines also takes the line break before them.
                let (start, end) = if linewise && end == e.len() && start > 0 && !e.file.text.slice(start..end).to_string().ends_with('\n') {
                    (start - 1, end)
                } else {
                    (start, end)
                };
                e.delete_range(start, end);
                if linewise {
                    let line = e.line_of(start.min(e.len()));
                    let p = first_non_blank(e, line);
                    e.set_cursor(p);
                }
                false
            }
            'c' => {
                let copied = if linewise && !text.ends_with('\n') { format!("{text}\n") } else { text };
                self.clipboard.copy(copied, linewise);
                let Some(e) = self.editor() else { return false };
                e.begin_group();
                if linewise {
                    // cc keeps the first line's indentation and its line break.
                    let first = e.line_of(start);
                    let indent: String =
                        e.line_text(first).chars().take_while(|ch| *ch == ' ' || *ch == '\t').collect();
                    let content_end = e.line_end(e.line_of(end.saturating_sub(1).max(start)));
                    e.replace_range(start, content_end, &indent);
                    e.set_cursor(start + indent.chars().count());
                } else {
                    e.delete_range(start, end);
                }
                if let Some(v) = self.vim.as_mut() {
                    v.mode = Mode::Insert;
                }
                true
            }
            '>' | '<' | 'g' => {
                let first = e.line_of(start);
                let last = e.line_of(end.saturating_sub(1).max(start));
                e.select(e.line_start(first), e.line_end(last));
                match op {
                    '>' => e.shift_lines(first, last, true),
                    '<' => e.shift_lines(first, last, false),
                    _ => {
                        if !e.toggle_comment() {
                            self.message = Some("This file type has no line comments".into());
                        }
                    }
                }
                if let Some(e) = self.editor() {
                    e.anchor = None;
                    let p = first_non_blank(e, first);
                    e.set_cursor(p);
                }
                false
            }
            _ => false,
        }
    }

    /// ys{target}{char}: puts the surrounding around the target. `yss` is the line without
    /// its indent. Whole lines (ysip, ysj) get the delimiters on lines of their own.
    fn vim_surround(&mut self, target: Target, ch: char, count: Option<usize>, pos: usize) -> bool {
        let Some((open, close)) = surround_pair(ch) else { return false };
        let range = match target {
            Target::Line => {
                let Some(e) = self.current() else { return false };
                let line = e.line_of(pos);
                Some((first_non_blank(e, line), e.line_end(line), false, false))
            }
            _ => self.vim_range('c', target, count, pos),
        };
        let Some((a, b, linewise, _)) = range else { return false };
        let Some(e) = self.editor() else { return false };
        if linewise {
            let first = e.line_of(a);
            let end = if b > a && e.line_start(e.line_of(b)) == b && e.line_of(b) > first { b - 1 } else { b };
            let last = e.line_of(end.max(a));
            let at = surround_lines(e, first, last, &open, &close);
            e.set_cursor(at);
        } else {
            e.begin_group();
            e.insert_at(b, &close);
            e.insert_at(a, &open);
            e.end_group();
            e.set_cursor(a);
        }
        false
    }

    /// cs{old}{new} and, with no new, ds{old}. An opening bracket as the old one also trims
    /// the space inside it.
    fn vim_surround_change(&mut self, old: char, new: Option<char>, pos: usize) -> bool {
        let wrap = match new {
            Some(n) => match surround_pair(n) {
                Some(pair) if n != 't' => Some(pair),
                _ => return false,
            },
            None => None,
        };
        let Some(e) = self.editor() else { return false };
        let Some((a, b, open_len, close_len)) = surround_span(e, pos, old) else { return false };
        let inner = e.file.text.slice(a + open_len..b - close_len).to_string();
        let inner = if matches!(old, '(' | '[' | '{') { inner.trim_matches([' ', '\t']).to_string() } else { inner };
        let text = match wrap {
            Some((open, close)) => format!("{open}{inner}{close}"),
            None => inner,
        };
        e.begin_group();
        e.replace_range(a, b, &text);
        e.end_group();
        e.set_cursor(a);
        false
    }

    /// Visual S{char}: surrounds the selection; whole lines (V) get lines of their own.
    fn vim_visual_surround(&mut self, ch: char) {
        let Some(mode) = self.vim.as_ref().map(|v| v.mode) else { return };
        let selection = self.current().and_then(|e| e.selection());
        let pair = surround_pair(ch);
        let (Some((open, close)), Some((a, b)), true) = (pair, selection, mode != Mode::VisualBlock) else {
            self.vim_escape();
            return;
        };
        if let Some(e) = self.editor() {
            e.anchor = None;
            e.display_cursor = None;
        }
        if let Some(v) = self.vim.as_mut() {
            v.mode = Mode::Normal;
        }
        if let Some(e) = self.editor() {
            if mode == Mode::VisualLine {
                let (first, last) = (e.line_of(a), e.line_of(b.saturating_sub(1).max(a)));
                let at = surround_lines(e, first, last, &open, &close);
                e.set_cursor(at);
            } else {
                e.begin_group();
                e.insert_at(b, &close);
                e.insert_at(a, &open);
                e.end_group();
                e.set_cursor(a);
            }
        }
        self.vim_settle();
    }

    // ---- Visual mode -----------------------------------------------------------------

    /// Shows the Visual selection in the Editor. Vim's selection includes the character
    /// under the cursor; the Editor's ends before its cursor, so the Editor's cursor sits
    /// one further and the drawn cursor stays on the character.
    fn vim_sync(&mut self) {
        let Some(v) = self.vim.as_mut() else { return };
        let (mode, anchor, cursor, eol) = (v.mode, v.visual_anchor, v.vcursor, v.block_eol);
        if matches!(mode, Mode::Visual | Mode::VisualLine | Mode::VisualBlock) {
            v.last_visual = Some((mode, anchor, cursor));
        }
        let Some(e) = self.editor() else { return };
        match mode {
            Mode::Visual => {
                e.extra.clear();
                let len = e.len();
                if cursor >= anchor {
                    e.anchor = Some(anchor);
                    e.cursor = (cursor + 1).min(len);
                } else {
                    e.anchor = Some((anchor + 1).min(len));
                    e.cursor = cursor;
                }
                e.display_cursor = Some(cursor);
            }
            Mode::VisualBlock => {
                let ranges = block_ranges(e, anchor, cursor, eol);
                let main_line = e.line_of(cursor) - e.line_of(anchor.min(cursor));
                e.extra.clear();
                for (i, &(a, b)) in ranges.iter().enumerate() {
                    if i == main_line {
                        e.anchor = Some(a);
                        e.cursor = b;
                    } else if b > a {
                        e.extra.push(crate::editor::Cursor::at(b, Some(a)));
                    }
                }
                e.display_cursor = Some(cursor);
            }
            Mode::VisualLine => {
                e.extra.clear();
                let (a, b) = (e.line_of(anchor.min(cursor)), e.line_of(anchor.max(cursor)));
                let end = if b + 1 < e.line_count() { e.line_start(b + 1) } else { e.len() };
                if cursor >= anchor {
                    e.anchor = Some(e.line_start(a));
                    e.cursor = end;
                } else {
                    e.anchor = Some(end);
                    e.cursor = e.line_start(a);
                }
                e.display_cursor = Some(cursor);
            }
            _ => {
                e.display_cursor = None;
            }
        }
    }

    fn vim_visual(&mut self, command: Command) {
        let Some(v) = self.vim.as_ref() else { return };
        let (mode, vcursor) = (v.mode, v.vcursor);
        match command.kind {
            Kind::Motion(m) => {
                if let Some((target, _, _)) = self.vim_motion(vcursor, m, command.count) {
                    if let Some(v) = self.vim.as_mut() {
                        v.vcursor = target;
                        // $ in a block reaches every line's end; up and down keep that.
                        v.block_eol = mode == Mode::VisualBlock && (m == Motion::LineEnd || (v.block_eol && matches!(m, Motion::Down | Motion::Up)));
                    }
                    if let Some(e) = self.editor() {
                        // Up and down keep their column; the Editor's cursor tracks the visual one.
                        e.cursor = target;
                        if !matches!(m, Motion::Down | Motion::Up) {
                            e.forget_column();
                        }
                    }
                }
                self.vim_sync();
            }
            Kind::Operator(op, Target::Object(inner, ch)) => {
                // In Visual mode, "iw" and friends select the object; d, c, y act on it.
                let _ = op;
                let anchor = self.vim.as_ref().map_or(vcursor, |v| v.visual_anchor);
                let found = if matches!(ch, 'f' | 'c' | 'a') {
                    // Again on a selection that already is the object: the one around it.
                    let selected = (anchor.min(vcursor), anchor.max(vcursor) + 1);
                    let e = self.editor();
                    e.and_then(|e| (1..=8).filter_map(|n| crate::textobj::find(e, vcursor, inner, ch, n)).find(|&r| r != selected))
                } else {
                    self.current().and_then(|e| object(e, vcursor, inner, ch)).map(|(a, b, _)| (a, b))
                };
                if let Some((a, b)) = found
                    && let Some(v) = self.vim.as_mut()
                {
                    v.visual_anchor = a;
                    v.vcursor = b.saturating_sub(1).max(a);
                }
                self.vim_sync();
            }
            Kind::Simple(c) => match c {
                'v' | 'V' => {
                    let wanted = if c == 'v' { Mode::Visual } else { Mode::VisualLine };
                    if wanted == mode {
                        self.vim_escape();
                    } else {
                        if let Some(v) = self.vim.as_mut() {
                            v.mode = wanted;
                        }
                        self.vim_sync();
                    }
                }
                'o' => {
                    if let Some(v) = self.vim.as_mut() {
                        std::mem::swap(&mut v.visual_anchor, &mut v.vcursor);
                    }
                    self.vim_sync();
                }
                'x' | 'd' | 'X' | 'D' => self.vim_visual_operator('d'),
                'c' | 's' | 'C' => self.vim_visual_operator('c'),
                'y' | 'Y' => self.vim_visual_operator('y'),
                '>' | '<' => self.vim_visual_operator(c),
                // gc, which parse_visual spells as #.
                '#' => self.vim_visual_operator('g'),
                'J' => {
                    self.vim_escape();
                    self.vim_simple('J', None, vcursor);
                }
                'p' | 'P' => {
                    let (text, _) = self.clipboard.paste();
                    if let Some(e) = self.editor()
                        && let Some((a, b)) = e.selection()
                    {
                        e.replace_range(a, b, &text);
                    }
                    self.vim_escape();
                }
                '~' | 'u' | 'U' => {
                    let Some(e) = self.editor() else { return };
                    let ranges = e.selections();
                    e.single_cursor();
                    e.begin_group();
                    for &(a, b) in ranges.iter().rev() {
                        let text: String = e
                            .file
                            .text
                            .slice(a..b)
                            .chars()
                            .map(|ch| match c {
                                'u' => ch.to_lowercase().next().unwrap_or(ch),
                                'U' => ch.to_uppercase().next().unwrap_or(ch),
                                _ if ch.is_uppercase() => ch.to_lowercase().next().unwrap_or(ch),
                                _ => ch.to_uppercase().next().unwrap_or(ch),
                            })
                            .collect();
                        e.replace_range(a, b, &text);
                    }
                    e.end_group();
                    if let Some(&(a, _)) = ranges.first() {
                        e.set_cursor(a);
                    }
                    self.vim_escape();
                }
                // As in vim, the prompt starts with the selection's range.
                ':' => {
                    self.vim_sync();
                    self.vim_escape();
                    self.open_ex_prompt(":'<,'>");
                }
                'I' | 'A' if mode == Mode::VisualBlock => self.vim_block_insert(c == 'A'),
                _ => {}
            },
            // The operator keys arrive here as an incomplete operator: d, c, y, >, < act on
            // the selection right away.
            Kind::Operator(op, _) => self.vim_visual_operator(op),
            // Space / comments the selected lines, like gc.
            Kind::Leader('/') => self.vim_visual_operator('g'),
            // Space a: the edits at the cursor, and Surround With for the selected lines, which
            // stay chosen after Visual mode ends.
            Kind::Leader('a') => {
                self.surround_range = self.current().and_then(|e| e.selection().map(|(a, b)| (a, b, e.file.revision())));
                self.vim_escape();
                self.code_actions();
            }
            // Space N annotates the selected lines for the agent.
            Kind::Leader('N') => {
                self.annotate_prompt();
                self.vim_escape();
            }
            Kind::VisualS(ch) => self.vim_visual_surround(ch),
            Kind::Flash(_, first) => self.flash_start(None, first, vcursor),
            Kind::Ys(..) | Kind::Cs(..) | Kind::Ds(_) => self.vim_escape(),
            // zj zk scroll and grow the selection, as ⌃d and ⌃u do.
            Kind::Z(k @ ('j' | 'k')) => self.vim_half_page(k == 'j'),
            Kind::Leader(_) | Kind::G(_) | Kind::Z(_) | Kind::Bracket(..) | Kind::Window(_) | Kind::Replace(_) => {
                self.vim_escape();
                self.vim_normal(command);
            }
        }
    }

    fn vim_visual_operator(&mut self, op: char) {
        let Some(mode) = self.vim.as_ref().map(|v| v.mode) else { return };
        if mode == Mode::VisualBlock {
            self.vim_block_operator(op);
            return;
        }
        let Some(e) = self.current() else { return };
        let Some((a, b)) = e.selection() else {
            self.vim_escape();
            return;
        };
        let linewise = mode == Mode::VisualLine;
        if let Some(e) = self.editor() {
            e.anchor = None;
            e.display_cursor = None;
        }
        if let Some(v) = self.vim.as_mut() {
            v.mode = Mode::Normal;
        }
        if linewise {
            // The selection already covers whole lines; work on them as lines.
            let Some(e) = self.current() else { return };
            let last_line = e.line_of(b.saturating_sub(1).max(a));
            let count = last_line - e.line_of(a) + 1;
            self.vim_operator(op, Target::Line, Some(count), a);
        } else {
            self.vim_range_operator(op, a, b);
        }
        self.vim_settle();
    }

    /// d, c, y, >, <, gc on a Visual Block: each line's columns. `c` leaves a cursor on
    /// every line in Insert mode, so what is typed goes in all of them.
    fn vim_block_operator(&mut self, op: char) {
        let Some((anchor, vcursor, eol)) = self.vim.as_ref().map(|v| (v.visual_anchor, v.vcursor, v.block_eol)) else { return };
        let Some(e) = self.editor() else { return };
        let ranges = block_ranges(e, anchor, vcursor, eol);
        let (first, last) = (e.line_of(anchor.min(vcursor)), e.line_of(anchor.max(vcursor)));
        let col = |e: &Editor, p: usize| p - e.line_start(e.line_of(p));
        let left = col(e, anchor).min(col(e, vcursor));
        e.single_cursor();
        e.anchor = None;
        e.display_cursor = None;
        if let Some(v) = self.vim.as_mut() {
            v.mode = Mode::Normal;
        }
        match op {
            'y' | 'd' | 'c' => {
                let Some(e) = self.tabs.get_mut(self.active) else { return };
                let text: Vec<String> = ranges.iter().map(|&(a, b)| e.file.text.slice(a..b).to_string()).collect();
                self.clipboard.copy(text.join("\n"), false);
                let Some(e) = self.editor() else { return };
                if op == 'y' {
                    e.set_cursor(ranges.first().map_or(e.cursor, |r| r.0));
                    self.vim_settle();
                    return;
                }
                e.begin_group();
                for &(a, b) in ranges.iter().rev() {
                    if b > a {
                        e.delete_range(a, b);
                    }
                }
                if op == 'd' {
                    e.end_group();
                    let at = e.line_start(first) + left.min(e.line_end(first) - e.line_start(first));
                    e.set_cursor(at);
                    self.vim_settle();
                    return;
                }
                block_cursors(e, first, last, left, false);
                if let Some(v) = self.vim.as_mut() {
                    v.mode = Mode::Insert;
                }
            }
            '>' | '<' | 'g' => {
                let Some(e) = self.current() else { return };
                let (a, b) = (e.line_start(first), e.line_end(last));
                self.vim_range_operator(op, a, b);
                self.vim_settle();
            }
            _ => {}
        }
    }

    /// I and A on a Visual Block: a cursor on every line at the block's left (or right)
    /// edge, in Insert mode.
    fn vim_block_insert(&mut self, append: bool) {
        let Some((anchor, vcursor, eol)) = self.vim.as_ref().map(|v| (v.visual_anchor, v.vcursor, v.block_eol)) else { return };
        let Some(e) = self.editor() else { return };
        let col = |e: &Editor, p: usize| p - e.line_start(e.line_of(p));
        let (first, last) = (e.line_of(anchor.min(vcursor)), e.line_of(anchor.max(vcursor)));
        let edge = if append { col(e, anchor).max(col(e, vcursor)) + 1 } else { col(e, anchor).min(col(e, vcursor)) };
        e.anchor = None;
        e.display_cursor = None;
        e.begin_group();
        if append && eol {
            // $A: at each line's own end, nothing padded.
            e.single_cursor();
            let ends: Vec<usize> = (first..=last).map(|l| e.line_end(l)).collect();
            e.set_cursor(ends[0]);
            for &end in &ends[1..] {
                e.extra.push(crate::editor::Cursor::at(end, None));
            }
        } else {
            block_cursors(e, first, last, edge, append);
        }
        if let Some(v) = self.vim.as_mut() {
            v.mode = Mode::Insert;
        }
    }

    /// An operator over a plain character range (Visual mode).
    fn vim_range_operator(&mut self, op: char, a: usize, b: usize) {
        let Some(e) = self.tabs.get_mut(self.active) else { return };
        let text = e.file.text.slice(a..b).to_string();
        match op {
            'y' => {
                self.clipboard.copy(text, false);
                if let Some(e) = self.editor() {
                    e.set_cursor(a);
                }
            }
            'd' => {
                self.clipboard.copy(text, false);
                if let Some(e) = self.editor() {
                    e.delete_range(a, b);
                }
            }
            'c' => {
                self.clipboard.copy(text, false);
                if let Some(e) = self.editor() {
                    e.begin_group();
                    e.delete_range(a, b);
                }
                if let Some(v) = self.vim.as_mut() {
                    v.mode = Mode::Insert;
                }
            }
            '>' | '<' | 'g' => {
                let (first, last) = (e.line_of(a), e.line_of(b.saturating_sub(1).max(a)));
                match op {
                    '>' => e.shift_lines(first, last, true),
                    '<' => e.shift_lines(first, last, false),
                    _ => {
                        e.select(a, b);
                        e.toggle_comment();
                    }
                }
                if let Some(e) = self.editor() {
                    e.anchor = None;
                    let p = first_non_blank(e, first);
                    e.set_cursor(p);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::config::Config;
    use crate::icons::Icons;
    use crate::keymap::Keymap;

    /// An App in vim mode on a file with `text`, the cursor at `cursor`.
    fn app(text: &str, cursor: usize) -> App {
        let dir = std::env::temp_dir().join(format!("codeos-vim-{}-{}", std::process::id(), rand_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.rs");
        std::fs::write(&path, text).unwrap();
        let config = Config { icons: Icons::None, vim: true, lsp: Default::default(), problems: Vec::new(), format_on_save: false, theme: "dark".into(), wrap: false, inlay_hints: true, transparent: false, relative_numbers: false, inline_diagnostics: true, highlight_references: true, semantic_highlighting: true, sticky_scroll: true, test_lens: true, spell: crate::spell::Scope::Markdown, persistent_undo: true, quality: Default::default(), markdown_viewer: Vec::new() };
        let mut app = App::new(dir, Some(path), Keymap::defaults(), Vec::new(), config);
        app.clipboard = crate::clipboard::Clipboard::memory();
        app.editor().unwrap().set_cursor(cursor);
        app
    }

    fn rand_id() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        N.fetch_add(1, Ordering::Relaxed)
    }

    fn keys(app: &mut App, keys: &str) {
        use ratatui::crossterm::event::{Event, KeyEventKind};
        let mut chars = keys.chars().peekable();
        while let Some(c) = chars.next() {
            // <esc> and <cr> spell the keys without a character.
            let rest: String = chars.clone().collect();
            let named = ["esc>", "cr>", "bs>", "up>", "down>", "c-"].iter().any(|n| rest.starts_with(n));
            let code = if c == '<' && named {
                let name: String = chars.by_ref().take_while(|c| *c != '>').collect();
                match name.as_str() {
                    "esc" => KeyCode::Esc,
                    "cr" => KeyCode::Enter,
                    "bs" => KeyCode::Backspace,
                    "up" => KeyCode::Up,
                    "down" => KeyCode::Down,
                    ctrl if ctrl.starts_with("c-") => {
                        let k = ctrl.chars().nth(2).unwrap();
                        app.handle(Event::Key(KeyEvent::new_with_kind(KeyCode::Char(k), KeyModifiers::CONTROL, KeyEventKind::Press)));
                        continue;
                    }
                    other => panic!("key <{other}>"),
                }
            } else {
                KeyCode::Char(c)
            };
            let mods = if c.is_ascii_uppercase() { KeyModifiers::SHIFT } else { KeyModifiers::NONE };
            app.handle(Event::Key(KeyEvent::new_with_kind(code, mods, KeyEventKind::Press)));
        }
    }

    fn text(app: &App) -> String {
        app.current().unwrap().file.text.to_string()
    }

    fn cursor(app: &App) -> usize {
        app.current().unwrap().cursor
    }

    #[test]
    fn motions() {
        let mut a = app("fn main() {\n    let x = 1;\n}\n", 0);
        keys(&mut a, "w");
        assert_eq!(cursor(&a), 3);
        keys(&mut a, "$");
        assert_eq!(cursor(&a), 10);
        keys(&mut a, "j^");
        assert_eq!(cursor(&a), 16);
        keys(&mut a, "G");
        assert_eq!(cursor(&a), 27);
        keys(&mut a, "gg");
        assert_eq!(cursor(&a), 0);
        keys(&mut a, "f(");
        assert_eq!(cursor(&a), 7);
        keys(&mut a, "%");
        assert_eq!(cursor(&a), 8);
    }

    #[test]
    fn delete_change_and_dot() {
        let mut a = app("one two three\n", 0);
        keys(&mut a, "dw");
        assert_eq!(text(&a), "two three\n");
        keys(&mut a, ".");
        assert_eq!(text(&a), "three\n");
        keys(&mut a, "cwfour<esc>");
        assert_eq!(text(&a), "four\n");
        keys(&mut a, "u");
        assert_eq!(text(&a), "three\n");
        keys(&mut a, "u");
        assert_eq!(text(&a), "two three\n");
    }

    #[test]
    fn lines_and_paste() {
        let mut a = app("a\nb\nc\n", 0);
        keys(&mut a, "ddp");
        assert_eq!(text(&a), "b\na\nc\n");
        keys(&mut a, "yyP");
        assert_eq!(text(&a), "b\na\na\nc\n");
        keys(&mut a, "2dd");
        assert_eq!(text(&a), "b\nc\n");
        keys(&mut a, "Gdd");
        assert_eq!(text(&a), "b\n");
    }

    #[test]
    fn insert_is_one_undo_step() {
        let mut a = app("x\n", 0);
        keys(&mut a, "Ahello world<esc>");
        assert_eq!(text(&a), "xhello world\n");
        assert_eq!(cursor(&a), 11);
        keys(&mut a, "u");
        assert_eq!(text(&a), "x\n");
        keys(&mut a, "oy<esc>");
        assert_eq!(text(&a), "x\ny\n");
        keys(&mut a, ".");
        assert_eq!(text(&a), "x\ny\ny\n");
    }

    #[test]
    fn text_objects() {
        let mut a = app("call(\"hi there\", x)\n", 7);
        keys(&mut a, "ci\"yo<esc>");
        assert_eq!(text(&a), "call(\"yo\", x)\n");
        keys(&mut a, "di(");
        assert_eq!(text(&a), "call()\n");
    }

    #[test]
    fn syntax_text_objects_with_operators_counts_and_visual() {
        let src = "struct S;\nimpl S {\n    fn go(&self, a: u8, b: u8) {\n        let f = |x| x;\n    }\n}\n";
        let at = |s: &str| src.find(s).unwrap();
        let mut a = app(src, at("x;"));
        keys(&mut a, "daf");
        assert_eq!(text(&a), src.replace("|x| x", ""));
        let mut a = app(src, at("x;"));
        keys(&mut a, "d2af");
        assert_eq!(text(&a), "struct S;\nimpl S {\n    \n}\n");
        let mut a = app(src, at("a: u8"));
        keys(&mut a, "daa");
        assert_eq!(text(&a), src.replace("a: u8, ", ""));
        // The cursor is on the next argument now.
        keys(&mut a, "cianew: i8<esc>");
        assert_eq!(text(&a), src.replace("a: u8, b: u8", "new: i8"));
        let mut a = app(src, at("let"));
        keys(&mut a, "yic");
        assert_eq!(a.clipboard.paste().0, "    fn go(&self, a: u8, b: u8) {\n        let f = |x| x;\n    }\n");
        // Visual: af selects the function, af again the one around it.
        let mut a = app(src, at("x;"));
        keys(&mut a, "vaf");
        assert_eq!(a.current().unwrap().selected_text().unwrap(), "|x| x");
        keys(&mut a, "afd");
        assert_eq!(text(&a), "struct S;\nimpl S {\n    \n}\n");
    }

    #[test]
    fn s_jumps_to_a_label_as_a_move_an_operator_and_in_visual() {
        let src = "xx ab cd ab\nab\n";
        // Labels go nearest first: 3 gets a, 9 gets s, 12 gets d.
        let mut a = app(src, 0);
        keys(&mut a, "sab");
        let labels: Vec<(usize, String)> = a.vim.as_ref().unwrap().flash.as_ref().unwrap().matches.iter().map(|m| (m.0, m.2.clone())).collect();
        assert_eq!(labels, [(3, "a".into()), (9, "s".into()), (12, "d".into())]);
        keys(&mut a, "s");
        assert_eq!(cursor(&a), 9);
        assert!(a.vim.as_ref().unwrap().flash.is_none());
        keys(&mut a, "<c-o>");
        assert_eq!(cursor(&a), 0, "the jump is in the jump list");
        // d s ab then the label deletes up to there; ds( still deletes brackets.
        keys(&mut a, "dsaba");
        assert_eq!(text(&a), "ab cd ab\nab\n");
        // Visual grows to the label.
        let mut a = app(src, 0);
        keys(&mut a, "vsabsd");
        assert_eq!(text(&a), "b\nab\n");
        // Esc stops without moving; Enter takes the nearest.
        let mut a = app(src, 0);
        keys(&mut a, "scd<esc>x");
        assert_eq!(text(&a), "x ab cd ab\nab\n");
        keys(&mut a, "scd<cr>");
        assert_eq!(cursor(&a), 5);
        let mut b = app("f(a)\n", 2);
        keys(&mut b, "ds(");
        assert_eq!(text(&b), "fa\n");
    }

    #[test]
    fn spell_keys_jump_suggest_and_add_words() {
        let mut a = app("// This is a tset of qick words.\nfn main() {}\n", 0);
        a.spell = crate::spell::Spell::with_words(crate::spell::Scope::Comments, &["this", "is", "a", "test", "of", "quick", "word", "fn"]);
        a.editor().unwrap().file.update_highlights();
        keys(&mut a, "]s");
        assert_eq!(cursor(&a), 13);
        keys(&mut a, "]s");
        assert_eq!(cursor(&a), 21);
        keys(&mut a, "]s");
        assert_eq!(cursor(&a), 13, "wraps around");
        keys(&mut a, "z=");
        assert_eq!(a.spell.popup.as_ref().unwrap().items[0], "test");
        keys(&mut a, "1");
        assert_eq!(text(&a), "// This is a test of qick words.\nfn main() {}\n");
        assert!(a.spell.popup.is_none());
        keys(&mut a, "u");
        assert_eq!(text(&a), "// This is a tset of qick words.\nfn main() {}\n");
        keys(&mut a, "[s");
        assert_eq!(cursor(&a), 21);
        keys(&mut a, "zg]s");
        assert_eq!(cursor(&a), 13, "qick is a word now");
        keys(&mut a, "2[s");
        assert_eq!(cursor(&a), 13);
    }

    #[test]
    fn undo_branches_walk_by_time_and_the_undo_tree_previews() {
        let mut a = app("one\n", 0);
        keys(&mut a, "A two<esc>A three<esc>uA four<esc>");
        assert_eq!(text(&a), "one two four\n");
        keys(&mut a, "g-");
        assert_eq!(text(&a), "one two three\n", "the undone branch is still there");
        keys(&mut a, "g+");
        assert_eq!(text(&a), "one two four\n");
        keys(&mut a, "2g-");
        assert_eq!(text(&a), "one two\n");
        keys(&mut a, "g+g+");
        // Space u: k previews the row above, Esc puts the text back.
        keys(&mut a, " u");
        let rows: Vec<usize> = a.undo_tree.as_ref().unwrap().rows.iter().map(|r| r.depth).collect();
        assert_eq!(rows, [0, 0, 1, 0]);
        keys(&mut a, "k");
        assert_eq!(text(&a), "one two three\n");
        keys(&mut a, "<esc>");
        assert!(a.undo_tree.is_none());
        assert_eq!(text(&a), "one two four\n");
        // g goes to the first state; Enter keeps it.
        keys(&mut a, " ug<cr>");
        assert_eq!(text(&a), "one\n");
        keys(&mut a, "<c-r>");
        assert_eq!(text(&a), "one two\n");
    }

    #[test]
    fn visual_mode() {
        let mut a = app("abc def\nghi\n", 0);
        keys(&mut a, "vld");
        assert_eq!(text(&a), "c def\nghi\n");
        keys(&mut a, "Vjd");
        assert_eq!(text(&a), "");
        let mut b = app("abc def\n", 4);
        keys(&mut b, "viwy");
        assert_eq!(b.clipboard.paste().0, "def");
    }

    #[test]
    fn indent_comment_and_join() {
        let mut a = app("a\nb\n", 0);
        keys(&mut a, ">>");
        assert_eq!(text(&a), "    a\nb\n");
        keys(&mut a, "<<gcc");
        assert_eq!(text(&a), "// a\nb\n");
        keys(&mut a, "gccJ");
        assert_eq!(text(&a), "a b\n");
    }

    #[test]
    fn splits_follow_tabs() {
        use crate::keymap::Action;
        let mut a = app("x\n", 0);
        assert!(a.keymap.all_shortcuts(Action::SplitEditor).iter().any(|k| k.key == ratatui::crossterm::event::KeyCode::Char('\\')));
        let root = a.root.clone();
        std::fs::write(root.join("b.rs"), "b\n").unwrap();
        a.open(&root.join("b.rs"));
        a.run(Action::SplitEditor);
        a.sync_panes();
        assert_eq!(a.panes.len(), 2);
        assert_eq!(a.pane, 1);
        // The first split shows b.rs, the new one the other tab.
        assert_ne!(a.panes[0], a.panes[1]);
        a.run(Action::FocusNextEditor);
        assert_eq!(a.pane, 0);
        assert_eq!(a.active, a.panes[0]);
        a.run(Action::CloseEditor);
        a.sync_panes();
        assert!(a.panes.iter().all(|&t| t < a.tabs.len()));
        a.run(Action::CloseSplit);
        assert_eq!(a.panes.len(), 1);
    }

    #[test]
    fn closing_a_split_of_a_file_shown_twice_keeps_the_file() {
        // One file in three splits: :q closes one split at a time and keeps the file open.
        let mut a = app("x\n", 0);
        a.run(Action::SplitEditor);
        a.run(Action::SplitEditor);
        a.sync_panes();
        assert_eq!(a.panes, vec![0, 0, 0]);
        keys(&mut a, ":q<cr>");
        assert_eq!((a.panes.len(), a.tabs.len()), (2, 1));
        keys(&mut a, ":q<cr>");
        assert_eq!((a.panes.len(), a.tabs.len()), (1, 1));
        assert!(!a.quit);
        // A file only in its own split: the file closes and its split goes with it.
        let root = a.root.clone();
        std::fs::write(root.join("b.rs"), "b\n").unwrap();
        a.run(Action::SplitEditor);
        a.open(&root.join("b.rs"));
        a.sync_panes();
        assert_eq!(a.panes.len(), 2);
        keys(&mut a, ":q<cr>");
        assert_eq!((a.panes.len(), a.tabs.len()), (1, 1));
        assert_eq!(a.current().unwrap().file.name(), "a.rs");
    }

    #[test]
    fn vsplit_opens_the_named_file_in_a_new_split() {
        let mut a = app("x\n", 0);
        let root = a.root.clone();
        std::fs::create_dir_all(root.join("dir")).unwrap();
        std::fs::write(root.join("dir/b.rs"), "b\n").unwrap();
        keys(&mut a, ":vs dir/b.rs<cr>");
        a.sync_panes();
        assert_eq!(a.panes.len(), 2);
        assert_eq!(a.pane, 1);
        assert_eq!(a.current().unwrap().file.name(), "b.rs");
        assert_eq!(a.tabs[a.panes[0]].file.name(), "a.rs");
        // Without a file: the same file in a new split.
        keys(&mut a, ":sp<cr>");
        a.sync_panes();
        assert_eq!(a.panes.len(), 3);
    }

    #[test]
    fn the_wheel_scrolls_the_explorer_to_both_ends_and_the_help() {
        use ratatui::crossterm::event::{Event, KeyModifiers, MouseEvent, MouseEventKind};
        let mut a = app("x\n", 0);
        for i in 0..40 {
            std::fs::write(a.root.join(format!("f{i:02}.txt")), "").unwrap();
        }
        a.explorer.refresh();
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
        term.draw(|f| crate::ui::draw(f, &mut a)).unwrap();
        let area = a.layout.explorer;
        let wheel = |a: &mut App, down: bool, at: ratatui::layout::Rect| {
            let kind = if down { MouseEventKind::ScrollDown } else { MouseEventKind::ScrollUp };
            a.handle(Event::Mouse(MouseEvent { kind, column: at.x + 1, row: at.y + 1, modifiers: KeyModifiers::NONE }));
        };
        // Down to the end, drawing between events as the app does: the last row reaches the
        // bottom of the view, and the selected row (the top one) does not pull it back.
        for _ in 0..30 {
            wheel(&mut a, true, area);
            term.draw(|f| crate::ui::draw(f, &mut a)).unwrap();
        }
        assert_eq!(a.explorer.scroll, a.explorer.rows.len() - area.height as usize);
        for _ in 0..30 {
            wheel(&mut a, false, area);
            term.draw(|f| crate::ui::draw(f, &mut a)).unwrap();
        }
        assert_eq!(a.explorer.scroll, 0);
        // The same with the Explorer focused.
        a.focus = crate::app::Focus::Explorer;
        term.draw(|f| crate::ui::draw(f, &mut a)).unwrap();
        for _ in 0..30 {
            wheel(&mut a, true, area);
            term.draw(|f| crate::ui::draw(f, &mut a)).unwrap();
        }
        assert_eq!(a.explorer.scroll, a.explorer.rows.len() - area.height as usize);
        // A key that moves the selection brings it back into view.
        a.handle(Event::Key(ratatui::crossterm::event::KeyEvent::new(ratatui::crossterm::event::KeyCode::Char('j'), KeyModifiers::NONE)));
        term.draw(|f| crate::ui::draw(f, &mut a)).unwrap();
        assert!(a.explorer.scroll <= a.explorer.selected);

        // The Keyboard Shortcuts overlay scrolls with the wheel.
        a.focus = crate::app::Focus::Editor;
        a.run(crate::keymap::Action::ShowShortcuts);
        term.draw(|f| crate::ui::draw(f, &mut a)).unwrap();
        wheel(&mut a, true, area);
        wheel(&mut a, true, area);
        term.draw(|f| crate::ui::draw(f, &mut a)).unwrap();
        assert_eq!(a.help.as_ref().unwrap().scroll, 6);
        wheel(&mut a, false, area);
        assert_eq!(a.help.as_ref().unwrap().scroll, 3);
    }

    #[test]
    fn test_results_scroll_with_the_wheel_and_with_keys_when_focused() {
        use crate::app::Focus;
        use ratatui::crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        let mut a = app("x\n", 0);
        let mut run = crate::testrun::TestRun::start("t".into(), "true".into(), a.root.clone());
        run.lines = (0..100).map(|i| format!("line {i}")).collect();
        a.test = Some(run);
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 40)).unwrap();
        fn draw(a: &mut App, term: &mut ratatui::Terminal<ratatui::backend::TestBackend>) {
            term.draw(|f| crate::ui::draw(f, a)).unwrap();
        }
        draw(&mut a, &mut term);
        let area = a.layout.test;
        assert!(area.height > 0);
        let height = area.height as usize;
        let mouse = |a: &mut App, kind| a.handle(Event::Mouse(MouseEvent { kind, column: area.x + 2, row: area.y + 1, modifiers: KeyModifiers::NONE }));
        // The wheel scrolls it without focus, up to the first line and no further.
        for _ in 0..50 {
            mouse(&mut a, MouseEventKind::ScrollUp);
        }
        assert_eq!(a.test.as_ref().unwrap().scroll, 100 - height);
        draw(&mut a, &mut term);
        let shown: String = (area.x..area.right()).map(|x| term.backend().buffer()[(x, area.y)].symbol().to_string()).collect();
        assert_eq!(shown.trim(), "line 0");
        mouse(&mut a, MouseEventKind::ScrollDown);
        assert_eq!(a.test.as_ref().unwrap().scroll, 100 - height - 3);
        // A click focuses it; then keys scroll, Esc goes back to the editor with the panel open.
        mouse(&mut a, MouseEventKind::Down(MouseButton::Left));
        assert_eq!(a.focus, Focus::TestResults);
        keys(&mut a, "G");
        assert_eq!(a.test.as_ref().unwrap().scroll, 0);
        keys(&mut a, "kk");
        assert_eq!(a.test.as_ref().unwrap().scroll, 2);
        keys(&mut a, "g");
        assert_eq!(a.test.as_ref().unwrap().scroll, 100 - height);
        keys(&mut a, "<esc>");
        assert_eq!(a.focus, Focus::Editor);
        assert!(a.test.is_some());
        // Ctrl+W j goes down to it, Ctrl+W k back up; q closes it.
        keys(&mut a, "<c-w>j");
        assert_eq!(a.focus, Focus::TestResults);
        keys(&mut a, "<c-w>k");
        assert_eq!(a.focus, Focus::Editor);
        keys(&mut a, "<c-w>jq");
        assert!(a.test.is_none());
        assert_eq!(a.focus, Focus::Editor);
    }

    #[test]
    fn the_wheel_scrolls_what_is_under_the_mouse() {
        use crate::app::Focus;
        use ratatui::crossterm::event::{Event, KeyModifiers, MouseEvent, MouseEventKind};
        let text: String = (0..300).map(|i| format!("line {i}\n")).collect();
        let mut a = app(&text, 0);
        let root = a.root.clone();
        std::fs::write(root.join("b.rs"), &text).unwrap();
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
        fn draw(a: &mut App, term: &mut ratatui::Terminal<ratatui::backend::TestBackend>) {
            term.draw(|f| crate::ui::draw(f, a)).unwrap();
        }
        fn wheel(a: &mut App, down: bool, x: u16, y: u16) {
            let kind = if down { MouseEventKind::ScrollDown } else { MouseEventKind::ScrollUp };
            a.handle(Event::Mouse(MouseEvent { kind, column: x, row: y, modifiers: KeyModifiers::NONE }));
        }
        // Two splits; the right one has focus. The wheel over the left one scrolls the left one.
        keys(&mut a, ":vs b.rs<cr>");
        a.sync_panes();
        draw(&mut a, &mut term);
        assert_eq!(a.pane, 1);
        let left = a.layout.panes.iter().find(|(_, k)| *k == 0).unwrap().0;
        let (left_tab, right_tab) = (a.panes[0], a.panes[1]);
        wheel(&mut a, true, left.x + 5, left.y + 5);
        draw(&mut a, &mut term);
        assert_eq!(a.tabs[left_tab].scroll_line, 3, "the split under the mouse scrolls");
        assert_eq!(a.tabs[right_tab].scroll_line, 0, "the focused split stays");

        // The quickfix list: the wheel scrolls it, and the next draw does not pull it back.
        let entries: Vec<_> = (0..50).map(|i| crate::quickfix::Entry { path: root.join("b.rs"), line: i, col: 0, text: format!("hit {i}") }).collect();
        a.quickfix = crate::quickfix::Quickfix { entries, open: true, ..Default::default() };
        draw(&mut a, &mut term);
        let q = a.layout.quickfix;
        wheel(&mut a, true, q.x + 5, q.y + 1);
        wheel(&mut a, true, q.x + 5, q.y + 1);
        draw(&mut a, &mut term);
        assert_eq!(a.quickfix.scroll, 6);
        // : from the focused list opens the prompt, so :cclose closes it.
        a.focus = Focus::Quickfix;
        keys(&mut a, ":cclose<cr>");
        assert!(!a.quickfix.open);
        assert!(a.current().unwrap().extra.is_empty() && a.vim.as_ref().unwrap().mode == Mode::Normal, "nothing typed into the file");
        assert!(!a.current().unwrap().file.is_dirty());

        // A long hover popup scrolls under the mouse and stops at its last row.
        a.focus = Focus::Editor;
        let doc: String = (0..200).map(|i| format!("doc {i}\n\n")).collect();
        a.popup = Some(crate::language::Popup { title: "Hover".into(), text: doc, diff: false, scroll: 0 });
        draw(&mut a, &mut term);
        let p = a.layout.popup;
        assert!(p.height > 0);
        wheel(&mut a, true, p.x + 3, p.y + 2);
        draw(&mut a, &mut term);
        assert_eq!(a.popup.as_ref().unwrap().scroll, 3);
        for _ in 0..500 {
            wheel(&mut a, true, p.x + 3, p.y + 2);
        }
        draw(&mut a, &mut term);
        let last = a.popup.as_ref().unwrap().scroll;
        assert!(last > 3 && last < 1500, "stopped at the end, not past it: {last}");

        // Source Control in the side panel scrolls, not the hidden Explorer.
        a.popup = None;
        a.show_scm = true;
        a.scm.rows = (0..80).map(|i| crate::scm::Row::File { rel: format!("f{i}.rs"), staged: false, status: 'M', depth: 0 }).collect();
        draw(&mut a, &mut term);
        let side = a.layout.explorer;
        let before = a.explorer.scroll;
        wheel(&mut a, true, side.x + 2, side.y + 3);
        draw(&mut a, &mut term);
        assert_eq!(a.scm.scroll, 3);
        assert_eq!(a.explorer.scroll, before);
    }

    #[test]
    fn follow_keeps_a_wheel_scroll_until_the_row_moves() {
        let (mut scroll, mut shown) = (0, None);
        crate::ui::follow(&mut scroll, &mut shown, 2, 10);
        assert_eq!(scroll, 0);
        scroll = crate::ui::wheel_scroll(scroll, 30, 100, 10);
        crate::ui::follow(&mut scroll, &mut shown, 2, 10);
        assert_eq!(scroll, 30, "the same row: the wheel's scroll stays");
        crate::ui::follow(&mut scroll, &mut shown, 3, 10);
        assert_eq!(scroll, 3, "the row moved: back into view");
        assert_eq!(crate::ui::wheel_scroll(95, 30, 100, 10), 90, "stops where the last row reaches the bottom");
        assert_eq!(crate::ui::wheel_scroll(2, -30, 100, 10), 0);
    }

    #[test]
    fn a_click_lights_up_what_was_clicked() {
        use ratatui::crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        let mut a = app("x\n", 0);
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
        term.draw(|f| crate::ui::draw(f, &mut a)).unwrap();
        let row = a.layout.explorer.y;
        a.handle(Event::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: 3, row, modifiers: KeyModifiers::NONE }));
        assert!(a.flash.is_some());
        term.draw(|f| crate::ui::draw(f, &mut a)).unwrap();
        let cell = term.backend().buffer()[(3, row)].clone();
        assert_eq!(cell.bg, crate::theme::theme().accent);
        std::thread::sleep(crate::ui::FLASH);
        assert!(a.flash_ended());
        term.draw(|f| crate::ui::draw(f, &mut a)).unwrap();
        assert_ne!(term.backend().buffer()[(3, row)].bg, crate::theme::theme().accent);
    }

    #[test]
    fn opening_a_file_returns_to_normal() {
        let mut a = app("x\n", 0);
        let root = a.root.clone();
        std::fs::write(root.join("b.rs"), "b\n").unwrap();
        keys(&mut a, "ihi");
        a.open(&root.join("b.rs"));
        assert_eq!(a.vim.as_ref().unwrap().mode, Mode::Normal);
        keys(&mut a, "x");
        assert_eq!(a.current().unwrap().file.text.to_string(), "\n");
    }

    #[test]
    fn replace_one_then_all() {
        let mut a = app("foo bar foo foo\n", 0);
        keys(&mut a, " Rfoo<cr>baz<cr>");
        let text = |a: &App| a.current().unwrap().file.text.to_string();
        assert_eq!(text(&a), "baz bar foo foo\n");
        // The next match is selected for the next Enter.
        assert_eq!(a.current().unwrap().selection(), Some((8, 11)));
        a.replace_all();
        assert_eq!(text(&a), "baz bar baz baz\n");
        assert!(a.palette.is_none());
        // Replace all is one undo step.
        keys(&mut a, "u");
        assert_eq!(text(&a), "baz bar foo foo\n");
    }

    #[test]
    fn find_in_project_opens_the_match() {
        let mut a = app("x\n", 0);
        let root = a.root.clone();
        std::fs::write(root.join("b.rs"), "fn one() {}\nlet Needle = 2;\n").unwrap();
        keys(&mut a, " Fneedle");
        let p = a.palette.as_ref().unwrap();
        // The file's heading, then its match with the line number; the match is selected.
        assert_eq!(p.matches.len(), 2);
        assert_eq!((p.items[0].label.as_str(), p.items[0].detail.as_str()), ("b.rs", "\u{0}1"));
        assert_eq!(p.items[1].detail, "2");
        assert_eq!(p.selected, 1);
        keys(&mut a, "<cr>");
        let e = a.current().unwrap();
        assert_eq!(e.file.name(), "b.rs");
        // Vim Normal mode keeps no selection: the cursor is on the match.
        assert_eq!(e.file.text.slice(e.cursor..e.cursor + 6).to_string(), "Needle");
    }

    #[test]
    fn replace_in_project_asks_then_replaces_open_and_closed_files() {
        let mut a = app("x\n", 0);
        let root = a.root.clone();
        std::fs::write(root.join("b.rs"), "old(1);\nlet Old = old;\n").unwrap();
        std::fs::write(root.join("c.rs"), "fn old() {}\n").unwrap();
        a.open(&root.join("c.rs"));
        keys(&mut a, " Hold<cr>");
        assert_eq!(a.palette.as_ref().unwrap().mode, crate::palette::Mode::ProjectReplace);
        keys(&mut a, "new<cr>");
        // First Enter: the count, nothing changed yet.
        assert!(a.message.as_deref().unwrap_or("").starts_with("Replace 4 matches"), "{:?}", a.message);
        assert!(std::fs::read_to_string(root.join("b.rs")).unwrap().contains("old(1)"));
        keys(&mut a, "<cr>");
        assert!(a.palette.is_none());
        // Closed file: written. Open file: changed in its tab, not saved, one undo step.
        assert_eq!(std::fs::read_to_string(root.join("b.rs")).unwrap(), "new(1);\nlet new = new;\n");
        assert_eq!(std::fs::read_to_string(root.join("c.rs")).unwrap(), "fn old() {}\n");
        let e = a.current().unwrap();
        assert_eq!(e.file.text.to_string(), "fn new() {}\n");
        assert!(e.file.is_dirty());
        a.editor().unwrap().undo();
        assert_eq!(a.current().unwrap().file.text.to_string(), "fn old() {}\n");
    }

    #[test]
    fn explorer_creates_moves_and_asks_before_delete() {
        let mut a = app("x\n", 0);
        let root = a.root.clone();
        a.focus = crate::app::Focus::Explorer;
        a.explorer.selected = 0;
        keys(&mut a, "asub/new.rs<cr>");
        assert!(root.join("sub/new.rs").exists());
        assert_eq!(a.current().unwrap().file.name(), "new.rs");
        // Rename the open file from the Editor: its tab follows.
        a.focus = crate::app::Focus::Editor;
        a.run(crate::keymap::Action::RenamePath);
        let p = a.palette.as_mut().unwrap();
        assert_eq!(p.input, "sub/new.rs");
        p.input = "other/moved.rs".into();
        keys(&mut a, "<cr>");
        assert!(root.join("other/moved.rs").exists() && !root.join("sub/new.rs").exists());
        assert!(a.current().unwrap().file.path.as_ref().unwrap().ends_with("other/moved.rs"));
        // A folder with a trailing slash.
        a.focus = crate::app::Focus::Explorer;
        // Next to a top-level file, so in the project folder.
        a.explorer.selected = a.explorer.rows.iter().position(|r| r.name == "a.rs").unwrap();
        keys(&mut a, "adocs/<cr>");
        assert!(root.join("docs").is_dir());
        // The first d only asks.
        a.explorer.reveal(&root.join("other/moved.rs"));
        keys(&mut a, "d");
        assert!(a.message.as_deref().unwrap().contains("Press d again"));
        assert!(root.join("other/moved.rs").exists());
    }

    #[test]
    fn reloads_files_changed_on_disk() {
        let mut a = app("one\ntwo\n", 4);
        let path = a.current().unwrap().file.path.clone().unwrap();
        let check = |a: &mut App| {
            a.disk_dirty = true;
            a.check_disk()
        };
        assert!(!check(&mut a));
        std::fs::write(&path, "one\ntwo\nthree\n").unwrap();
        assert!(check(&mut a));
        let e = a.current().unwrap();
        assert_eq!(e.file.text.to_string(), "one\ntwo\nthree\n");
        assert!(!e.file.is_dirty());
        assert_eq!(e.cursor, 4);
        // Undo brings back the text before the reload.
        keys(&mut a, "u");
        assert_eq!(a.current().unwrap().file.text.to_string(), "one\ntwo\n");
        // Unsaved edits are kept, with a warning.
        std::fs::write(&path, "disk\n").unwrap();
        assert!(check(&mut a));
        assert!(a.message.as_deref().unwrap().contains("unsaved edits are kept"));
        assert_eq!(a.current().unwrap().file.text.to_string(), "one\ntwo\n");
        assert!(!check(&mut a));
    }

    #[test]
    fn signature_marks_the_active_parameter() {
        let mut a = app("x\n", 0);
        let label = "Printf(format string, a ...any) (n int, err error)";
        // gopls gives offsets.
        a.on_signature(&serde_json::json!({
            "signatures": [{ "label": label, "parameters": [{ "label": [7, 20] }, { "label": [22, 30] }] }],
            "activeParameter": 1
        }));
        let s = a.signature.as_ref().unwrap();
        assert_eq!(&s.label[s.active.unwrap().0..s.active.unwrap().1], "a ...any");
        // Others give the parameter's text.
        a.on_signature(&serde_json::json!({
            "signatures": [{ "label": "add(a: i32, b: i32)", "parameters": [{ "label": "a: i32" }, { "label": "b: i32" }], "activeParameter": 0 }]
        }));
        let s = a.signature.as_ref().unwrap();
        assert_eq!(s.active, Some((4, 10)));
        // Null: out of the call.
        a.on_signature(&serde_json::Value::Null);
        assert!(a.signature.is_none());
    }

    #[test]
    fn conflicts_resolve_with_alt_keys_and_jump_with_f7() {
        use ratatui::crossterm::event::{Event, KeyEvent, KeyModifiers};
        let text = "a\n<<<<<<< HEAD\nmine\n||||||| base\nold\n=======\ntheirs\n>>>>>>> b\nmid\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> b\n";
        let mut a = app(text, 0);
        a.vim = None;
        let key = |a: &mut crate::app::App, code, m| a.handle(Event::Key(KeyEvent::new(code, m)));
        // Outside a conflict ⌥2 keeps its usual job and changes nothing.
        key(&mut a, KeyCode::Char('2'), KeyModifiers::ALT);
        assert!(a.current().unwrap().file.text.to_string().contains("<<<<<<<"));
        key(&mut a, KeyCode::F(7), KeyModifiers::NONE);
        assert_eq!(a.current().unwrap().line_of(a.current().unwrap().cursor), 1);
        key(&mut a, KeyCode::Char('2'), KeyModifiers::ALT);
        assert_eq!(a.current().unwrap().file.text.to_string(), "a\ntheirs\nmid\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> b\n");
        // ⌥⏎ keeps the part the cursor is in.
        key(&mut a, KeyCode::F(7), KeyModifiers::NONE);
        key(&mut a, KeyCode::Down, KeyModifiers::NONE);
        key(&mut a, KeyCode::Enter, KeyModifiers::ALT);
        assert_eq!(a.current().unwrap().file.text.to_string(), "a\ntheirs\nmid\nx\n");
        assert!(a.message.as_deref().unwrap_or("").starts_with("No conflicts left"));
        // Each choice is one undo step.
        a.editor().unwrap().undo();
        assert!(a.current().unwrap().file.text.to_string().contains("<<<<<<< HEAD\nx"));
    }

    #[test]
    fn space_v_runs_the_markdown_viewer_when_one_is_set() {
        let mut a = app("x\n", 0);
        let md = a.root.join("README.md");
        std::fs::write(&md, "# Hi\n").unwrap();
        a.open(&md);
        a.markdown_viewer = vec!["glow".into(), "-p".into()];
        keys(&mut a, " v");
        let path = a.current().unwrap().file.path.clone().unwrap();
        assert_eq!(a.run_outside, Some(vec!["glow".into(), "-p".into(), path.display().to_string()]));
        assert!(path.ends_with("README.md"));
        // No split: the viewer shows it, not the built-in preview.
        assert_eq!(a.panes.len(), 1);
        // Without a viewer, Space v opens the built-in preview as before.
        a.run_outside = None;
        a.markdown_viewer.clear();
        keys(&mut a, " v");
        assert!(a.run_outside.is_none());
        assert_eq!(a.panes.len(), 2);
    }

    /// ⌘ plus a key, as the kitty keyboard protocol sends it.
    fn cmd_key(app: &mut App, c: char) {
        use ratatui::crossterm::event::{Event, KeyEventKind};
        app.handle(Event::Key(KeyEvent::new_with_kind(KeyCode::Char(c), KeyModifiers::SUPER, KeyEventKind::Press)));
    }

    #[test]
    fn several_cursors_change_insert_and_stay_after_esc() {
        let src = "let name = 1;\nf(name);\ng(name, name);\n";
        let mut a = app(src, 4);
        for _ in 0..4 {
            cmd_key(&mut a, 'd');
        }
        assert_eq!(a.current().unwrap().extra.len(), 3);
        // c changes every selection, and typing goes to every cursor.
        keys(&mut a, "cid<esc>");
        assert_eq!(text(&a), "let id = 1;\nf(id);\ng(id, id);\n");
        assert_eq!(a.current().unwrap().extra.len(), 3, "the cursors stay after Esc");
        // A: type at the end of every line that has a cursor (the last line has two).
        keys(&mut a, "A;<esc>");
        assert_eq!(text(&a), "let id = 1;;\nf(id);;\ng(id, id);;\n");
        // x deletes the character under each cursor; Esc then goes back to one cursor.
        keys(&mut a, "x");
        assert_eq!(text(&a), "let id = 1;\nf(id);\ng(id, id);\n");
        keys(&mut a, "<esc>");
        assert!(a.current().unwrap().extra.is_empty());
        // Undo takes back the x in one step.
        keys(&mut a, "u");
        assert_eq!(text(&a), "let id = 1;;\nf(id);;\ng(id, id);;\n");
    }

    #[test]
    fn several_cursors_insert_before_selections_and_move_together() {
        let mut a = app("ab ab\nab\n", 0);
        cmd_key(&mut a, 'd');
        cmd_key(&mut a, 'd');
        cmd_key(&mut a, 'd');
        keys(&mut a, "i[<esc>");
        assert_eq!(text(&a), "[ab [ab\n[ab\n");
        // Each cursor sits on its [; l moves them all onto the a after it.
        keys(&mut a, "la-<esc>");
        assert_eq!(text(&a), "[a-b [a-b\n[a-b\n");
    }

    #[test]
    fn plain_keys_add_cursors_without_cmd_or_ctrl() {
        // gn adds the next match, as ⌘D, and keeps the cursors it already made.
        let mut a = app("let name = 1;\nf(name);\ng(name, name);\n", 4);
        keys(&mut a, "gngngngn");
        assert_eq!(a.current().unwrap().extra.len(), 3);
        keys(&mut a, "cid<esc>");
        assert_eq!(text(&a), "let id = 1;\nf(id);\ng(id, id);\n");
        // Any other g command goes back to one cursor first.
        keys(&mut a, "gg");
        assert!(a.current().unwrap().extra.is_empty());
        // gj gk add a cursor below and above; a count adds that many.
        let mut a = app("a\nb\nc\nd\n", 0);
        keys(&mut a, "gj");
        assert_eq!(a.current().unwrap().extra.len(), 1);
        keys(&mut a, "2gj");
        assert_eq!(a.current().unwrap().extra.len(), 3);
        keys(&mut a, "A;<esc>");
        assert_eq!(text(&a), "a;\nb;\nc;\nd;\n");
        let mut a = app("a\nb\nc\n", 4);
        keys(&mut a, "gkI-<esc>");
        assert_eq!(text(&a), "a\n-b\n-c\n");
    }

    #[test]
    fn v_on_stacked_cursors_is_a_visual_block() {
        let src = "one = 1\ntwo = 2\nsix = 6\n";
        // gj gj, then v: a block over the three cursors; e grows it, y copies one word a line.
        let mut a = app(src, 0);
        keys(&mut a, "gjgjv");
        assert_eq!(a.vim.as_ref().unwrap().mode, Mode::VisualBlock);
        keys(&mut a, "ey");
        assert_eq!(a.clipboard.paste().0, "one\ntwo\nsix");
        // The same block edits as a single cursor's: c changes every line, I types before it.
        keys(&mut a, "gjgjvecx<esc>");
        assert_eq!(text(&a), "x = 1\nx = 2\nx = 6\n");
        let mut a = app(src, 0);
        keys(&mut a, "gjgjvI-<esc>");
        assert_eq!(text(&a), "-one = 1\n-two = 2\n-six = 6\n");
        // Cursors added upward with gk make the same block.
        let mut a = app(src, 16);
        keys(&mut a, "gkgkvey");
        assert_eq!(a.clipboard.paste().0, "one\ntwo\nsix");
    }

    #[test]
    fn plain_keys_redo_scroll_and_jump() {
        // U redoes, as ⌃R.
        let mut a = app("abc\n", 0);
        keys(&mut a, "xxuu");
        assert_eq!(text(&a), "abc\n");
        keys(&mut a, "U");
        assert_eq!(text(&a), "bc\n");
        keys(&mut a, "U");
        assert_eq!(text(&a), "c\n");
        // zj zk: half a page down and up, as ⌃d ⌃u.
        let src: String = (0..40).map(|i| format!("{i}\n")).collect();
        let mut a = app(&src, 0);
        keys(&mut a, "<c-d>");
        let half = a.current().unwrap().line_of(cursor(&a));
        assert!(half > 0);
        let mut a = app(&src, 0);
        keys(&mut a, "zj");
        let line = |a: &App| a.current().unwrap().line_of(cursor(a));
        assert_eq!(line(&a), half);
        keys(&mut a, "zk");
        assert_eq!(line(&a), 0);
        // Shift+Tab and Tab: back and forward in the jump list, as ⌃o ⌃i.
        use ratatui::crossterm::event::Event;
        keys(&mut a, "G");
        let last = line(&a);
        a.handle(Event::Key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT)));
        assert_eq!(line(&a), 0);
        a.handle(Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)));
        assert_eq!(line(&a), last);
    }

    #[test]
    fn plain_keys_resolve_merge_conflicts() {
        let text_ = "a\n<<<<<<< HEAD\nmine\n=======\ntheirs\n>>>>>>> b\nmid\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> b\n";
        let mut a = app(text_, 0);
        keys(&mut a, "jg2");
        assert_eq!(text(&a), "a\ntheirs\nmid\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> b\n");
        // g Enter keeps the part the cursor is in: line 7 is y, in theirs.
        keys(&mut a, "7Gg<cr>");
        assert_eq!(text(&a), "a\ntheirs\nmid\ny\n");
    }

    #[test]
    fn copy_and_paste_with_several_cursors_give_each_its_own_part() {
        let src = "one = 1\ntwo = 2\nsix = 6\n";
        let mut a = app(src, 0);
        // A block over the three names, copied: one name per line.
        keys(&mut a, "<c-v>jjey");
        assert_eq!(a.clipboard.paste().0, "one\ntwo\nsix");
        // Three cursors at the line ends, then p: each line gets its own name back.
        keys(&mut a, "<c-v>jj$A<esc>");
        assert_eq!(a.current().unwrap().extra.len(), 2);
        keys(&mut a, "p");
        assert_eq!(text(&a), "one = 1one\ntwo = 2two\nsix = 6six\n");
        // A terminal's paste (⌘V) over three ⌘D selections: one line each.
        let mut b = app("ab ab ab\n", 0);
        for _ in 0..3 {
            cmd_key(&mut b, 'd');
        }
        b.handle(ratatui::crossterm::event::Event::Paste("x\ny\nz".into()));
        assert_eq!(text(&b), "x y z\n");
        // With a line count that does not match, every cursor gets all of it.
        b.handle(ratatui::crossterm::event::Event::Paste("-".into()));
        assert_eq!(text(&b), "x- y- z-\n");
    }

    #[test]
    fn a_mouse_drag_selects_in_visual_mode_and_alt_drag_a_block() {
        use ratatui::crossterm::event::{Event, MouseButton, MouseEvent, MouseEventKind};
        let mut a = app("alpha beta\ngamma delta\n", 0);
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
        term.draw(|f| crate::ui::draw(f, &mut a)).unwrap();
        let t = a.layout.text;
        let mouse = |a: &mut App, kind, x: u16, y: u16, mods| a.handle(Event::Mouse(MouseEvent { kind, column: t.x + x, row: t.y + y, modifiers: mods }));
        // Drag over "beta": y copies it, as a Visual selection would.
        mouse(&mut a, MouseEventKind::Down(MouseButton::Left), 6, 0, KeyModifiers::NONE);
        mouse(&mut a, MouseEventKind::Drag(MouseButton::Left), 10, 0, KeyModifiers::NONE);
        mouse(&mut a, MouseEventKind::Up(MouseButton::Left), 10, 0, KeyModifiers::NONE);
        assert_eq!(a.vim.as_ref().unwrap().mode, Mode::Visual);
        keys(&mut a, "y");
        assert_eq!(a.clipboard.paste().0, "beta");
        // Alt+drag from column 0 of line 1 to column 5 of line 2: a block of both lines.
        mouse(&mut a, MouseEventKind::Down(MouseButton::Left), 0, 0, KeyModifiers::NONE);
        mouse(&mut a, MouseEventKind::Drag(MouseButton::Left), 5, 1, KeyModifiers::ALT);
        assert_eq!(a.vim.as_ref().unwrap().mode, Mode::VisualBlock);
        keys(&mut a, "y");
        assert_eq!(a.clipboard.paste().0, "alpha\ngamma");
    }

    #[test]
    fn q_stops_a_recording_from_a_side_panel() {
        use crate::app::Focus;
        let mut a = app("a\nb\n", 0);
        keys(&mut a, "qj");
        assert!(a.vim.as_ref().unwrap().macro_rec.is_some());
        // Focus moved to the Explorer while recording: q there stops it too.
        a.show_explorer = true;
        a.focus = Focus::Explorer;
        keys(&mut a, "q");
        assert!(a.vim.as_ref().unwrap().macro_rec.is_none());
        assert_eq!(a.message.as_deref(), Some("Recorded @j"));
        assert_eq!(a.focus, Focus::Explorer);
    }

    #[test]
    fn macros_record_and_replay_with_counts() {
        let mut a = app("a\nb\nc\nd\n", 0);
        // qa: append ! to the line and go down; q stops.
        keys(&mut a, "qaA!<esc>jq");
        assert!(a.vim.as_ref().unwrap().macro_rec.is_none());
        keys(&mut a, "@a");
        keys(&mut a, "@@");
        assert_eq!(a.current().unwrap().file.text.to_string(), "a!\nb!\nc!\nd\n");
        keys(&mut a, "gg");
        keys(&mut a, "qbx<esc>q");
        keys(&mut a, "2@b");
        assert_eq!(a.current().unwrap().file.text.to_string(), "\nb!\nc!\nd\n");
    }

    #[test]
    fn marks_jump_and_follow_edits() {
        let mut a = app("one\n  two\nthree\n", 0);
        keys(&mut a, "jllmagg");
        // An edit above the mark moves it with its text.
        keys(&mut a, "Ixx<esc>");
        keys(&mut a, "`a");
        let e = a.current().unwrap();
        assert_eq!(e.file.text.slice(e.cursor..e.cursor + 2).to_string(), "tw");
        keys(&mut a, "gg'a");
        let e = a.current().unwrap();
        assert_eq!(e.file.text.slice(e.cursor..e.cursor + 3).to_string(), "two");
    }

    #[test]
    fn colon_substitute_on_lines_and_whole_file() {
        let mut a = app("foo foo\nbar foo\nfoo\n", 0);
        keys(&mut a, ":s/foo/x/<cr>");
        assert_eq!(a.current().unwrap().file.text.to_string(), "x foo\nbar foo\nfoo\n");
        keys(&mut a, ":%s/foo/y/g<cr>");
        assert_eq!(a.current().unwrap().file.text.to_string(), "x y\nbar y\ny\n");
        assert_eq!(a.message.as_deref(), Some("3 substitutions on 3 lines"));
        // One undo step brings the whole :%s back.
        keys(&mut a, "u");
        assert_eq!(a.current().unwrap().file.text.to_string(), "x foo\nbar foo\nfoo\n");
        keys(&mut a, ":2,3s/\\(\\w\\+\\) foo/[\\1]/<cr>");
        assert_eq!(a.current().unwrap().file.text.to_string(), "x foo\n[bar]\nfoo\n");
        keys(&mut a, ":%s/zzz/q/<cr>");
        assert_eq!(a.message.as_deref(), Some("Pattern not found: zzz"));
    }

    #[test]
    fn visual_block_deletes_inserts_and_appends_on_every_line() {
        let mut a = app("abcd\nefgh\nij\nklmn\n", 0);
        // Columns 1..2 of four lines; the short third line loses only what it has.
        keys(&mut a, "l<c-v>jjjld");
        assert_eq!(text(&a), "ad\neh\ni\nkn\n");
        assert_eq!(a.vim.as_ref().unwrap().mode, Mode::Normal);
        keys(&mut a, "u");
        assert_eq!(text(&a), "abcd\nefgh\nij\nklmn\n");
        // I types on each line at the block's left edge, one undo step.
        keys(&mut a, "gg0<c-v>jIX<esc>");
        assert_eq!(text(&a), "Xabcd\nXefgh\nij\nklmn\n");
        keys(&mut a, "u");
        assert_eq!(text(&a), "abcd\nefgh\nij\nklmn\n");
        // A after a block past a short line pads it.
        keys(&mut a, "gg0ll<c-v>jjA!<esc>");
        assert_eq!(text(&a), "abc!d\nefg!h\nij !\nklmn\n");
        // c replaces each line's part.
        keys(&mut a, "u");
        keys(&mut a, "gg0<c-v>jcZ<esc>");
        assert_eq!(text(&a), "Zbcd\nZfgh\nij\nklmn\n");
        // y copies the lines of the block.
        keys(&mut a, "gg0l<c-v>jly");
        assert_eq!(a.clipboard.paste().0, "bc\nfg");
    }

    #[test]
    fn space_leader_works_on_the_welcome_screen() {
        let mut a = app("x\n", 0);
        keys(&mut a, " q");
        assert!(a.tabs.is_empty());
        let shown = a.show_explorer;
        keys(&mut a, " ");
        assert_eq!(a.vim.as_ref().unwrap().pending, " ");
        keys(&mut a, "e");
        assert_eq!(a.show_explorer, !shown);
        assert!(a.vim.as_ref().unwrap().pending.is_empty());
        // From the Explorer too.
        keys(&mut a, " e");
        a.focus = crate::app::Focus::Explorer;
        keys(&mut a, " F");
        assert_eq!(a.palette.as_ref().map(|p| p.mode), Some(crate::palette::Mode::Search));
    }

    #[test]
    fn j_and_k_move_by_row_in_a_diff_side_by_side() {
        let mut a = app("x\n", 0);
        let diff = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,3 +1,4 @@\n-let a = 1;\n-let b = 2;\n+let a = 3;\n+let b = 4;\n+let c = 5;\n x\n";
        a.show_view("Compare main", diff, crate::gitview::View::Compare("main".into()), Some(0));
        a.diff_split_shown = true;
        let line = |a: &App| a.current().unwrap().line_of(a.current().unwrap().cursor);
        // Rows: the file, (a 1 | a 3), (b 2 | b 4), ( | c 5), x.
        keys(&mut a, "j");
        assert_eq!(line(&a), 6, "the first pair rests on its added line");
        keys(&mut a, "j");
        assert_eq!(line(&a), 7);
        keys(&mut a, "j");
        assert_eq!(line(&a), 8);
        keys(&mut a, "j");
        assert_eq!(line(&a), 9);
        keys(&mut a, "k");
        assert_eq!(line(&a), 8);
        keys(&mut a, "kk");
        assert_eq!(line(&a), 6);
    }

    #[test]
    fn j_and_k_visit_every_row_of_a_diff_both_ways() {
        // spec: diff-view.AC-005
        let diff = "diff --git a/a.rs b/a.rs\nindex 1..2 100644\n--- a/a.rs\n+++ b/a.rs\n@@ -3,3 +3,3 @@\n a\n-b\n-c\n+B\n+C\n@@ -9,2 +9,1 @@\n i\n-j\ndiff --git a/z b/z\nindex 1..2 100644\n--- a/z\n+++ b/z\n@@ -1 +1 @@\n-1\n+2\n";
        for split in [false, true] {
            let mut a = app("x\n", 0);
            a.show_view("Compare main", diff, crate::gitview::View::Compare("main".into()), Some(0));
            a.diff_split_shown = split;
            let row = |a: &App| {
                let e = a.current().unwrap();
                crate::diffview::model(e).row_of(split, e.line_of(e.cursor))
            };
            let mut walk = |key: &str| {
                let mut rows = vec![row(&a)];
                loop {
                    keys(&mut a, key);
                    if row(&a) == *rows.last().unwrap() {
                        return rows;
                    }
                    rows.push(row(&a));
                    assert!(rows.len() < 40, "{rows:?}");
                }
            };
            let down = walk("j");
            let mut up = walk("k");
            up.reverse();
            assert_eq!(down, up, "split {split}");
            // The file, fold, 5 or 3 lines, fold, 2 lines, (space) file (sides) and 2 or 1 lines.
            assert_eq!(down.len(), if split { 10 } else { 13 }, "split {split}: {down:?}");
        }
    }

    #[test]
    fn a_diff_opens_its_unchanged_lines_and_stages_one_hunk() {
        // spec: diff-view.AC-006, diff-view.AC-008, diff-view.AC-009
        use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
        let key = |a: &mut App, code, mods| {
            a.handle(Event::Key(KeyEvent::new(code, mods)));
        };
        let dir = crate::gitview::tests::repo();
        let git = |args: &[&str]| crate::gitview::git(&dir, args).unwrap();
        let lines = |change: bool| (1..=30).map(|i| if change && [2, 4, 25].contains(&i) { format!("L{i}\n") } else { format!("l{i}\n") }).collect::<String>();
        std::fs::write(dir.join("a.txt"), lines(false)).unwrap();
        git(&["add", "a.txt"]);
        std::fs::write(dir.join("a.txt"), lines(true)).unwrap();
        std::fs::write(dir.join("new.txt"), "n\n").unwrap();
        let mut a = crate::gitview::tests::app_in(&dir, "a.txt");
        a.run(crate::keymap::Action::ShowSourceControl);
        let shown = |a: &mut App| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, 40)).unwrap();
            term.draw(|f| crate::ui::draw(f, a)).unwrap();
            let b = term.backend().buffer().clone();
            (0..40).map(|y| (0..110).map(|x| b[(x, y)].symbol()).collect::<String>() + "\n").collect::<String>()
        };
        let screen = shown(&mut a);
        assert!(screen.contains("a.txt  Modified") && screen.contains("new.txt  New file"), "{screen}");
        let row = a.scm.rows.iter().position(|r| matches!(r, crate::scm::Row::File { rel, staged: false, .. } if rel == "a.txt")).unwrap();
        a.scm.selected = row;
        a.scm_open_diff();
        a.focus = crate::app::Focus::Editor;
        let here = |a: &App| {
            let e = a.current().unwrap();
            e.file.text.line(e.line_of(e.cursor)).to_string()
        };
        // Two changes in one hunk, then the third.
        let f7 = |a: &mut App| key(a, KeyCode::F(7), KeyModifiers::NONE);
        f7(&mut a);
        assert_eq!(here(&a), "-l2\n");
        f7(&mut a);
        assert_eq!(here(&a), "-l4\n");
        f7(&mut a);
        assert_eq!(here(&a), "-l25\n");
        key(&mut a, KeyCode::F(7), KeyModifiers::SHIFT);
        assert_eq!(here(&a), "-l4\n");
        let screen = shown(&mut a);
        assert!(screen.contains("14 unchanged lines") && screen.contains("change 2 of 3"), "{screen}");
        // To the row of unchanged lines, and open it.
        let fold = a.current().unwrap().file.text.to_string().lines().enumerate().filter(|(_, l)| l.starts_with("@@")).nth(1).unwrap().0;
        a.editor().unwrap().go_to_line(fold, 0);
        keys(&mut a, "<cr>");
        assert_eq!(here(&a), " l8\n");
        let screen = shown(&mut a);
        assert!(!screen.contains("unchanged") && screen.contains("  15   l15"), "{screen}");
        // s stages the last change only, and the tab shows what is left.
        f7(&mut a);
        assert_eq!(here(&a), "-l25\n");
        keys(&mut a, "s");
        let staged = git(&["show", ":a.txt"]);
        assert!(staged.contains("L25\n") && staged.contains("l2\n") && staged.contains("l4\n"), "{staged}");
        let screen = shown(&mut a);
        assert!(screen.contains("2 changes") || screen.contains("of 2"), "{screen}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_paste_searches_in_every_find() {
        use ratatui::crossterm::event::Event;
        let mut a = app("alpha needle\nbeta\nneedle again\n", 0);
        // Find in Project lists the matches at once, not after the next key.
        keys(&mut a, " F");
        a.handle(Event::Paste("needle".into()));
        let p = a.palette.as_ref().unwrap();
        assert_eq!(p.input, "needle");
        assert!(!p.items.is_empty(), "Find in Project found nothing after a paste");
        keys(&mut a, "<esc><esc>");
        // Find in File: the matches are counted.
        keys(&mut a, " f");
        a.handle(Event::Paste("needle".into()));
        assert_eq!(a.find_query, "needle");
        assert!(a.find_status().contains("of 2"), "{}", a.find_status());
        keys(&mut a, "<esc><esc>");
        // Go to File filters by the pasted name.
        keys(&mut a, " p");
        a.handle(Event::Paste("a.rs".into()));
        assert!(a.palette.as_ref().unwrap().items.iter().any(|i| i.label.contains("a.rs")));
    }

    #[test]
    fn space_leader_works_in_source_control() {
        let mut a = app("x\n", 0);
        a.focus = crate::app::Focus::SourceControl;
        keys(&mut a, " ");
        assert_eq!(a.vim.as_ref().unwrap().pending, " ");
        keys(&mut a, "F");
        assert_eq!(a.palette.as_ref().map(|p| p.mode), Some(crate::palette::Mode::Search));
    }

    #[test]
    fn folders_of_the_source_control_tree_open_and_close() {
        let mut a = app("x\n", 0);
        a.focus = crate::app::Focus::SourceControl;
        a.scm.flat = crate::scm::rows(b" M src/a.rs\0 M src/b.rs\0 M top.rs\0");
        a.scm.rebuild();
        let rows = |a: &crate::app::App| a.scm.rows.len();
        assert_eq!(rows(&a), 5);
        // j to src/, h closes it, l opens it, Enter closes it again.
        keys(&mut a, "gg");
        a.scm.selected = 1;
        keys(&mut a, "h");
        assert_eq!(rows(&a), 3);
        keys(&mut a, "l");
        assert_eq!(rows(&a), 5);
        keys(&mut a, "<cr>");
        assert_eq!(rows(&a), 3);
        keys(&mut a, "<cr>");
        // h on a file moves to its folder.
        a.scm.selected = 3;
        keys(&mut a, "h");
        assert_eq!(a.scm.selected, 1);
    }

    #[test]
    fn named_registers_mark_motions_and_gv() {
        let mut a = app("one\ntwo\nthree\nfour\n", 0);
        // "ayy keeps the line in a; a plain yank after it does not touch a.
        keys(&mut a, "\"ayyjyyG\"ap");
        assert_eq!(text(&a), "one\ntwo\nthree\nfour\none\n");
        keys(&mut a, "p");
        assert_eq!(text(&a), "one\ntwo\nthree\nfour\none\ntwo\n");
        // "A appends.
        keys(&mut a, "gg\"Ayy");
        assert_eq!(a.clipboard.paste().0, "two\n");
        a.clipboard.register = Some('a');
        assert_eq!(a.clipboard.paste().0, "one\none\n");
        a.clipboard.register = None;
        // d'a deletes the lines from the cursor to the mark.
        keys(&mut a, "jmajjd'a");
        assert_eq!(text(&a), "one\none\ntwo\n");
        // gv brings back the last selection.
        keys(&mut a, "ggvl<esc>G");
        keys(&mut a, "gvd");
        assert_eq!(text(&a), "e\none\ntwo\n");
    }

    #[test]
    fn more_motions_case_operators_and_replace_mode() {
        let mut a = app("foo bar baz\n  qux  \nline3\n", 8);
        // ge: end of the previous word; g_: last non-blank; |: a column.
        keys(&mut a, "ge");
        assert_eq!(cursor(&a), 6);
        keys(&mut a, "jg_");
        assert_eq!(cursor(&a), 12 + 4);
        keys(&mut a, "k5|");
        assert_eq!(cursor(&a), 4);
        // - and _ go to first non-blanks.
        keys(&mut a, "j0-");
        assert_eq!(cursor(&a), 0);
        keys(&mut a, "2_");
        assert_eq!(cursor(&a), 14);
        // gUiw, g~~, guu.
        keys(&mut a, "gggUiw");
        assert_eq!(text(&a), "FOO bar baz\n  qux  \nline3\n");
        keys(&mut a, "g~~");
        assert_eq!(text(&a), "foo BAR BAZ\n  qux  \nline3\n");
        keys(&mut a, "guu");
        assert_eq!(text(&a), "foo bar baz\n  qux  \nline3\n");
        // R types over, past the end it appends; one undo.
        keys(&mut a, "G0Rxy!!!<esc>");
        assert_eq!(text(&a), "foo bar baz\n  qux  \nxy!!!\n");
        keys(&mut a, "u");
        assert_eq!(text(&a), "foo bar baz\n  qux  \nline3\n");
        // gJ joins without a space.
        keys(&mut a, "gggJ");
        assert_eq!(text(&a), "foo bar baz  qux  \nline3\n");
    }

    #[test]
    fn increment_jumps_and_repeat_substitute() {
        let mut a = app("x = 9;\ny = -3;\nfoo foo\nfoo\n", 0);
        keys(&mut a, "<c-a>");
        assert_eq!(text(&a), "x = 10;\ny = -3;\nfoo foo\nfoo\n");
        keys(&mut a, "j5<c-a>");
        assert_eq!(text(&a), "x = 10;\ny = 2;\nfoo foo\nfoo\n");
        keys(&mut a, "<c-x><c-x><c-x>");
        assert_eq!(text(&a), "x = 10;\ny = -1;\nfoo foo\nfoo\n");
        // G jumps; ⌃o comes back, ⌃i goes again, `` swaps.
        keys(&mut a, "ggG");
        let bottom = cursor(&a);
        keys(&mut a, "<c-o>");
        assert_eq!(cursor(&a), 0);
        keys(&mut a, "<c-i>");
        assert_eq!(cursor(&a), bottom);
        keys(&mut a, "``");
        assert_eq!(cursor(&a), 0);
        // & repeats the last :s on another line.
        keys(&mut a, "jj:s/foo/bar/<cr>j&");
        assert_eq!(text(&a), "x = 10;\ny = -1;\nbar foo\nbar\n");
    }

    #[test]
    fn color_theme_previews_while_moving_and_esc_puts_it_back() {
        let shown = || Some(crate::theme::current_name());
        let mut a = app("x\n", 0);
        a.theme_setting = "one-dark".into();
        crate::theme::set("one-dark");
        keys(&mut a, " C");
        let p = a.palette.as_ref().unwrap();
        assert_eq!(p.mode, crate::palette::Mode::Themes);
        assert_eq!(p.selected_item().unwrap().label, "one-dark");
        // Moving shows the next theme; Esc twice (picker Normal mode, then close) goes back.
        keys(&mut a, "<c-j>");
        assert_eq!(shown(), Some("gruvbox-dark"));
        keys(&mut a, "<esc><esc>");
        assert!(a.palette.is_none());
        assert_eq!(shown(), Some("one-dark"));
        assert_eq!(a.theme_setting, "one-dark");
        // Enter keeps the one shown.
        keys(&mut a, " C<c-j><cr>");
        assert_eq!(a.theme_setting, "gruvbox-dark");
        assert_eq!(shown(), Some("gruvbox-dark"));
        crate::theme::set("dark");
    }

    #[test]
    fn space_slash_toggles_comments() {
        let mut a = app("let a = 1;\nlet b = 2;\nlet c = 3;\n", 0);
        keys(&mut a, " /");
        assert_eq!(text(&a), "// let a = 1;\nlet b = 2;\nlet c = 3;\n");
        keys(&mut a, " /");
        assert_eq!(text(&a), "let a = 1;\nlet b = 2;\nlet c = 3;\n");
        keys(&mut a, "jVj /");
        assert_eq!(text(&a), "let a = 1;\n// let b = 2;\n// let c = 3;\n");
        assert_eq!(a.vim.as_ref().unwrap().mode, Mode::Normal);
    }

    #[test]
    fn colon_commands_write_and_quit() {
        let mut a = app("abc\n", 0);
        keys(&mut a, "x");
        assert!(a.current().unwrap().file.is_dirty());
        // :q asks about unsaved changes, :wq writes and (last tab) quits.
        keys(&mut a, ":q<cr>");
        assert!(!a.quit && a.message.as_deref().unwrap_or("").contains("unsaved: quit again"));
        keys(&mut a, ":wq<cr>");
        let path = a.current().unwrap().file.path.clone().unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "bc\n");
        assert!(a.quit);
        // A line number still goes to the line.
        let mut b = app("1\n2\n3\n", 0);
        keys(&mut b, ":3<cr>");
        assert_eq!(b.current().unwrap().line_of(b.current().unwrap().cursor), 2);
        keys(&mut b, ":q!<cr>");
        assert!(b.quit);
    }

    /// Three files, each with unsaved changes.
    fn three_unsaved() -> App {
        let mut a = app("abc\n", 0);
        keys(&mut a, "x");
        for name in ["b.txt", "c.txt"] {
            let path = a.root.join(name);
            std::fs::write(&path, "abc\n").unwrap();
            a.open(&path);
            keys(&mut a, "x");
        }
        assert_eq!(a.tabs.iter().filter(|e| e.file.is_dirty()).count(), 3);
        a
    }

    #[test]
    fn quitting_again_drops_the_changes_of_every_file_at_once() {
        // Ctrl+Q, :qa and Space Q each ask once, for all three files together.
        for quit in ["<c-q>", ":qa<cr>", " Q"] {
            let mut a = three_unsaved();
            keys(&mut a, quit);
            assert!(!a.quit && a.message.as_deref().unwrap_or("").starts_with("3 unsaved files: quit again"), "{quit}: {:?}", a.message);
            keys(&mut a, quit);
            assert!(a.quit, "{quit}");
        }
        // Asked one way, answered another.
        let mut a = three_unsaved();
        keys(&mut a, "<c-q>:qa<cr>");
        assert!(a.quit);
        // Something else in between: it asks again.
        let mut a = three_unsaved();
        keys(&mut a, "<c-q>l<c-q>");
        assert!(!a.quit);
        keys(&mut a, "<c-q>");
        assert!(a.quit);
    }

    #[test]
    fn closing_again_drops_the_changes_of_that_file_only() {
        for close in [":q<cr>", " q"] {
            let mut a = three_unsaved();
            keys(&mut a, close);
            assert!(a.tabs.len() == 3 && a.message.as_deref().unwrap_or("").contains("unsaved: close again"), "{close}: {:?}", a.message);
            keys(&mut a, close);
            assert_eq!(a.tabs.len(), 2, "{close}");
            // The next file is asked about on its own.
            keys(&mut a, close);
            assert_eq!(a.tabs.len(), 2, "{close}");
        }
    }

    #[test]
    fn save_all_and_quit_never_drops_a_file_it_could_not_save() {
        let mut a = app("abc\n", 0);
        a.run(Action::NewFile);
        keys(&mut a, "ihello<esc>");
        keys(&mut a, ":wqa<cr>");
        keys(&mut a, ":wqa<cr>");
        assert!(!a.quit && a.message.as_deref().unwrap_or("").contains("unsaved: quit again"));
    }

    #[test]
    fn several_terminals_switch_and_close_one_at_a_time() {
        use ratatui::crossterm::event::{Event, KeyEvent, KeyModifiers};
        let ctrl_shift = KeyModifiers::CONTROL | KeyModifiers::SHIFT;
        let mut a = app("x\n", 0);
        a.handle(Event::Key(KeyEvent::new(KeyCode::Char('`'), KeyModifiers::CONTROL)));
        a.handle(Event::Key(KeyEvent::new(KeyCode::Char('`'), ctrl_shift)));
        a.handle(Event::Key(KeyEvent::new(KeyCode::Char('`'), ctrl_shift)));
        assert_eq!((a.terminals.len(), a.terminal_active), (3, 2));
        // ⌃PgDn wraps to the first; ⌃PgUp back to the last.
        a.handle(Event::Key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::CONTROL)));
        assert_eq!(a.terminal_active, 0);
        a.handle(Event::Key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::CONTROL)));
        assert_eq!(a.terminal_active, 2);
        // exit in the middle one closes only its tab.
        a.terminal_active = 1;
        a.terminal().unwrap().write(b"exit\r");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while a.terminals.len() == 3 && std::time::Instant::now() < deadline {
            a.terminal_poll();
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(a.terminals.len(), 2);
        assert!(a.terminal_open);
        a.run(crate::keymap::Action::KillTerminal);
        a.run(crate::keymap::Action::KillTerminal);
        assert!(a.terminals.is_empty() && !a.terminal_open);
        assert!(a.focus == crate::app::Focus::Editor);
    }

    #[test]
    fn ctrl_backtick_opens_the_terminal() {
        use ratatui::crossterm::event::{Event, KeyEvent, KeyModifiers};
        for vim in [false, true] {
            let mut a = app("x\n", 0);
            if !vim {
                a.vim = None;
            }
            a.handle(Event::Key(KeyEvent::new(KeyCode::Char('`'), KeyModifiers::CONTROL)));
            assert!(a.terminal_open, "vim {vim}");
            assert!(a.focus == crate::app::Focus::Terminal);
            a.handle(Event::Key(KeyEvent::new(KeyCode::Char('`'), KeyModifiers::CONTROL)));
            assert!(!a.terminal_open);
        }
    }

    #[test]
    fn inlay_hints_move_with_edits_and_map_columns() {
        let mut a = app("let x = 1;\n", 0);
        let e = a.editor().unwrap();
        // `let x: i32 = 1;` with the hint after x.
        e.inlay = vec![(5, ": i32".into())];
        assert_eq!(e.hint_shift(5), 5);
        assert_eq!(e.hint_shift(4), 0);
        // Screen columns 5..10 are the hint: they map to its position; after it, text again.
        assert_eq!(e.col_without_hints(0, 7), 5);
        assert_eq!(e.col_without_hints(0, 11), 6);
        // Typing in the name moves the hint along.
        keys(&mut a, "4laz<esc>");
        assert_eq!(a.current().unwrap().inlay, vec![(6, ": i32".to_string())]);
        // Deleting across the hint drops it.
        let e = a.editor().unwrap();
        e.replace_range(4, 8, "");
        assert!(e.inlay.is_empty());
    }

    #[test]
    fn the_view_scrolls_sideways_when_inlay_hints_push_the_cursor_past_the_edge() {
        // 16 columns of text, the cursor at its end; a 12-column hint before it.
        let mut a = app("let total = 1234\n", 16);
        let e = a.editor().unwrap();
        e.inlay = vec![(9, ": usize_long".into())];
        // The text alone fits in 20 columns, but with the hint the cursor is at column 28.
        e.reveal_cursor(10, 20);
        assert!(e.scroll_col > 0, "the cursor must stay on screen");
        // Without hints the same line needs no sideways scroll.
        e.inlay.clear();
        e.reveal_cursor(10, 20);
        assert_eq!(e.scroll_col, 0);
    }

    #[test]
    fn wrapped_lines_move_by_row() {
        let mut a = app("abcdefghij\nxy\n", 0);
        let e = a.editor().unwrap();
        e.wrap_width = Some(4);
        assert_eq!(e.rows_of(0), 3);
        assert_eq!(e.rows_of(1), 1);
        // j moves one screen row down within the long line, keeping the column.
        keys(&mut a, "lj");
        assert_eq!(a.current().unwrap().cursor, 5);
        keys(&mut a, "jj");
        assert_eq!(a.current().unwrap().line_of(a.current().unwrap().cursor), 1);
        keys(&mut a, "k");
        assert_eq!(a.current().unwrap().cursor, 9);
    }

    #[test]
    fn folds_hide_lines_and_move_with_edits() {
        let text = "fn a() {\n    one;\n    two;\n}\nfn b() {\n    three;\n}\n";
        let mut a = app(text, 0);
        keys(&mut a, "jza");
        let e = a.current().unwrap();
        assert_eq!(e.folds, vec![(0, 2)]);
        assert_eq!(e.line_of(e.cursor), 0);
        // j steps over the hidden lines.
        keys(&mut a, "j");
        assert_eq!(a.current().unwrap().line_of(a.current().unwrap().cursor), 3);
        assert_eq!(a.current().unwrap().view_lines(10), vec![0, 3, 4, 5, 6, 7]);
        // A line added above moves the fold down.
        keys(&mut a, "ggO// top<esc>");
        assert_eq!(a.current().unwrap().folds, vec![(1, 3)]);
        // zM folds both functions, zR opens all.
        keys(&mut a, "zM");
        assert_eq!(a.current().unwrap().folds, vec![(1, 3), (5, 6)]);
        keys(&mut a, "zR");
        assert!(a.current().unwrap().folds.is_empty());
        // Typing on the shown first line keeps the fold; an edit to a hidden line opens it.
        keys(&mut a, "jzcx");
        assert_eq!(a.current().unwrap().folds, vec![(1, 3)]);
        let e = a.editor().unwrap();
        let hidden = e.line_start(2);
        e.replace_range(hidden, hidden + 1, "");
        assert!(e.folds.is_empty());
    }

    #[test]
    fn the_gutter_arrow_folds_and_unfolds_on_click() {
        use ratatui::crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        let text = "fn a() {\n    one;\n    two;\n}\n";
        let mut a = app(text, 0);
        keys(&mut a, "jj");
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
        term.draw(|f| crate::ui::draw(f, &mut a)).unwrap();
        let g = a.layout.gutter;
        // The arrow is the gutter's first column, as in AstroNvim; the sign is beside the git bar.
        let arrow = g.x;
        assert_eq!(g.width, 3 + 5);
        let symbol = |term: &ratatui::Terminal<ratatui::backend::TestBackend>, row: u16| term.backend().buffer()[(arrow, row)].symbol().to_string();
        // Only the line that opens a region has an arrow.
        assert_eq!(symbol(&term, g.y), "▾");
        assert_eq!(symbol(&term, g.y + 1), " ");
        let click = |a: &mut App, column: u16| {
            a.handle(Event::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column, row: g.y, modifiers: KeyModifiers::NONE }))
        };
        click(&mut a, arrow);
        let e = a.current().unwrap();
        assert_eq!(e.folds, vec![(0, 2)]);
        // The cursor was on a line the fold hides: it moves to the fold's first line.
        assert_eq!(e.line_of(e.cursor), 0);
        assert!(a.breakpoints.values().all(|b| b.is_empty()), "the arrow does not set a breakpoint");
        term.draw(|f| crate::ui::draw(f, &mut a)).unwrap();
        assert_eq!(symbol(&term, g.y), "▸");
        click(&mut a, arrow);
        assert!(a.current().unwrap().folds.is_empty());
        // The number sets a breakpoint; its ● and the arrow show together.
        click(&mut a, g.x + 3);
        assert!(a.current().unwrap().folds.is_empty());
        assert!(a.breakpoints.values().any(|b| b.contains(&0)));
        term.draw(|f| crate::ui::draw(f, &mut a)).unwrap();
        assert_eq!(symbol(&term, g.y), "▾");
        assert_eq!(term.backend().buffer()[(g.right() - 2, g.y)].symbol(), "●");
        // A click on the arrow column of a line with nothing to fold does nothing.
        a.handle(Event::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: arrow, row: g.y + 1, modifiers: KeyModifiers::NONE }));
        assert!(a.current().unwrap().folds.is_empty());
        assert!(!a.breakpoints.values().any(|b| b.contains(&1)));
    }

    #[test]
    fn explorer_moves_with_hjkl() {
        let mut a = app("x\n", 0);
        let root = a.root.clone();
        std::fs::create_dir_all(root.join("dir")).unwrap();
        std::fs::write(root.join("dir/b.rs"), "b\n").unwrap();
        a.explorer.refresh();
        a.focus = crate::app::Focus::Explorer;
        a.explorer.selected = 0;
        let name = |a: &App| a.explorer.rows[a.explorer.selected].name.clone();
        assert_eq!(name(&a), "dir");
        keys(&mut a, "l");
        assert!(a.explorer.is_open(&root.join("dir")));
        keys(&mut a, "j");
        assert_eq!(name(&a), "b.rs");
        keys(&mut a, "h");
        assert_eq!(name(&a), "dir");
        keys(&mut a, "G");
        assert_eq!(name(&a), "a.rs");
        keys(&mut a, "gk");
        assert_eq!(name(&a), "dir");
        keys(&mut a, "jl");
        assert_eq!(a.current().unwrap().file.name(), "b.rs");
    }

    #[test]
    fn question_mark_opens_help_for_here() {
        let mut a = app("a\n", 0);
        keys(&mut a, "?");
        let help = a.help.as_ref().unwrap();
        assert!(help.context[0].starts_with("Vim: Space"));
        let rows = crate::help::rows(&a);
        assert!(rows[0].what.starts_with("Vim: Space"));
        keys(&mut a, "?");
        assert!(a.help.is_none());
    }

    fn cmd(s: &str) -> Command {
        match parse(s) {
            Parsed::Done(c) => c,
            other => panic!("{s}: {other:?}"),
        }
    }

    #[test]
    fn parses_counts_operators_and_objects() {
        assert_eq!(parse("2"), Parsed::Need);
        assert_eq!(parse("d"), Parsed::Need);
        assert_eq!(parse("di"), Parsed::Need);
        assert_eq!(parse("Q"), Parsed::Bad);
        assert_eq!(cmd("3w"), Command { count: Some(3), kind: Kind::Motion(Motion::Word(false)) });
        assert_eq!(cmd("2d3w"), Command { count: Some(6), kind: Kind::Operator('d', Target::Motion(Motion::Word(false))) });
        assert_eq!(cmd("dd").kind, Kind::Operator('d', Target::Line));
        assert_eq!(cmd("ci\"").kind, Kind::Operator('c', Target::Object(true, '"')));
        assert_eq!(cmd("dt)").kind, Kind::Operator('d', Target::Motion(Motion::Find('t', ')'))));
        assert_eq!(cmd("gg").kind, Kind::Motion(Motion::Top));
        assert_eq!(cmd("dgg").kind, Kind::Operator('d', Target::Motion(Motion::Top)));
        assert_eq!(cmd("gcc").kind, Kind::Operator('g', Target::Line));
        assert_eq!(cmd(" p").kind, Kind::Leader('p'));
        assert_eq!(cmd("0").kind, Kind::Motion(Motion::LineStart));
        assert_eq!(cmd("10j").count, Some(10));
    }

    /// An app with a.rs open and b.rs, c.rs beside it, and Go to File listed.
    fn picker_app() -> App {
        let mut a = app("fn a() {}\n", 0);
        for name in ["b.rs", "cc.rs"] {
            std::fs::write(a.root.join(name), "fn x() {}\n").unwrap();
        }
        keys(&mut a, " p");
        assert_eq!(a.palette.as_ref().unwrap().mode, crate::palette::Mode::Files);
        a
    }

    fn selected(a: &App) -> usize {
        a.palette.as_ref().unwrap().selected
    }

    #[test]
    fn ctrl_j_k_n_p_move_in_a_picker() {
        let mut a = picker_app();
        assert_eq!(selected(&a), 0);
        keys(&mut a, "<c-j>");
        assert_eq!(selected(&a), 1);
        keys(&mut a, "<c-n>");
        assert_eq!(selected(&a), 2);
        keys(&mut a, "<c-k>");
        assert_eq!(selected(&a), 1);
        keys(&mut a, "<c-p>");
        assert_eq!(selected(&a), 0);
        // Letters still filter the list.
        keys(&mut a, "jk");
        assert_eq!(a.palette.as_ref().unwrap().input, "jk");
        assert!(!a.palette.as_ref().unwrap().normal);
    }

    #[test]
    fn picker_normal_mode_moves_with_hjkl_keys() {
        let mut a = picker_app();
        keys(&mut a, "<esc>");
        assert!(a.palette.as_ref().unwrap().normal);
        // In Normal mode letters move instead of typing.
        keys(&mut a, "j");
        assert_eq!(selected(&a), 1);
        keys(&mut a, "jk");
        assert_eq!(selected(&a), 1);
        assert_eq!(a.palette.as_ref().unwrap().input, "");
        keys(&mut a, "G");
        let last = a.palette.as_ref().unwrap().matches.len() - 1;
        assert_eq!(selected(&a), last);
        keys(&mut a, "g");
        assert_eq!(selected(&a), last);
        keys(&mut a, "g");
        assert_eq!(selected(&a), 0);
        // i goes back to typing.
        keys(&mut a, "i");
        assert!(!a.palette.as_ref().unwrap().normal);
        keys(&mut a, "b");
        assert_eq!(a.palette.as_ref().unwrap().input, "b");
        // Esc, then Enter opens the selected file.
        keys(&mut a, "<esc><cr>");
        assert!(a.palette.is_none());
        assert_eq!(a.current().unwrap().file.name(), "b.rs");
    }

    #[test]
    fn picker_second_esc_or_q_closes() {
        let mut a = picker_app();
        keys(&mut a, "<esc>");
        assert!(a.palette.is_some());
        keys(&mut a, "<esc>");
        assert!(a.palette.is_none());
        let mut a = picker_app();
        keys(&mut a, "<esc>q");
        assert!(a.palette.is_none());
    }

    #[test]
    fn picker_esc_closes_at_once_without_vim_mode() {
        let mut a = picker_app();
        a.vim = None;
        keys(&mut a, "<esc>");
        assert!(a.palette.is_none());
    }

    #[test]
    fn buffers_picker_lists_open_tabs_and_marks_the_current() {
        let mut a = app("fn a() {}\n", 0);
        let b = a.root.join("b.rs");
        std::fs::write(&b, "fn b() {}\n").unwrap();
        a.open(&b);
        keys(&mut a, " b");
        let p = a.palette.as_ref().unwrap();
        assert_eq!(p.mode, crate::palette::Mode::Buffers);
        let labels: Vec<&str> = p.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, ["a.rs", "b.rs"]);
        assert!(p.items[1].detail.contains("current"));
        assert!(!p.items[0].detail.contains("current"));
        // Fuzzy filter, then Enter switches to the tab.
        keys(&mut a, "a.<cr>");
        assert!(a.palette.is_none());
        assert_eq!(a.current().unwrap().file.name(), "a.rs");
    }

    #[test]
    fn leader_comma_is_settings_and_bang_reruns() {
        assert_eq!(leader_action(','), Some(Action::OpenSettings));
        assert_eq!(leader_action('!'), Some(Action::RerunTest));
        // Go to Open Editor stays on Space b.
        assert_eq!(leader_action('b'), Some(Action::GoToOpenEditor));
        let (_, rows) = follow_ups(" ").unwrap();
        assert!(rows.iter().any(|(k, _)| k == ","));
        assert!(rows.iter().any(|(k, _)| k == "!"));
    }

    #[test]
    fn wide_picker_draws_a_preview_and_narrow_does_not() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut a = picker_app();
        keys(&mut a, "b.rs");
        let render = |a: &mut App, w: u16| {
            let mut term = Terminal::new(TestBackend::new(w, 30)).unwrap();
            term.draw(|f| crate::ui::draw(f, a)).unwrap();
            let buf = term.backend().buffer().clone();
            (0..30).map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>().join("\n")
        };
        let wide = render(&mut a, 130);
        assert!(wide.contains("fn x() {}"), "{wide}");
        let narrow = render(&mut a, 90);
        assert!(!narrow.contains("fn x() {}"));
        // The list rows stay clickable: the list rect is set.
        assert!(a.layout.palette_list.height > 0);
    }

    /// Gives the file a diagnostic (no server needed): line/col to line/col.
    fn diag(app: &mut App, from: (u64, u64), to: (u64, u64), severity: u8, message: &str) {
        let path = app.current().unwrap().file.path.clone().unwrap();
        let raw = serde_json::json!({ "severity": severity, "message": message, "source": "rustc", "code": "E0308" });
        app.lsp.diagnostics.entry(path).or_default().push(crate::lsp::Diagnostic {
            start: serde_json::json!({ "line": from.0, "character": from.1 }),
            end: serde_json::json!({ "line": to.0, "character": to.1 }),
            severity,
            message: message.into(),
            raw,
        });
    }

    /// Five lines "aaaa", "bbbb", ... with a warning on line 1, an error on line 2 and an
    /// error on line 4; the diagnostics start at chars 6, 10 and 22.
    fn diagnosed() -> App {
        let mut a = app("aaaa\nbbbb\ncccc\ndddd\neeee\n", 0);
        diag(&mut a, (1, 1), (1, 3), 2, "warn b");
        diag(&mut a, (2, 0), (2, 2), 1, "err c");
        diag(&mut a, (4, 2), (4, 4), 1, "err e\nmore");
        a
    }

    #[test]
    fn bracket_d_jumps_wraps_and_counts() {
        let mut a = diagnosed();
        keys(&mut a, "]d");
        assert_eq!(cursor(&a), 6);
        assert_eq!(a.message.as_deref(), Some("warning: warn b"));
        keys(&mut a, "]d");
        assert_eq!(cursor(&a), 10);
        keys(&mut a, "]d");
        assert_eq!(cursor(&a), 22);
        assert_eq!(a.message.as_deref(), Some("error: err e"));
        // Past the last one it wraps to the first.
        keys(&mut a, "]d");
        assert_eq!(cursor(&a), 6);
        keys(&mut a, "[d");
        assert_eq!(cursor(&a), 22);
        keys(&mut a, "[d");
        assert_eq!(cursor(&a), 10);
        keys(&mut a, "2[d");
        assert_eq!(cursor(&a), 22);
        keys(&mut a, "2]d");
        assert_eq!(cursor(&a), 10);
        keys(&mut a, "3]d");
        assert_eq!(cursor(&a), 10);
    }

    #[test]
    fn bracket_e_skips_warnings() {
        let mut a = diagnosed();
        keys(&mut a, "]e");
        assert_eq!(cursor(&a), 10);
        keys(&mut a, "]e");
        assert_eq!(cursor(&a), 22);
        keys(&mut a, "]e");
        assert_eq!(cursor(&a), 10);
        keys(&mut a, "[e");
        assert_eq!(cursor(&a), 22);
        keys(&mut a, "2[e");
        assert_eq!(cursor(&a), 22);
        let mut none = app("x\n", 0);
        keys(&mut none, "]d");
        assert_eq!(none.message.as_deref(), Some("No diagnostics in this file"));
    }

    #[test]
    fn diagnostic_popup_lists_the_cursor_line() {
        let mut a = diagnosed();
        keys(&mut a, "jjgl");
        let popup = a.popup.as_ref().expect("popup");
        assert_eq!(popup.title, "Diagnostics");
        assert_eq!(popup.text, "**Error** rustc E0308\nerr c");
        // A clean line says so.
        a.popup = None;
        keys(&mut a, "jgl");
        assert!(a.popup.is_none());
        assert_eq!(a.message.as_deref(), Some("No diagnostics on this line"));
    }

    #[test]
    fn hover_puts_line_diagnostics_above_its_text() {
        let mut a = diagnosed();
        keys(&mut a, "j");
        let text = a.with_line_diagnostics("fn b()".into());
        assert_eq!(text, "**Warning** rustc E0308\nwarn b\n\n---\n\nfn b()");
        keys(&mut a, "jj");
        assert_eq!(a.with_line_diagnostics("fn d()".into()), "fn d()");
    }

    #[test]
    fn diagnostics_text_leaves_out_missing_source_and_code() {
        use crate::language::{LineDiagnostic, diagnostics_text};
        let list = [
            LineDiagnostic { severity: 1, source: None, code: None, message: "bad\nsecond line".into() },
            LineDiagnostic { severity: 3, source: Some("gopls".into()), code: None, message: "note".into() },
        ];
        assert_eq!(diagnostics_text(&list), "**Error**\nbad\nsecond line\n\n**Info** gopls\nnote");
    }

    /// An App on a.rs in a temp git repo whose HEAD holds `base`; the file on disk holds `now`.
    fn git_app(base: &str, now: &str) -> (App, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("codeos-hunk-{}-{}", std::process::id(), rand_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        run(&["init", "-q"]);
        run(&["config", "user.name", "t"]);
        run(&["config", "user.email", "t@example.com"]);
        std::fs::write(dir.join("a.rs"), base).unwrap();
        run(&["add", "a.rs"]);
        run(&["commit", "-q", "-m", "base"]);
        std::fs::write(dir.join("a.rs"), now).unwrap();
        let config = Config { icons: Icons::None, vim: true, lsp: Default::default(), problems: Vec::new(), format_on_save: false, theme: "dark".into(), wrap: false, inlay_hints: true, transparent: false, relative_numbers: false, inline_diagnostics: true, highlight_references: true, semantic_highlighting: true, sticky_scroll: true, test_lens: true, spell: crate::spell::Scope::Markdown, persistent_undo: true, quality: Default::default(), markdown_viewer: Vec::new() };
        let mut app = App::new(dir.clone(), Some(dir.join("a.rs")), Keymap::defaults(), Vec::new(), config);
        app.clipboard = crate::clipboard::Clipboard::memory();
        (app, dir)
    }

    fn line(app: &App) -> usize {
        let e = app.current().unwrap();
        e.line_of(e.cursor)
    }

    /// A repo whose a.rs is BASE (committed, unchanged here), and a worktree `agent` on a
    /// branch of the same name that changed lines 2 and 5 (one committed, one not) and added
    /// new.txt (untracked).
    const LONG: &str = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\n";

    fn review_app() -> (App, std::path::PathBuf) {
        let (mut a, dir) = git_app(LONG, LONG);
        let run = |d: &std::path::Path, args: &[&str]| {
            let out = std::process::Command::new("git").arg("-C").arg(d).args(args).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        let wt = dir.join("wt");
        run(&dir, &["worktree", "add", "-q", "-b", "agent", wt.to_str().unwrap()]);
        std::fs::write(wt.join("a.rs"), LONG.replace("b\n", "B\n")).unwrap();
        run(&wt, &["commit", "-qam", "agent: B"]);
        std::fs::write(wt.join("a.rs"), LONG.replace("b\n", "B\n").replace("j\n", "J\n")).unwrap();
        std::fs::write(wt.join("new.txt"), "hello\n").unwrap();
        // The worktree folder is not part of the main checkout's changes.
        std::fs::write(dir.join(".git/info/exclude"), "wt/\n").unwrap();
        a.git.top = Some(std::fs::canonicalize(&dir).unwrap());
        (a, dir)
    }

    #[test]
    fn review_lists_the_worktree_and_accepts_or_rejects_hunks() {
        let (mut a, dir) = review_app();
        keys(&mut a, " A");
        let p = a.palette.as_ref().unwrap();
        assert_eq!(p.mode, crate::palette::Mode::Review);
        assert_eq!(p.items.len(), 1);
        assert_eq!(p.items[0].label, "agent");
        assert!(p.items[0].detail.contains("1 commits"), "{}", p.items[0].detail);
        keys(&mut a, "<cr>");
        assert_eq!(a.current().unwrap().file.review_of.as_deref(), Some("agent"));
        let view = text(&a);
        assert!(view.contains("# 3 hunks in 2 files."), "{view}");
        // spec: diff-view.AC-007
        // Enter on the lines between two hunks opens nothing here.
        let (first, second) = (a.current().unwrap().line_of(a.current().unwrap().cursor), view.lines().enumerate().filter(|(_, l)| l.starts_with("@@")).nth(1).unwrap().0);
        a.editor().unwrap().go_to_line(second, 0);
        keys(&mut a, "<cr>");
        assert_eq!(text(&a), view);
        assert!(a.message.as_deref().unwrap().contains("shows the changes only"), "{:?}", a.message);
        a.editor().unwrap().go_to_line(first, 0);
        // The cursor starts on the first hunk (+B); a takes it into this checkout.
        keys(&mut a, "a");
        assert_eq!(std::fs::read_to_string(dir.join("a.rs")).unwrap(), LONG.replace("b\n", "B\n"));
        assert!(text(&a).contains("# 2 hunks in 2 files."), "{}", text(&a));
        assert!(!text(&a).contains("+B"));
        // The cursor is on the next hunk now; x hides it (+J) without touching any file.
        keys(&mut a, "x");
        assert!(!text(&a).contains("+J"));
        assert_eq!(std::fs::read_to_string(dir.join("wt/a.rs")).unwrap(), LONG.replace("b\n", "B\n").replace("j\n", "J\n"));
        // A takes the untracked file whole.
        keys(&mut a, "A");
        assert_eq!(std::fs::read_to_string(dir.join("new.txt")).unwrap(), "hello\n");
        assert!(text(&a).contains("Nothing left to review"), "{}", text(&a));
        // r reads it again; decided hunks stay hidden.
        keys(&mut a, "r");
        assert!(text(&a).contains("Nothing left to review"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn all_commands_shows_the_vim_key_in_vim_mode() {
        let mut a = app("x\n", 0);
        a.run(Action::CommandPalette);
        let p = a.palette.as_ref().unwrap();
        let key = |label: &str| p.items.iter().find(|i| i.label == label).map(|i| i.detail.clone()).unwrap();
        assert_eq!(p.mode.title(), "All Commands");
        assert_eq!(key("Toggle Fold"), "za");
        assert_eq!(key("Fold All"), "zM");
        assert_eq!(key("Go to File..."), "Space p");
    }

    #[test]
    fn review_keys_wait_for_pending_vim_keys() {
        let (mut a, dir) = review_app();
        keys(&mut a, " A<cr>");
        // fa is a find, not an accept.
        keys(&mut a, "gg");
        keys(&mut a, "fa");
        assert_eq!(std::fs::read_to_string(dir.join("a.rs")).unwrap(), LONG);
        std::fs::remove_dir_all(dir).ok();
    }

    const BASE: &str = "a\nb\nc\nd\ne\nf\n";
    const NOW: &str = "a\nB\nc\nd\nE\nf\n";

    #[test]
    fn bracket_c_jumps_between_hunks() {
        let (mut a, dir) = git_app(BASE, NOW);
        keys(&mut a, "]c");
        assert_eq!(line(&a), 1);
        assert_eq!(a.message.as_deref(), Some("Change 1 of 2"));
        keys(&mut a, "]c");
        assert_eq!(line(&a), 4);
        keys(&mut a, "]c");
        assert_eq!(line(&a), 1, "wraps");
        keys(&mut a, "[c");
        assert_eq!(line(&a), 4, "wraps back");
        keys(&mut a, "[c");
        assert_eq!(line(&a), 1);
        keys(&mut a, "gg2]c");
        assert_eq!(line(&a), 4, "a count steps over hunks");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn preview_hunk_shows_the_diff() {
        let (mut a, dir) = git_app(BASE, NOW);
        keys(&mut a, "j");
        keys(&mut a, " i");
        let p = a.popup.as_ref().expect("a popup");
        assert!(p.diff);
        assert_eq!(p.text, "@@ -2 +2 @@\n-b\n+B\n");
        keys(&mut a, "<esc>gg");
        keys(&mut a, " i");
        assert!(a.popup.is_none());
        assert_eq!(a.message.as_deref(), Some("The cursor is not in a changed hunk"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn stage_hunk_writes_the_index_and_clears_the_marks() {
        let (mut a, dir) = git_app(BASE, NOW);
        keys(&mut a, "j S");
        let cached = std::process::Command::new("git").arg("-C").arg(&dir).args(["diff", "--cached", "-U0"]).output().unwrap();
        let cached = String::from_utf8_lossy(&cached.stdout).into_owned();
        assert!(cached.contains("@@ -2 +2 @@") && cached.contains("-b\n+B\n"), "{cached}");
        assert!(!cached.contains("+E"), "only the hunk under the cursor: {cached}");
        // The file on disk is untouched, and the gutter no longer marks the staged line.
        assert_eq!(std::fs::read_to_string(dir.join("a.rs")).unwrap(), NOW);
        let (path, rev, rope) = {
            let e = a.current().unwrap();
            (e.file.path.clone().unwrap(), e.file.revision(), e.file.text.clone())
        };
        let marks = a.git.marks(&path, rev, &rope).unwrap().to_vec();
        assert_eq!(marks[1], None);
        assert_eq!(marks[4], Some(crate::git::Mark::Modified));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn reset_hunk_restores_the_line_in_one_undo_step() {
        let (mut a, dir) = git_app(BASE, NOW);
        keys(&mut a, "jjjj U");
        assert_eq!(text(&a), "a\nB\nc\nd\ne\nf\n");
        assert_eq!(std::fs::read_to_string(dir.join("a.rs")).unwrap(), NOW, "disk is not touched");
        keys(&mut a, "u");
        assert_eq!(text(&a), NOW);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn reset_hunk_brings_back_deleted_lines() {
        let (mut a, dir) = git_app(BASE, "a\nb\nf\n");
        keys(&mut a, "jj U");
        assert_eq!(text(&a), BASE);
        keys(&mut a, "u");
        assert_eq!(text(&a), "a\nb\nf\n");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn surround_parses_ys_cs_ds() {
        assert_eq!(parse("ys"), Parsed::Need);
        assert_eq!(parse("ysiw"), Parsed::Need);
        assert_eq!(cmd("ysiw)").kind, Kind::Ys(Target::Object(true, 'w'), ')'));
        assert_eq!(cmd("ys$\"").kind, Kind::Ys(Target::Motion(Motion::LineEnd), '"'));
        assert_eq!(cmd("yss(").kind, Kind::Ys(Target::Line, '('));
        assert_eq!(cmd("cs\"'").kind, Kind::Cs('"', '\''));
        assert_eq!(cmd("ds(").kind, Kind::Ds('('));
        assert_eq!(parse_visual("S"), Parsed::Need);
        assert_eq!(parse_visual("S)"), Parsed::Done(Command { count: None, kind: Kind::VisualS(')') }));
    }

    #[test]
    fn ys_surrounds_a_motion_or_object() {
        let mut a = app("word here", 2);
        keys(&mut a, "ysiw)");
        assert_eq!(text(&a), "(word) here");
        assert_eq!(cursor(&a), 0);
        let mut a = app("word here", 2);
        keys(&mut a, "ysiw(");
        assert_eq!(text(&a), "( word ) here");
        let mut a = app("word here", 0);
        keys(&mut a, "ysiw\"");
        assert_eq!(text(&a), "\"word\" here");
        for (k, want) in [("b", "(word)"), ("]", "[word]"), ("[", "[ word ]"), ("r", "[word]"), ("B", "{word}"), ("{", "{ word }"), ("a", "<word>"), ("`", "`word`")] {
            let mut a = app("word", 1);
            keys(&mut a, &format!("ysiw{k}"));
            assert_eq!(text(&a), want, "ysiw{k}");
        }
        let mut a = app("ab cd", 3);
        keys(&mut a, "ys$\"");
        assert_eq!(text(&a), "ab \"cd\"");
        // A motion that lands on a word: ysw takes the word, like cw.
        let mut a = app("foo bar", 0);
        keys(&mut a, "ysw)");
        assert_eq!(text(&a), "(foo) bar");
    }

    #[test]
    fn yss_surrounds_the_line_without_its_indent() {
        let mut a = app("    foo bar\nnext\n", 6);
        keys(&mut a, "yss)");
        assert_eq!(text(&a), "    (foo bar)\nnext\n");
        keys(&mut a, "u");
        assert_eq!(text(&a), "    foo bar\nnext\n");
        let mut a = app("foo\n", 0);
        keys(&mut a, "yss{");
        assert_eq!(text(&a), "{ foo }\n");
    }

    #[test]
    fn cs_and_ds_change_and_delete_surroundings() {
        let mut a = app("say \"hi\" now", 6);
        keys(&mut a, "cs\"'");
        assert_eq!(text(&a), "say 'hi' now");
        let mut a = app("f(hi)", 3);
        keys(&mut a, "cs(]");
        assert_eq!(text(&a), "f[hi]");
        let mut a = app("f(hi)", 3);
        keys(&mut a, "cs([");
        assert_eq!(text(&a), "f[ hi ]");
        // An opening bracket as the old one trims the space inside; a closing one keeps it.
        let mut a = app("( hi )", 3);
        keys(&mut a, "cs(]");
        assert_eq!(text(&a), "[hi]");
        let mut a = app("( hi )", 3);
        keys(&mut a, "cs)]");
        assert_eq!(text(&a), "[ hi ]");
        let mut a = app("( hi )", 3);
        keys(&mut a, "ds(");
        assert_eq!(text(&a), "hi");
        let mut a = app("( hi )", 3);
        keys(&mut a, "ds)");
        assert_eq!(text(&a), " hi ");
        let mut a = app("x = \"hi\";", 5);
        keys(&mut a, "ds\"");
        assert_eq!(text(&a), "x = hi;");
        assert_eq!(cursor(&a), 4);
        keys(&mut a, "u");
        assert_eq!(text(&a), "x = \"hi\";");
        // Nothing to surround: no change.
        let mut a = app("plain", 1);
        keys(&mut a, "ds(");
        assert_eq!(text(&a), "plain");
    }

    #[test]
    fn visual_s_surrounds_the_selection() {
        let mut a = app("word x", 0);
        keys(&mut a, "viwS)");
        assert_eq!(text(&a), "(word) x");
        assert_eq!(a.vim.as_ref().unwrap().mode, Mode::Normal);
        let mut a = app("word x", 0);
        keys(&mut a, "viwS(");
        assert_eq!(text(&a), "( word ) x");
        let mut a = app("  foo\nbar\nbaz\n", 2);
        keys(&mut a, "VjS)");
        assert_eq!(text(&a), "  (\n  foo\nbar\n  )\nbaz\n");
        keys(&mut a, "u");
        assert_eq!(text(&a), "  foo\nbar\nbaz\n");
    }

    #[test]
    fn dot_repeats_a_surround() {
        let mut a = app("foo bar", 1);
        keys(&mut a, "ysiw)$.");
        assert_eq!(text(&a), "(foo) (bar)");
        let mut a = app("\"a\" \"b\"", 1);
        keys(&mut a, "cs\"'");
        keys(&mut a, "4l.");
        assert_eq!(text(&a), "'a' 'b'");
        let mut a = app("(a) (b)", 1);
        keys(&mut a, "ds(");
        keys(&mut a, "w.");
        assert_eq!(text(&a), "a b");
    }

    #[test]
    fn dot_repeats_visual_changes() {
        let mut a = app("abcdef", 0);
        keys(&mut a, "vld.");
        assert_eq!(text(&a), "ef");
        let mut a = app("1\n2\n3\n4\n5\n6\n", 0);
        keys(&mut a, "Vjd.");
        assert_eq!(text(&a), "5\n6\n");
        let mut a = app("a\nb\nc\nd\n", 0);
        keys(&mut a, "Vj>2j.");
        let lines: Vec<String> = text(&a).lines().map(String::from).collect();
        assert!(lines[0].starts_with(' ') && lines[1].starts_with(' ') && lines[2].starts_with(' ') && lines[3].starts_with(' '), "{lines:?}");
        assert_eq!(lines, ["    a", "    b", "    c", "    d"]);
        let mut a = app("abc def ghi", 0);
        keys(&mut a, "vecX<esc>w.");
        assert_eq!(text(&a), "X X ghi");
        let mut a = app("abcd\nefgh\nijkl\nmnop\n", 0);
        keys(&mut a, "<c-v>jld2j.");
        assert_eq!(text(&a), "cd\ngh\nkl\nop\n");
        let mut a = app("abc def", 0);
        keys(&mut a, "vlUw.");
        assert_eq!(text(&a), "ABc DEf");
        // A Visual yank is not a change: . still repeats the last one.
        let mut a = app("abcdef", 0);
        keys(&mut a, "vld");
        keys(&mut a, "vy.");
        assert_eq!(text(&a), "ef");
    }

    #[test]
    fn tag_objects_pick_the_nearest_enclosing_pair() {
        let src = "<div><p>hi</p><p>yo</p></div>";
        let mut a = app(src, 8);
        keys(&mut a, "dit");
        assert_eq!(text(&a), "<div><p></p><p>yo</p></div>");
        let mut a = app(src, 8);
        keys(&mut a, "dat");
        assert_eq!(text(&a), "<div><p>yo</p></div>");
        // On the tag itself, and out in the outer one.
        let mut a = app(src, 1);
        keys(&mut a, "dit");
        assert_eq!(text(&a), "<div></div>");
        // Same names nest.
        let mut a = app("<a><a>x</a></a>", 6);
        keys(&mut a, "dit");
        assert_eq!(text(&a), "<a><a></a></a>");
        let mut a = app("<a><a>x</a></a>", 1);
        keys(&mut a, "dit");
        assert_eq!(text(&a), "<a></a>");
        // Attributes with > in them, and self-closing tags inside.
        let mut a = app("<div class=\"a>b\"><br/>x</div>", 22);
        keys(&mut a, "dit");
        assert_eq!(text(&a), "<div class=\"a>b\"></div>");
        let mut a = app("<Foo bar={a > b}>x</Foo>", 18);
        keys(&mut a, "cit");
        keys(&mut a, "y<esc>");
        assert_eq!(text(&a), "<Foo bar={a > b}>y</Foo>");
        // Outside any tag: nothing happens.
        let mut a = app("plain <b>x</b>", 1);
        keys(&mut a, "dit");
        assert_eq!(text(&a), "plain <b>x</b>");
        // Visual it.
        let mut a = app("<b>hello</b>", 5);
        keys(&mut a, "vitd");
        assert_eq!(text(&a), "<b></b>");
    }

    #[test]
    fn ds_and_cs_work_on_tags() {
        let mut a = app("<b>hi</b> x", 4);
        keys(&mut a, "dst");
        assert_eq!(text(&a), "hi x");
        let mut a = app("<b class=\"k\">hi</b>", 15);
        keys(&mut a, "cst\"");
        assert_eq!(text(&a), "\"hi\"");
        let mut a = app("<ul><li>a</li></ul>", 9);
        keys(&mut a, "dst");
        assert_eq!(text(&a), "<ul>a</ul>");
    }

    #[test]
    fn gp_and_gp_leave_the_cursor_after_the_paste() {
        let mut a = app("ab\ncd\n", 0);
        keys(&mut a, "yygp");
        assert_eq!(text(&a), "ab\nab\ncd\n");
        assert_eq!(cursor(&a), 6);
        let mut a = app("ab\ncd\n", 3);
        keys(&mut a, "yygP");
        assert_eq!(text(&a), "ab\ncd\ncd\n");
        assert_eq!(cursor(&a), 6);
        let mut a = app("ab\ncd\n", 0);
        keys(&mut a, "yy2gp");
        assert_eq!(text(&a), "ab\nab\nab\ncd\n");
        assert_eq!(cursor(&a), 9);
        let mut a = app("abc", 0);
        keys(&mut a, "ylgp");
        assert_eq!(text(&a), "aabc");
        assert_eq!(cursor(&a), 2);
        let mut a = app("abc", 1);
        keys(&mut a, "ylgP");
        assert_eq!(text(&a), "abbc");
        assert_eq!(cursor(&a), 2);
        // p and P are unchanged.
        let mut a = app("abc", 0);
        keys(&mut a, "ylp");
        assert_eq!(cursor(&a), 1);
        // gp repeats with the dot.
        let mut a = app("ab\ncd\n", 0);
        keys(&mut a, "yygp.");
        assert_eq!(text(&a), "ab\nab\ncd\nab\n");
    }

    // ---- ex commands ----------------------------------------------------------------

    const FIVE: &str = "one\ntwo\nthree\nfour\nfive\n";

    #[test]
    fn ex_ranges_number_dot_dollar_percent_and_offsets() {
        let mut a = app(FIVE, 0);
        keys(&mut a, ":2,3d<cr>");
        assert_eq!(text(&a), "one\nfour\nfive\n");
        keys(&mut a, ":$d<cr>");
        assert_eq!(text(&a), "one\nfour\n");
        keys(&mut a, ":%d<cr>");
        assert_eq!(text(&a), "");
        let mut a = app(FIVE, 4);
        keys(&mut a, ":.,+1d<cr>");
        assert_eq!(text(&a), "one\nfour\nfive\n");
        // Offsets count from the cursor, which sits on line 2 now.
        keys(&mut a, ":+d<cr>");
        assert_eq!(text(&a), "one\nfour\n");
        keys(&mut a, ":-1d<cr>");
        assert_eq!(text(&a), "four\n");
        // Out of range, and a backwards range.
        keys(&mut a, ":9d<cr>");
        assert_eq!(a.message.as_deref(), Some("E16: Invalid range"));
        assert_eq!(text(&a), "four\n");
        let mut a = app(FIVE, 0);
        keys(&mut a, ":3,2d<cr>");
        assert_eq!(text(&a), "one\nfour\nfive\n");
    }

    #[test]
    fn ex_ranges_with_marks_search_and_semicolon() {
        let mut a = app(FIVE, 0);
        keys(&mut a, "jmajjmbgg:'a,'bd<cr>");
        assert_eq!(text(&a), "one\nfive\n");
        let mut a = app(FIVE, 0);
        keys(&mut a, ":/thr/d<cr>");
        assert_eq!(text(&a), "one\ntwo\nfour\nfive\n");
        keys(&mut a, ":/zzz/d<cr>");
        assert_eq!(a.message.as_deref(), Some("E486: Pattern not found: zzz"));
        keys(&mut a, ":'z,$d<cr>");
        assert_eq!(a.message.as_deref(), Some("E20: Mark not set"));
        let mut a = app(FIVE, 0);
        keys(&mut a, ":2;+1d<cr>");
        assert_eq!(text(&a), "one\nfour\nfive\n");
        keys(&mut a, ":2,/five/d<cr>");
        assert_eq!(text(&a), "one\n");
    }

    #[test]
    fn ex_visual_colon_opens_the_prompt_with_the_selection_range() {
        let mut a = app(FIVE, 0);
        keys(&mut a, "jVj:");
        assert_eq!(a.palette.as_ref().unwrap().input, ":'<,'>");
        keys(&mut a, "d<cr>");
        assert_eq!(text(&a), "one\nfour\nfive\n");
        // '< and '> stay set for later commands, line-wise even after a characterwise select.
        let mut a = app(FIVE, 0);
        keys(&mut a, "jlvjl<esc>:'<,'>s/o/0/<cr>");
        assert_eq!(text(&a), "one\ntw0\nthree\nfour\nfive\n");
        keys(&mut a, ":'<,'>d<cr>");
        assert_eq!(text(&a), "one\nfour\nfive\n");
    }

    #[test]
    fn ex_delete_is_one_undo_step_and_fills_the_register() {
        let mut a = app(FIVE, 0);
        keys(&mut a, ":2,4d<cr>");
        assert_eq!(text(&a), "one\nfive\n");
        assert_eq!(a.clipboard.paste().0, "two\nthree\nfour\n");
        assert_eq!(a.current().unwrap().line_of(cursor(&a)), 1);
        keys(&mut a, "u");
        assert_eq!(text(&a), FIVE);
        keys(&mut a, ":delete<cr>");
        assert_eq!(text(&a), "two\nthree\nfour\nfive\n");
        keys(&mut a, ":d 2<cr>");
        assert_eq!(text(&a), "four\nfive\n");
        assert_eq!(a.message, None);
        // A file with no final line break.
        let mut a = app("a\nb", 0);
        keys(&mut a, ":$d<cr>");
        assert_eq!(text(&a), "a");
        keys(&mut a, ":d<cr>");
        assert_eq!(text(&a), "");
    }

    #[test]
    fn ex_move_puts_lines_after_the_address() {
        let mut a = app(FIVE, 0);
        keys(&mut a, ":m$<cr>");
        assert_eq!(text(&a), "two\nthree\nfour\nfive\none\n");
        assert_eq!(a.current().unwrap().line_of(cursor(&a)), 4);
        keys(&mut a, "u");
        assert_eq!(text(&a), FIVE);
        keys(&mut a, ":$m0<cr>");
        assert_eq!(text(&a), "five\none\ntwo\nthree\nfour\n");
        keys(&mut a, ":m+1<cr>");
        assert_eq!(text(&a), "one\nfive\ntwo\nthree\nfour\n");
        keys(&mut a, ":2,3m4<cr>");
        assert_eq!(text(&a), "one\nthree\nfive\ntwo\nfour\n");
        keys(&mut a, ":2,3m2<cr>");
        assert_eq!(a.message.as_deref(), Some("E134: Cannot move a range of lines into itself"));
        keys(&mut a, ":m<cr>");
        assert_eq!(a.message.as_deref(), Some("E471: Argument required"));
        keys(&mut a, ":m99<cr>");
        assert_eq!(a.message.as_deref(), Some("E16: Invalid range"));
        // No final line break at the end: still lines.
        let mut b = app("a\nb\nc", 0);
        keys(&mut b, ":1m$<cr>");
        assert_eq!(text(&b), "b\nc\na");
        keys(&mut b, ":$m0<cr>");
        assert_eq!(text(&b), "a\nb\nc");
    }

    #[test]
    fn ex_copy_and_yank() {
        let mut a = app(FIVE, 0);
        keys(&mut a, ":t.<cr>");
        assert_eq!(text(&a), "one\none\ntwo\nthree\nfour\nfive\n");
        assert_eq!(a.current().unwrap().line_of(cursor(&a)), 1);
        keys(&mut a, "u:2,3co0<cr>");
        assert_eq!(text(&a), "two\nthree\none\ntwo\nthree\nfour\nfive\n");
        keys(&mut a, "u:1t$<cr>");
        assert_eq!(text(&a), "one\ntwo\nthree\nfour\nfive\none\n");
        assert_eq!(a.current().unwrap().line_of(cursor(&a)), 5);
        keys(&mut a, ":2,3y<cr>");
        assert_eq!(a.clipboard.paste().0, "two\nthree\n");
        assert_eq!(text(&a), "one\ntwo\nthree\nfour\nfive\none\n");
        keys(&mut a, ":3yank<cr>:3<cr>p");
        assert_eq!(text(&a), "one\ntwo\nthree\nthree\nfour\nfive\none\n");
    }

    #[test]
    fn ex_join_and_shift() {
        let mut a = app("a\n  b\nc\nd\n", 0);
        keys(&mut a, ":j<cr>");
        assert_eq!(text(&a), "a b\nc\nd\n");
        keys(&mut a, ":1,3j<cr>");
        assert_eq!(text(&a), "a b c d\n");
        keys(&mut a, "u:j!<cr>");
        assert_eq!(text(&a), "a bc\nd\n");
        let mut a = app("a\n  b\nc\n", 0);
        keys(&mut a, ":j!<cr>");
        assert_eq!(text(&a), "a  b\nc\n");
        let mut a = app("a\nb\nc\n", 0);
        keys(&mut a, ":2,3><cr>");
        assert_eq!(text(&a), "a\n    b\n    c\n");
        keys(&mut a, ":%>><cr>");
        assert_eq!(text(&a), "        a\n            b\n            c\n");
        keys(&mut a, ":%<<cr>");
        assert_eq!(text(&a), "    a\n        b\n        c\n");
        keys(&mut a, "u");
        assert_eq!(text(&a), "        a\n            b\n            c\n");
    }

    #[test]
    fn ex_normal_runs_keys_on_each_line() {
        let mut a = app("a\nb\nc\n", 0);
        keys(&mut a, ":%norm Ax<cr>");
        assert_eq!(text(&a), "ax\nbx\ncx\n");
        // One undo step for all three lines.
        keys(&mut a, "u");
        assert_eq!(text(&a), "a\nb\nc\n");
        keys(&mut a, ":2,3normal! 0ihi <cr>");
        assert_eq!(text(&a), "a\nhi b\nhi c\n");
        keys(&mut a, ":norm dd<cr>");
        assert_eq!(text(&a), "a\nhi b\n");
        keys(&mut a, ":%norm >><cr>");
        assert_eq!(text(&a), "    a\n    hi b\n");
        keys(&mut a, ":norm<cr>");
        assert_eq!(a.message.as_deref(), Some("E471: Argument required"));
        // The vim state is back to Normal afterwards.
        assert_eq!(a.vim.as_ref().unwrap().mode, Mode::Normal);
    }

    #[test]
    fn ex_global_deletes_and_keeps_matching_lines() {
        let mut a = app("a1\nb\na2\nc\na3\n", 0);
        keys(&mut a, ":g/a/d<cr>");
        assert_eq!(text(&a), "b\nc\n");
        // The whole :g is one undo step.
        keys(&mut a, "u");
        assert_eq!(text(&a), "a1\nb\na2\nc\na3\n");
        keys(&mut a, ":g!/a/d<cr>");
        assert_eq!(text(&a), "a1\na2\na3\n");
        keys(&mut a, "u:v/a2/d<cr>");
        assert_eq!(text(&a), "a2\n");
        keys(&mut a, ":g/zzz/d<cr>");
        assert_eq!(a.message.as_deref(), Some("E486: Pattern not found: zzz"));
        keys(&mut a, ":v/a/d<cr>");
        assert_eq!(a.message.as_deref(), Some("E538: Pattern found in every line: a"));
        // A range limits it, and \/ escapes the delimiter.
        let mut a = app("x/y\nx/y\nx/y\n", 0);
        keys(&mut a, ":2,3g/x\\/y/d<cr>");
        assert_eq!(text(&a), "x/y\n");
        // Adjacent matches are not skipped.
        let mut a = app("a\na\na\na\nb\n", 0);
        keys(&mut a, ":g/a/d<cr>");
        assert_eq!(text(&a), "b\n");
        assert_eq!(a.message.as_deref(), Some("4 fewer lines"));
    }

    #[test]
    fn ex_global_substitutes_moves_copies_and_runs_normal() {
        let mut a = app("foo 1\nbar\nfoo 2\n", 0);
        keys(&mut a, ":g/foo/s/o/0/g<cr>");
        assert_eq!(text(&a), "f00 1\nbar\nf00 2\n");
        keys(&mut a, "u");
        // An empty pattern in :s is the :g pattern.
        keys(&mut a, ":g/foo/s//X/<cr>");
        assert_eq!(text(&a), "X 1\nbar\nX 2\n");
        keys(&mut a, "u");
        assert_eq!(text(&a), "foo 1\nbar\nfoo 2\n");
        // :g/^/m0 reverses the file.
        let mut a = app("1\n2\n3\n4\n", 0);
        keys(&mut a, ":g/^/m0<cr>");
        assert_eq!(text(&a), "4\n3\n2\n1\n");
        keys(&mut a, "u");
        assert_eq!(text(&a), "1\n2\n3\n4\n");
        keys(&mut a, ":g/[24]/t.<cr>");
        assert_eq!(text(&a), "1\n2\n2\n3\n4\n4\n");
        keys(&mut a, "u:g/[24]/m$<cr>");
        assert_eq!(text(&a), "1\n3\n2\n4\n");
        keys(&mut a, "u:g/[13]/norm Ahi<cr>");
        assert_eq!(text(&a), "1hi\n2\n3hi\n4\n");
        keys(&mut a, "u:g/[13]/d<cr>");
        assert_eq!(text(&a), "2\n4\n");
        // A command that deletes a later marked line takes it out of the work.
        let mut a = app("a\nb\na\nb\n", 0);
        keys(&mut a, ":g/a/.,+1d<cr>");
        assert_eq!(text(&a), "");
        let mut a = app("a\nx\na\ny\n", 0);
        keys(&mut a, ":g/a/+1d<cr>");
        assert_eq!(text(&a), "a\na\n");
        // Not inside another :g, and a bad pattern or delimiter is an error.
        keys(&mut a, ":g/a/g/a/d<cr>");
        assert_eq!(a.message.as_deref(), Some("E147: Cannot do :global recursive"));
        keys(&mut a, ":g!ax<cr>");
        assert_eq!(a.message.as_deref(), Some("E146: Regular expressions can't be delimited by letters"));
    }

    #[test]
    fn ex_sort_with_flags() {
        let mut a = app("b\nA\nc\na\nB\n", 0);
        keys(&mut a, ":sort<cr>");
        assert_eq!(text(&a), "A\nB\na\nb\nc\n");
        keys(&mut a, "u:sort!<cr>");
        assert_eq!(text(&a), "c\nb\na\nB\nA\n");
        keys(&mut a, "u:sort i<cr>");
        assert_eq!(text(&a), "A\na\nb\nB\nc\n");
        keys(&mut a, "u:sort iu<cr>");
        assert_eq!(text(&a), "A\nb\nc\n");
        keys(&mut a, "u:2,4sort<cr>");
        assert_eq!(text(&a), "b\nA\na\nc\nB\n");
        let mut a = app("x10\nx9\nnone\nx-3\nx100\nx9\n", 0);
        keys(&mut a, ":sort n<cr>");
        assert_eq!(text(&a), "none\nx-3\nx9\nx9\nx10\nx100\n");
        keys(&mut a, ":sort nu<cr>");
        assert_eq!(text(&a), "none\nx-3\nx9\nx10\nx100\n");
        keys(&mut a, ":sort q<cr>");
        assert_eq!(a.message.as_deref(), Some("E474: Invalid argument: q"));
        keys(&mut a, "u");
        assert_eq!(text(&a), "none\nx-3\nx9\nx9\nx10\nx100\n");
    }

    #[test]
    fn ex_goto_noh_edit_and_unknown() {
        let mut a = app("a\n  b\nc\n", 0);
        keys(&mut a, ":2<cr>");
        assert_eq!(cursor(&a), 4);
        keys(&mut a, ":$<cr>");
        assert_eq!(a.current().unwrap().line_of(cursor(&a)), 2);
        keys(&mut a, ":1,2<cr>");
        assert_eq!(a.current().unwrap().line_of(cursor(&a)), 1);
        keys(&mut a, ":99<cr>");
        assert_eq!(a.current().unwrap().line_of(cursor(&a)), 2);
        keys(&mut a, ":1:1<cr>");
        assert_eq!(cursor(&a), 0);
        keys(&mut a, ":noh<cr>");
        assert_eq!(a.message, None);
        keys(&mut a, ":nohlsearch<cr>");
        keys(&mut a, ":frobnicate<cr>");
        assert_eq!(a.message.as_deref(), Some("E492: Not an editor command: frobnicate"));
        let dir = a.root.clone();
        std::fs::write(dir.join("b.txt"), "other\n").unwrap();
        keys(&mut a, ":e b.txt<cr>");
        assert_eq!(a.current().unwrap().file.path.as_deref(), Some(dir.join("b.txt").canonicalize().unwrap().as_path()));
        assert_eq!(text(&a), "other\n");
        keys(&mut a, ":edit a.rs<cr>");
        assert_eq!(text(&a), "a\n  b\nc\n");
    }

    #[test]
    fn ex_substitute_takes_the_shared_ranges() {
        let mut a = app("a\na\na\na\n", 0);
        keys(&mut a, ":2,3s/a/b/<cr>");
        assert_eq!(text(&a), "a\nb\nb\na\n");
        keys(&mut a, ":$s/a/z/<cr>");
        assert_eq!(text(&a), "a\nb\nb\nz\n");
        keys(&mut a, ":/b/s/b/y/<cr>");
        assert_eq!(text(&a), "a\ny\nb\nz\n");
        keys(&mut a, ":.,+1s/[yb]/Q/<cr>");
        assert_eq!(text(&a), "a\nQ\nQ\nz\n");
        keys(&mut a, ":9s/a/b/<cr>");
        assert_eq!(a.message.as_deref(), Some("E16: Invalid range"));
        keys(&mut a, ":s//x/<cr>");
        assert_eq!(a.message.as_deref(), Some("Pattern not found: [yb]"));
    }

    #[test]
    fn ex_prompt_history_walks_with_up_and_down() {
        let mut a = app(FIVE, 0);
        keys(&mut a, ":s/one/1/<cr>:d<cr>:d<cr>:2<cr>");
        assert_eq!(text(&a), "three\nfour\nfive\n");
        // Up recalls the newest first.
        keys(&mut a, ":<up>");
        assert_eq!(a.palette.as_ref().unwrap().input, ":2");
        keys(&mut a, "<up>");
        // :d twice in a row was kept once.
        assert_eq!(a.palette.as_ref().unwrap().input, ":d");
        keys(&mut a, "<up>");
        assert_eq!(a.palette.as_ref().unwrap().input, ":s/one/1/");
        keys(&mut a, "<up>");
        assert_eq!(a.palette.as_ref().unwrap().input, ":s/one/1/");
        keys(&mut a, "<down>");
        assert_eq!(a.palette.as_ref().unwrap().input, ":d");
        keys(&mut a, "<down><down>");
        assert_eq!(a.palette.as_ref().unwrap().input, ":");
        keys(&mut a, "<cr>");
        // What was typed is a prefix.
        keys(&mut a, ":s<up>");
        assert_eq!(a.palette.as_ref().unwrap().input, ":s/one/1/");
        keys(&mut a, "<esc>:x<up>");
        assert_eq!(a.palette.as_ref().unwrap().input, ":x");
        keys(&mut a, "<esc>:<up><cr>");
        assert_eq!(a.message, None);
        assert_eq!(a.current().unwrap().line_of(cursor(&a)), 1);
    }

    #[test]
    fn ex_history_keeps_100_without_repeats() {
        let mut s = crate::ex::ExState::default();
        for i in 0..120 {
            s.remember(&format!("{i}"));
            s.remember(&format!("{i}"));
        }
        assert_eq!(s.walk("", true).as_deref(), Some("119"));
        let mut shown = "119".to_string();
        while let Some(older) = s.walk(&shown, true) {
            shown = older;
        }
        assert_eq!(shown, "20");
    }

    #[test]
    fn ex_commands_inside_normal_do_not_record_into_a_macro() {
        let mut a = app("a\nb\n", 0);
        keys(&mut a, "qq:%norm Ax<cr>q");
        assert_eq!(text(&a), "ax\nbx\n");
        // Replaying runs the :norm line once more, not its keys twice.
        keys(&mut a, "@q");
        assert_eq!(text(&a), "axx\nbxx\n");
    }

    fn with_split(a: &mut App) {
        let root = a.root.clone();
        std::fs::write(root.join("b.rs"), "b\n").unwrap();
        a.open(&root.join("b.rs"));
        a.run(Action::SplitEditor);
        a.sync_panes();
        assert_eq!(a.panes.len(), 2);
    }

    #[test]
    fn ctrl_h_and_ctrl_l_move_focus_across_explorer_and_splits() {
        use crate::app::Focus;
        let mut a = app("x\n", 0);
        assert_eq!(a.focus, Focus::Editor);
        keys(&mut a, "<c-h>");
        assert_eq!(a.focus, Focus::Explorer);
        keys(&mut a, "<c-l>");
        assert_eq!(a.focus, Focus::Editor);
        // Nothing to the right of the last split.
        keys(&mut a, "<c-l>");
        assert_eq!(a.focus, Focus::Editor);
        // A hidden Explorer is shown by moving left into it.
        a.show_explorer = false;
        keys(&mut a, "<c-h>");
        assert!(a.show_explorer);
        assert_eq!(a.focus, Focus::Explorer);

        let mut a = app("x\n", 0);
        with_split(&mut a);
        assert_eq!(a.pane, 1);
        keys(&mut a, "<c-h>");
        assert_eq!((a.focus, a.pane), (Focus::Editor, 0));
        keys(&mut a, "<c-h>");
        assert_eq!(a.focus, Focus::Explorer);
        keys(&mut a, "<c-l>");
        assert_eq!((a.focus, a.pane), (Focus::Editor, 0));
        keys(&mut a, "<c-l>");
        assert_eq!((a.focus, a.pane), (Focus::Editor, 1));
        // Space h and Space l only move between the splits, never to the Explorer.
        keys(&mut a, " h");
        assert_eq!((a.focus, a.pane), (Focus::Editor, 0));
        keys(&mut a, " h");
        assert_eq!(a.focus, Focus::Editor);
    }

    #[test]
    fn ctrl_h_deletes_in_insert_mode_and_ctrl_l_does_nothing() {
        use crate::app::Focus;
        let mut a = app("abc\n", 0);
        keys(&mut a, "A<c-h>");
        assert_eq!(text(&a), "ab\n");
        keys(&mut a, "<c-l>");
        assert_eq!((a.focus, text(&a).as_str()), (Focus::Editor, "ab\n"));
    }

    #[test]
    fn space_e_shows_or_hides_and_space_o_toggles_focus() {
        use crate::app::Focus;
        let mut a = app("x\n", 0);
        let shown = a.show_explorer;
        keys(&mut a, " e");
        assert_eq!(a.show_explorer, !shown);
        keys(&mut a, " e");
        assert_eq!(a.show_explorer, shown);
        keys(&mut a, " o");
        assert_eq!(a.focus, Focus::Explorer);
        // The Explorer's own Space leader goes back to the file.
        keys(&mut a, " o");
        assert_eq!(a.focus, Focus::Editor);
        a.show_explorer = false;
        keys(&mut a, " o");
        assert!(a.show_explorer);
        assert_eq!(a.focus, Focus::Explorer);
        // Space b is the open editors list, Space s the symbols.
        a.focus = Focus::Editor;
        keys(&mut a, " b");
        assert_eq!(a.palette.as_ref().map(|p| p.mode), Some(crate::palette::Mode::Buffers));
        a.palette = None;
        keys(&mut a, " s");
        assert_eq!(a.palette.as_ref().map(|p| p.mode), Some(crate::palette::Mode::Symbols));
        // No file open: Space o says so.
        let mut a = app("x\n", 0);
        keys(&mut a, " q");
        keys(&mut a, " o");
        assert_eq!(a.focus, Focus::Explorer);
        keys(&mut a, " o");
        assert_eq!(a.message.as_deref(), Some("No file is open"));
    }

    #[test]
    fn find_in_project_starts_empty_after_esc() {
        let mut a = app("x\n", 0);
        keys(&mut a, " F");
        keys(&mut a, "abc");
        assert_eq!(a.palette.as_ref().map(|p| p.input.as_str()), Some("abc"));
        // Esc leaves typing, a second Esc closes.
        keys(&mut a, "<esc><esc>");
        assert!(a.palette.is_none());
        keys(&mut a, " F");
        assert_eq!(a.palette.as_ref().map(|p| p.input.as_str()), Some(""));
        // Space ; brings the last search back.
        keys(&mut a, "<esc><esc>");
        a.last_picker = None;
        keys(&mut a, " F");
        keys(&mut a, "abc<esc><esc>");
        keys(&mut a, " ;");
        assert_eq!(a.palette.as_ref().map(|p| p.input.as_str()), Some("abc"));
    }

    #[test]
    fn find_in_file_starts_empty_after_esc() {
        let mut a = app("foo bar foo\n", 0);
        keys(&mut a, " f");
        keys(&mut a, "foo");
        assert_eq!(a.palette.as_ref().map(|p| p.input.as_str()), Some("foo"));
        keys(&mut a, "<esc><esc>");
        assert!(a.palette.is_none());
        keys(&mut a, " f");
        assert_eq!(a.palette.as_ref().map(|p| p.input.as_str()), Some(""));
        // Opening it empty does not forget the last find.
        assert_eq!(a.find_query, "foo");
    }

    #[test]
    fn the_wheel_scrolls_the_file_while_find_in_file_is_open() {
        use ratatui::crossterm::event::{Event, KeyModifiers, MouseEvent, MouseEventKind};
        let text: String = (0..100).map(|i| format!("line {i}\n")).collect();
        let mut a = app(&text, 0);
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
        term.draw(|f| crate::ui::draw(f, &mut a)).unwrap();
        keys(&mut a, " f");
        keys(&mut a, "line");
        term.draw(|f| crate::ui::draw(f, &mut a)).unwrap();
        let at = a.layout.text;
        let wheel = |a: &mut App, kind| a.handle(Event::Mouse(MouseEvent { kind, column: at.x + 2, row: at.y + 2, modifiers: KeyModifiers::NONE }));
        wheel(&mut a, MouseEventKind::ScrollDown);
        term.draw(|f| crate::ui::draw(f, &mut a)).unwrap();
        assert_eq!(a.current().unwrap().scroll_line, 3);
        // Find in File stays open with what was typed.
        assert_eq!(a.palette.as_ref().map(|p| p.input.as_str()), Some("line"));
        wheel(&mut a, MouseEventKind::ScrollUp);
        assert_eq!(a.current().unwrap().scroll_line, 0);
    }

    #[test]
    fn space_o_goes_between_source_control_and_its_diff() {
        use crate::app::Focus;
        let mut a = app("x\n", 0);
        // Source Control is the side panel shown, its diff the open tab.
        a.show_explorer = true;
        a.show_scm = true;
        a.focus = Focus::SourceControl;
        keys(&mut a, " o");
        assert_eq!(a.focus, Focus::Editor);
        keys(&mut a, " o");
        assert_eq!(a.focus, Focus::SourceControl);
        assert!(a.show_scm);
        // With the side panel hidden, Space o shows the Explorer as before.
        a.focus = Focus::Editor;
        a.show_explorer = false;
        keys(&mut a, " o");
        assert_eq!(a.focus, Focus::Explorer);
        assert!(!a.show_scm);
    }

    #[test]
    fn ctrl_w_window_commands() {
        use crate::app::Focus;
        let mut a = app("x\n", 0);
        with_split(&mut a);
        keys(&mut a, "<c-w>");
        assert_eq!(a.vim.as_ref().unwrap().pending, WINDOW.to_string());
        keys(&mut a, "h");
        assert!(a.vim.as_ref().unwrap().pending.is_empty());
        assert_eq!(a.pane, 0);
        keys(&mut a, "<c-w>h");
        assert_eq!(a.focus, Focus::Explorer);
        keys(&mut a, "<c-l>");
        // w goes on through the splits, then to the Explorer, wrapping.
        keys(&mut a, "<c-w>w");
        assert_eq!(a.pane, 1);
        keys(&mut a, "<c-w>w");
        assert_eq!(a.focus, Focus::Explorer);
        keys(&mut a, "<c-l><c-w><c-w>");
        assert_eq!(a.pane, 1);
        keys(&mut a, "<c-l>");
        a.show_explorer = false;
        keys(&mut a, "<c-w>w");
        assert_eq!((a.focus, a.pane), (Focus::Editor, 0));
        keys(&mut a, "<c-w>o");
        assert_eq!(a.panes.len(), 1);
        keys(&mut a, "<c-w>v");
        a.sync_panes();
        assert_eq!(a.panes.len(), 2);
        keys(&mut a, "<c-w>q");
        assert_eq!(a.panes.len(), 1);
        // With one split it closes the editor.
        let tabs = a.tabs.len();
        keys(&mut a, "<c-w>c");
        assert_eq!(a.tabs.len(), tabs - 1);
    }

    #[test]
    fn gw_window_commands_need_no_ctrl() {
        let mut a = app("x\n", 0);
        with_split(&mut a);
        keys(&mut a, "gw");
        assert_eq!(a.vim.as_ref().unwrap().pending, "gw");
        assert_eq!(follow_ups("gw").unwrap().0, "gw");
        keys(&mut a, "o");
        assert!(a.vim.as_ref().unwrap().pending.is_empty());
        assert_eq!(a.panes.len(), 1);
        // Split, move and close have Space keys (Space \ h l c), so gw does not take them.
        keys(&mut a, "gwv");
        a.sync_panes();
        assert_eq!(a.panes.len(), 1);
        keys(&mut a, " \\");
        a.sync_panes();
        assert_eq!(a.panes.len(), 2);
        keys(&mut a, "gwo");
        assert_eq!(a.panes.len(), 1);
    }

    #[test]
    fn gf_opens_the_file_under_the_cursor_at_its_line() {
        let mut a = app("see b.rs:3 here\n", 5);
        std::fs::write(a.root.join("b.rs"), "one\ntwo\nthree\n").unwrap();
        keys(&mut a, "gf");
        let e = a.current().unwrap();
        assert_eq!(e.file.path.as_ref().and_then(|p| p.file_name()).and_then(|n| n.to_str()), Some("b.rs"));
        assert_eq!(e.line_of(e.cursor), 2);
        // A name that is nowhere says so.
        let mut a = app("nope.rs\n", 2);
        keys(&mut a, "gf");
        assert_eq!(a.message.as_deref(), Some("Can't find nope.rs"));
        assert_eq!(split_location("src/a.rs:12:5"), ("src/a.rs".to_string(), Some(12), Some(5)));
        assert_eq!(split_location("a.rs:"), ("a.rs".to_string(), None, None));
    }

    #[test]
    fn gx_finds_the_url_under_the_cursor() {
        let mut a = app("go to (https://example.com/a?b=1). ok\n", 12);
        keys(&mut a, "gx");
        assert_eq!(a.message.as_deref(), Some("Opening https://example.com/a?b=1"));
        let mut a = app("no link\n", 1);
        keys(&mut a, "gx");
        assert_eq!(a.message.as_deref(), Some("No URL under the cursor"));
    }

    #[test]
    fn double_brackets_jump_between_functions() {
        let mut a = app("fn a() {}\n\nfn b() {}\n\nfn c() {}\n", 0);
        keys(&mut a, "]]");
        assert_eq!(a.current().map(|e| e.line_of(e.cursor)), Some(2));
        keys(&mut a, "]]");
        assert_eq!(a.current().map(|e| e.line_of(e.cursor)), Some(4));
        keys(&mut a, "[[");
        assert_eq!(a.current().map(|e| e.line_of(e.cursor)), Some(2));
        keys(&mut a, "2[[");
        assert_eq!(a.current().map(|e| e.line_of(e.cursor)), Some(0));
    }

    #[test]
    fn g_semicolon_walks_the_changes() {
        let mut a = app("a\nb\nc\nd\n", 0);
        keys(&mut a, "xjjx");
        let (first, second) = (0, cursor(&a));
        keys(&mut a, "gg");
        keys(&mut a, "g;");
        assert_eq!(cursor(&a), second);
        keys(&mut a, "g;");
        assert_eq!(cursor(&a), first);
        keys(&mut a, "g,");
        assert_eq!(cursor(&a), second);
    }

    #[test]
    fn insert_mode_ctrl_keys() {
        let mut a = app("\n", 0);
        keys(&mut a, "ihello big world<c-w>");
        assert_eq!(text(&a), "hello big \n");
        keys(&mut a, "<c-u>");
        assert_eq!(text(&a), "\n");
        // ⌃R puts in a register.
        let mut a = app("copy me\n", 0);
        keys(&mut a, "\"ayw");
        keys(&mut a, "A <c-r>a");
        assert_eq!(text(&a), "copy me copy \n");
        // ⌃O runs one Normal command, then typing goes on.
        let mut a = app("abc\n", 0);
        keys(&mut a, "A<c-o>0X");
        assert_eq!(text(&a), "Xabc\n");
        assert_eq!(a.vim.as_ref().unwrap().mode, Mode::Insert);
    }
}
