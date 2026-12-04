//! Vim's `:` commands. One range parser (`N`, `.`, `$`, `%`, `'a`, `'<`, `'>`, `/pat/`,
//! `+N` `-N`, `A,B`, `A;B`) serves all of them, `:s` included. `:d :m :t :y :j :> :< :norm
//! :g :v :sort :noh :e`; every command that edits is one undo step, a whole `:g` too.

use std::cmp::Ordering;

use crate::app::App;
use crate::editor::Editor;
use crate::substitute::pattern;

/// The `:` prompt's history, and what the commands remember between runs.
#[derive(Default)]
pub struct ExState {
    history: Vec<String>,
    nav: Option<Nav>,
    /// The last pattern used by `:s` or `:g`, for an empty one (`:g/x/s//y/`).
    pub pattern: Option<String>,
    pub(crate) in_global: bool,
}

/// Where Up and Down are in the history, what was typed first, and what is shown now.
struct Nav {
    prefix: String,
    index: usize,
    shown: String,
}

const HISTORY: usize = 100;

impl ExState {
    /// The commands run, oldest first.
    pub fn history(&self) -> &[String] {
        &self.history
    }

    /// Keeps a command that was run: never the same twice in a row, 100 at most.
    pub fn remember(&mut self, cmd: &str) {
        self.nav = None;
        if cmd.is_empty() || self.history.last().is_some_and(|l| l == cmd) {
            return;
        }
        self.history.push(cmd.to_string());
        if self.history.len() > HISTORY {
            self.history.remove(0);
        }
    }

    /// The command Up (older) or Down (newer) recalls while `shown` is in the prompt. What
    /// was typed before the first Up is a prefix the recalled commands must start with.
    pub fn walk(&mut self, shown: &str, up: bool) -> Option<String> {
        if !self.nav.as_ref().is_some_and(|n| n.shown == shown) {
            self.nav = Some(Nav { prefix: shown.to_string(), index: self.history.len(), shown: shown.to_string() });
        }
        let nav = self.nav.as_mut()?;
        let history = &self.history;
        let found = if up {
            (0..nav.index).rev().find(|&i| history[i].starts_with(&nav.prefix))
        } else {
            (nav.index + 1..history.len()).find(|&i| history[i].starts_with(&nav.prefix))
        };
        let next = match found {
            Some(i) => {
                nav.index = i;
                history[i].clone()
            }
            // Down past the newest brings back what was typed.
            None if !up && nav.index < history.len() => {
                nav.index = history.len();
                nav.prefix.clone()
            }
            None => return None,
        };
        nav.shown = next.clone();
        Some(next)
    }
}

/// A parsed range: 1-based lines (0 is the line before the first, valid as a destination),
/// and how many addresses were given.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub first: i64,
    pub last: i64,
    pub count: u8,
}

/// The lines vim sees: a final line break ends a line, it does not start another.
fn lines_in(e: &Editor) -> usize {
    let n = e.line_count();
    if e.len() > 0 && n > 1 && e.char_at(e.len() - 1) == Some('\n') { n - 1 } else { n }
}

fn invalid() -> String {
    "E16: Invalid range".into()
}

/// One address with its offsets: `12`, `.`, `$`, `'a`, `'<`, `/pat/`, `.+3`, `-2`, `+`.
/// `cur` is the line `.` and a bare offset count from (1-based). None when there is none.
pub fn parse_address<'a>(
    e: &Editor,
    visual: Option<(usize, usize)>,
    cur: i64,
    s: &'a str,
) -> Result<(Option<i64>, &'a str), String> {
    let last = lines_in(e) as i64;
    let mut s = s.trim_start();
    let mut value = None;
    match s.chars().next() {
        Some(c) if c.is_ascii_digit() => {
            let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
            value = Some(s[..end].parse::<i64>().map_err(|_| invalid())?);
            s = &s[end..];
        }
        Some('.') => {
            value = Some(cur);
            s = &s[1..];
        }
        Some('$') => {
            value = Some(last);
            s = &s[1..];
        }
        Some('\'') => {
            let m = s[1..].chars().next().ok_or("E20: Mark not set")?;
            let line = match m {
                '<' => visual.map(|v| v.0),
                '>' => visual.map(|v| v.1),
                c => e.marks.get(&c).map(|p| e.line_of((*p).min(e.len()))),
            };
            value = Some(line.ok_or("E20: Mark not set")? as i64 + 1);
            s = &s[1 + m.len_utf8()..];
        }
        Some('/') => {
            let body = &s[1..];
            let mut pat = String::new();
            let mut used = body.len();
            let mut it = body.char_indices();
            while let Some((i, c)) = it.next() {
                match c {
                    '\\' => match it.next() {
                        Some((_, '/')) => pat.push('/'),
                        Some((_, n)) => {
                            pat.push('\\');
                            pat.push(n);
                        }
                        None => pat.push('\\'),
                    },
                    '/' => {
                        used = i + 1;
                        break;
                    }
                    c => pat.push(c),
                }
            }
            s = &body[used..];
            let re = pattern(&pat, false).map_err(|err| format!("Bad pattern {pat}: {err}"))?;
            let n = lines_in(e);
            // From the line after `cur`, wrapping around.
            let found = (0..n).map(|i| (cur.max(0) as usize + i) % n).find(|&l| re.is_match(&e.line_text(l)));
            value = Some(found.ok_or_else(|| format!("E486: Pattern not found: {pat}"))? as i64 + 1);
        }
        _ => {}
    }
    loop {
        let t = s.trim_start();
        let sign = match t.chars().next() {
            Some('+') => 1,
            Some('-') => -1,
            _ => break,
        };
        let digits = &t[1..];
        let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
        let n = if end == 0 { 1 } else { digits[..end].parse::<i64>().map_err(|_| invalid())? };
        value = Some(value.unwrap_or(cur) + sign * n);
        s = &digits[end..];
    }
    Ok((value, s))
}

/// The range at the start of `s` and what follows it. None when `s` has no range.
pub fn parse_range<'a>(
    e: &Editor,
    visual: Option<(usize, usize)>,
    s: &'a str,
) -> Result<(Option<Range>, &'a str), String> {
    let cur = (e.line_of(e.cursor) as i64 + 1).min(lines_in(e) as i64);
    let t = s.trim_start();
    if let Some(rest) = t.strip_prefix('%') {
        return Ok((Some(Range { first: 1, last: lines_in(e) as i64, count: 2 }), rest));
    }
    let (a, rest) = parse_address(e, visual, cur, t)?;
    let r = rest.trim_start();
    if r.starts_with(',') || r.starts_with(';') {
        let first = a.unwrap_or(cur);
        // After `;` the second address counts from the first.
        let from = if r.starts_with(';') { first } else { cur };
        let (b, rest) = parse_address(e, visual, from, &r[1..])?;
        return Ok((Some(Range { first, last: b.unwrap_or(from), count: 2 }), rest));
    }
    match a {
        Some(a) => Ok((Some(Range { first: a, last: a, count: 1 }), rest)),
        None => Ok((None, t)),
    }
}

/// Whether `name` is `min` or a longer prefix of `min + tail`: `d`, `de`, ... `delete`.
fn is(name: &str, min: &str, tail: &str) -> bool {
    name.starts_with(min) && format!("{min}{tail}").starts_with(name)
}

/// The command name at the start of `s`, and the rest.
fn split_name(s: &str) -> (&str, &str) {
    match s.chars().next() {
        Some(c) if c.is_alphabetic() => s.split_at(s.find(|c: char| !c.is_alphabetic()).unwrap_or(s.len())),
        Some(c @ ('>' | '<')) => s.split_at(s.find(|x| x != c).unwrap_or(s.len())),
        _ => ("", s),
    }
}

/// `:d 3`: a count, when the argument is only digits.
fn count_arg(args: &str) -> Option<usize> {
    let a = args.trim();
    (!a.is_empty() && a.chars().all(|c| c.is_ascii_digit())).then(|| a.parse().unwrap_or(usize::MAX))
}

fn first_nonblank(e: &Editor, line: usize) -> usize {
    let start = e.line_start(line);
    let blanks = e.line_text(line).chars().take_while(|c| matches!(c, ' ' | '\t')).count();
    (start + blanks).min(e.line_end(line))
}

fn get_lines(e: &Editor, a: usize, b: usize) -> Vec<String> {
    (a..=b).map(|l| e.line_text(l)).collect()
}

/// Deletes whole lines `a..=b` (0-based), their line breaks too.
fn delete_lines(e: &mut Editor, a: usize, b: usize) {
    let n = lines_in(e);
    let terminated = e.line_count() > n;
    let (from, to) = if b + 1 < n || terminated {
        (e.line_start(a), e.line_start(b + 1))
    } else if a > 0 {
        (e.line_end(a - 1), e.line_end(b))
    } else {
        (0, e.len())
    };
    e.replace_range(from, to, "");
}

/// Puts `lines` after line `after` (1-based, 0 for the top).
fn insert_lines_after(e: &mut Editor, after: usize, lines: &[String]) {
    let block = lines.join("\n");
    let n = lines_in(e);
    if after < n || e.line_count() > n {
        let at = e.line_start(after);
        e.replace_range(at, at, &format!("{block}\n"));
    } else {
        let at = e.len();
        e.replace_range(at, at, &format!("\n{block}"));
    }
}

/// How `:sort` compares two lines.
fn sort_cmp(a: &str, b: &str, ignore_case: bool, numeric: bool) -> Ordering {
    fn number(s: &str) -> Option<i64> {
        let i = s.find(|c: char| c.is_ascii_digit())?;
        let digits: String = s[i..].chars().take_while(|c| c.is_ascii_digit()).collect();
        let n = digits.parse::<i64>().unwrap_or(i64::MAX);
        Some(if i > 0 && s.as_bytes()[i - 1] == b'-' { -n } else { n })
    }
    if numeric {
        number(a).cmp(&number(b))
    } else if ignore_case {
        a.to_lowercase().cmp(&b.to_lowercase())
    } else {
        a.cmp(b)
    }
}

impl App {
    /// Runs a command that edits as one undo step, and says how many lines it added or
    /// removed when that is more than two. Inside `:g` the whole `:g` is the step.
    fn ex_step(&mut self, f: impl FnOnce(&mut App)) {
        if self.ex.in_global {
            return f(self);
        }
        let tab = self.active;
        let Some(e) = self.tabs.get(tab) else { return f(self) };
        let (depth, before) = (e.file.undo_depth(), lines_in(e) as i64);
        f(self);
        if let Some(e) = self.tabs.get_mut(tab) {
            e.file.collapse_undo(depth);
            let delta = lines_in(e) as i64 - before;
            if delta.abs() > 2 {
                self.message = Some(format!("{} {} lines", delta.abs(), if delta < 0 { "fewer" } else { "more" }));
            }
        }
    }

    /// The 0-based lines a command works on: its range, else the cursor's line (or all of
    /// them), moved to start at the last line of the range when a count is given.
    fn ex_span(&self, range: Option<Range>, count: Option<usize>, all: bool) -> Result<(usize, usize), String> {
        let e = self.current().ok_or("E21: Cannot make changes, no file is open")?;
        let n = lines_in(e) as i64;
        let cur = (e.line_of(e.cursor) as i64 + 1).min(n);
        let (mut a, mut b) = match range {
            Some(r) => (r.first.min(r.last), r.first.max(r.last)),
            None if all => (1, n),
            None => (cur, cur),
        };
        if a < 1 || b > n {
            return Err(invalid());
        }
        if let Some(c) = count {
            if c == 0 {
                return Err("E939: Positive count required".into());
            }
            a = b;
            b = (a + c as i64 - 1).min(n);
        }
        Ok((a as usize - 1, b as usize - 1))
    }

    /// Runs `op` on the lines of the range as one undo step, or says why it can't.
    fn ex_on_lines(
        &mut self,
        range: Option<Range>,
        count: Option<usize>,
        op: impl FnOnce(&mut App, usize, usize),
    ) {
        match self.ex_span(range, count, false) {
            Ok((a, b)) => self.ex_step(|s| op(s, a, b)),
            Err(m) => self.message = Some(m),
        }
    }

    /// The `:` commands with a range in front. False for what is not one (a `3:5` that
    /// goes to a line and column).
    pub(crate) fn ex_range_command(&mut self, cmd: &str) -> bool {
        let cmd = cmd.trim_start();
        let (first, after) = split_name(cmd);
        // :e works with no file open.
        if is(first, "e", "dit") {
            self.ex_edit(after);
            return true;
        }
        // The quickfix commands (:grep, :copen, :cnext, :cdo ...) work with no file open too.
        if let Some(done) = self.quickfix_ex(cmd) {
            return done;
        }
        let visual = self.vim_visual_lines();
        let Some(e) = self.current() else { return false };
        let (range, rest) = match parse_range(e, visual, cmd) {
            Ok(parsed) => parsed,
            Err(m) => {
                self.message = Some(m);
                return true;
            }
        };
        let rest = rest.trim_start();
        let (name, args) = split_name(rest);
        let (bang, args) = match args.strip_prefix('!') {
            Some(a) => (true, a),
            None => (false, args),
        };
        match name {
            "" if rest.is_empty() => {
                // A range alone goes to its last line (beyond the end, the last line).
                if let Some(r) = range {
                    let n = self.current().map_or(1, lines_in) as i64;
                    let line = (r.last.clamp(1, n) - 1) as usize;
                    if let Some(e) = self.editor() {
                        let at = first_nonblank(e, line);
                        e.place(at, false);
                    }
                    self.follow_cursor = true;
                }
            }
            "" if rest.starts_with(':') => return false,
            "" => self.message = Some(format!("E492: Not an editor command: {rest}")),
            n if is(n, "d", "elete") => self.ex_on_lines(range, count_arg(args), |s, a, b| s.ex_delete(a, b)),
            n if is(n, "y", "ank") => self.ex_on_lines(range, count_arg(args), |s, a, b| s.ex_yank(a, b)),
            n if n.starts_with('>') || n.starts_with('<') => {
                let (right, times) = (n.starts_with('>'), n.len());
                self.ex_on_lines(range, count_arg(args), move |s, a, b| s.ex_shift(a, b, right, times));
            }
            n if is(n, "j", "oin") => {
                let count = count_arg(args);
                self.ex_on_lines(range, count, move |s, a, b| {
                    let b = if a == b { a + 1 } else { b };
                    s.ex_join(a, b, bang)
                });
            }
            n if is(n, "m", "ove") || n == "t" || is(n, "co", "py") => {
                let copy = n == "t" || n.starts_with("co");
                let Some(e) = self.current() else { return true };
                let cur = (e.line_of(e.cursor) as i64 + 1).min(lines_in(e) as i64);
                match parse_address(e, visual, cur, args) {
                    Ok((Some(dest), _)) if (0..=lines_in(e) as i64).contains(&dest) => {
                        self.ex_on_lines(range, None, move |s, a, b| s.ex_move_copy(a, b, dest, copy));
                    }
                    Ok((Some(_), _)) => self.message = Some(invalid()),
                    Ok((None, _)) => self.message = Some("E471: Argument required".into()),
                    Err(m) => self.message = Some(m),
                }
            }
            n if is(n, "norm", "al") => {
                let keys = args.strip_prefix(' ').unwrap_or(args);
                if keys.is_empty() {
                    self.message = Some("E471: Argument required".into());
                } else if range.is_none() {
                    self.ex_step(|s| s.ex_normal(None, keys));
                } else {
                    match self.ex_span(range, None, false) {
                        Ok(span) => self.ex_step(|s| s.ex_normal(Some(span), keys)),
                        Err(m) => self.message = Some(m),
                    }
                }
            }
            n if is(n, "g", "lobal") || is(n, "v", "global") => {
                let invert = bang || n.starts_with('v');
                match self.ex_span(range, None, true) {
                    Ok(span) => self.ex_step(|s| s.ex_global(span, invert, args)),
                    Err(m) => self.message = Some(m),
                }
            }
            n if is(n, "sor", "t") => {
                let flags = args.trim();
                if !flags.chars().all(|c| matches!(c, 'i' | 'u' | 'n' | ' ')) {
                    self.message = Some(format!("E474: Invalid argument: {flags}"));
                } else {
                    let (ic, uniq, num) = (flags.contains('i'), flags.contains('u'), flags.contains('n'));
                    match self.ex_span(range, None, true) {
                        Ok((a, b)) => self.ex_step(|s| s.ex_sort(a, b, bang, ic, uniq, num)),
                        Err(m) => self.message = Some(m),
                    }
                }
            }
            n if is(n, "noh", "lsearch") => {}
            n if is(n, "p", "rint") => {}
            n if is(n, "s", "ubstitute") => {
                let lines = match range {
                    Some(_) => match self.ex_span(range, None, false) {
                        Ok(span) => Some(span),
                        Err(m) => {
                            self.message = Some(m);
                            return true;
                        }
                    },
                    None => None,
                };
                let mut done = false;
                self.ex_step(|s| done = s.substitute_in(lines, rest));
                if !done {
                    self.message = Some(format!("E492: Not an editor command: {rest}"));
                }
            }
            _ => self.message = Some(format!("E492: Not an editor command: {rest}")),
        }
        true
    }

    fn ex_delete(&mut self, a: usize, b: usize) {
        let Some(e) = self.editor() else { return };
        let text = get_lines(e, a, b).join("\n") + "\n";
        delete_lines(e, a, b);
        let line = a.min(lines_in(e).saturating_sub(1));
        let at = first_nonblank(e, line);
        e.set_cursor(at);
        self.clipboard.copy(text, true);
    }

    fn ex_yank(&mut self, a: usize, b: usize) {
        let Some(e) = self.editor() else { return };
        let lines = get_lines(e, a, b);
        self.clipboard.copy(lines.join("\n") + "\n", true);
        if lines.len() > 2 {
            self.message = Some(format!("{} lines yanked", lines.len()));
        }
    }

    /// `:m` and `:t`: lines `a..=b` after line `dest` (1-based, 0 for the top).
    fn ex_move_copy(&mut self, a: usize, b: usize, dest: i64, copy: bool) {
        let (first, last) = (a as i64 + 1, b as i64 + 1);
        let count = last - first + 1;
        if !copy && dest >= first && dest < last {
            self.message = Some("E134: Cannot move a range of lines into itself".into());
            return;
        }
        let Some(e) = self.editor() else { return };
        let lines = get_lines(e, a, b);
        let after = if copy {
            dest
        } else {
            delete_lines(e, a, b);
            if dest >= last { dest - count } else { dest }
        } as usize;
        insert_lines_after(e, after, &lines);
        // The cursor goes to the last line put.
        let line = after + lines.len() - 1;
        let at = first_nonblank(e, line);
        e.set_cursor(at);
    }

    fn ex_join(&mut self, a: usize, b: usize, bang: bool) {
        let Some(e) = self.editor() else { return };
        let b = b.min(lines_in(e).saturating_sub(1));
        if a >= b {
            return;
        }
        let mut out = e.line_text(a);
        let mut junction = 0;
        for line in a + 1..=b {
            let next = e.line_text(line);
            junction = out.chars().count();
            if bang {
                out.push_str(&next);
                continue;
            }
            let trimmed = next.trim_start();
            let sep = if trimmed.is_empty() || trimmed.starts_with(')') || out.is_empty() { "" } else { " " };
            out.push_str(sep);
            out.push_str(trimmed);
        }
        let (start, end) = (e.line_start(a), e.line_end(b));
        e.replace_range(start, end, &out);
        e.set_cursor(start + junction);
    }

    fn ex_shift(&mut self, a: usize, b: usize, right: bool, times: usize) {
        let Some(e) = self.editor() else { return };
        for _ in 0..times {
            e.shift_lines(a, b, right);
        }
        let at = first_nonblank(e, b);
        e.set_cursor(at);
    }

    /// `:normal`: the keys on every line of the span, the cursor at its start (or once, at
    /// the cursor, with no span).
    fn ex_normal(&mut self, span: Option<(usize, usize)>, keys: &str) {
        if !self.vim_enabled() {
            self.message = Some(":normal needs vim mode".into());
            return;
        }
        match span {
            None => self.vim_feed(keys),
            Some((a, b)) => {
                for line in a..=b {
                    let Some(e) = self.editor() else { break };
                    if line >= lines_in(e) {
                        break;
                    }
                    let at = e.line_start(line);
                    e.set_cursor(at);
                    self.vim_feed(keys);
                }
            }
        }
        // Keys that opened the prompt do not leave it open.
        self.palette = None;
    }

    fn ex_sort(&mut self, a: usize, b: usize, reverse: bool, ic: bool, uniq: bool, num: bool) {
        let Some(e) = self.editor() else { return };
        let mut lines = get_lines(e, a, b);
        lines.sort_by(|x, y| {
            let o = sort_cmp(x, y, ic, num);
            if reverse { o.reverse() } else { o }
        });
        if uniq {
            lines.dedup_by(|x, y| sort_cmp(x, y, ic, num) == Ordering::Equal);
        }
        let (start, end) = (e.line_start(a), e.line_end(b));
        e.replace_range(start, end, &lines.join("\n"));
        e.set_cursor(start);
    }

    /// `:e file`, relative to the project root.
    fn ex_edit(&mut self, args: &str) {
        let name = args.trim_start_matches('!').trim();
        if name.is_empty() {
            self.message = Some("E32: No file name".into());
            return;
        }
        let path = std::path::Path::new(name);
        let path = if path.is_absolute() { path.to_path_buf() } else { self.root.join(path) };
        if path.is_dir() {
            self.message = Some(format!("E502: \"{name}\" is a directory"));
            return;
        }
        self.open(&path);
    }

    /// `:g/pat/cmd` and `:v/pat/cmd` (`:g!`): marks the matching lines first, then runs
    /// `cmd` on each, so deleting lines does not skip any.
    fn ex_global(&mut self, span: (usize, usize), invert: bool, args: &str) {
        if self.ex.in_global {
            self.message = Some("E147: Cannot do :global recursive".into());
            return;
        }
        let Some(delim) = args.chars().next() else {
            self.message = Some("E35: No previous regular expression".into());
            return;
        };
        if delim.is_alphanumeric() || matches!(delim, '\\' | '"' | '|') {
            self.message = Some("E146: Regular expressions can't be delimited by letters".into());
            return;
        }
        let body = &args[delim.len_utf8()..];
        let mut pat = String::new();
        let mut cmd = "";
        let mut it = body.char_indices();
        while let Some((i, c)) = it.next() {
            if c == '\\' {
                match it.next() {
                    Some((_, n)) if n == delim => pat.push(delim),
                    Some((_, n)) => {
                        pat.push('\\');
                        pat.push(n);
                    }
                    None => pat.push('\\'),
                }
            } else if c == delim {
                cmd = &body[i + c.len_utf8()..];
                break;
            } else {
                pat.push(c);
            }
        }
        if pat.is_empty() {
            match self.ex.pattern.clone() {
                Some(p) => pat = p,
                None => {
                    self.message = Some("E35: No previous regular expression".into());
                    return;
                }
            }
        }
        self.ex.pattern = Some(pat.clone());
        let cmd = if cmd.trim().is_empty() { "p" } else { cmd.trim() };
        let re = match pattern(&pat, false) {
            Ok(re) => re,
            Err(err) => {
                self.message = Some(format!("Bad pattern {pat}: {err}"));
                return;
            }
        };
        let Some(e) = self.editor() else { return };
        let marked: Vec<usize> =
            (span.0..=span.1).filter(|&l| re.is_match(&e.line_text(l)) != invert).map(|l| e.line_start(l)).collect();
        if marked.is_empty() {
            self.message = Some(if invert {
                format!("E538: Pattern found in every line: {pat}")
            } else {
                format!("E486: Pattern not found: {pat}")
            });
            return;
        }
        let total = marked.len();
        e.tracked = marked;
        self.ex.in_global = true;
        for i in 0..total {
            let Some(e) = self.editor() else { break };
            let Some(at) = e.tracked.get(i).copied().filter(|&p| p != usize::MAX) else { continue };
            // Taken off the list now, so the command's own edit does not leave it aliasing a neighbour.
            e.tracked[i] = usize::MAX;
            e.set_cursor(at);
            self.ex_range_command(cmd);
        }
        self.ex.in_global = false;
        if let Some(e) = self.editor() {
            e.tracked.clear();
        }
    }
}
