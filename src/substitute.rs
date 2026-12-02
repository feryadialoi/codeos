//! Vim's `:s` in the `:` prompt: `:s/old/new/`, `:%s/old/new/gi`, `:3,9s#a#b#g`. The range
//! is parsed by `ex`, like every other `:` command's. Vim's pattern syntax (`\(`, `\|`, `\<`, `\+`) is turned into the regex crate's; the
//! replacement takes `&` and `\1` as vim does. One undo step.

use regex::Regex;

use crate::app::App;

#[derive(Debug, PartialEq)]
struct Sub {
    pattern: String,
    replacement: String,
    global: bool,
    ignore_case: bool,
}

/// Splits `s/a/b/flags` (the range already taken off; any delimiter after the s, escapable
/// with \). An empty pattern means the last one used.
fn parse(cmd: &str) -> Option<Sub> {
    let rest = cmd;
    let rest = rest.strip_prefix("substitute").or_else(|| rest.strip_prefix('s'))?;
    let delim = rest.chars().next().filter(|c| !c.is_alphanumeric() && *c != ' ' && *c != '\\')?;
    let mut parts = vec![String::new()];
    let mut chars = rest[delim.len_utf8()..].chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&delim) {
            parts.last_mut()?.push(delim);
            chars.next();
        } else if c == '\\' {
            let last = parts.last_mut()?;
            last.push('\\');
            if let Some(n) = chars.next() {
                last.push(n);
            }
        } else if c == delim && parts.len() < 3 {
            parts.push(String::new());
        } else {
            parts.last_mut()?.push(c);
        }
    }
    let pattern = parts.first()?.clone();
    let replacement = parts.get(1).cloned().unwrap_or_default();
    let flags = parts.get(2).cloned().unwrap_or_default();
    Some(Sub { pattern, replacement, global: flags.contains('g'), ignore_case: flags.contains('i') })
}

/// Vim's default ("magic") pattern syntax in the regex crate's: `\( \) \| \+ \= \? \{`
/// are the operators, `( ) | + ? {` are literal; `\<` and `\>` are word edges.
pub(crate) fn pattern(vim: &str, ignore_case: bool) -> Result<Regex, regex::Error> {
    let mut out = String::new();
    let mut chars = vim.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(c @ ('(' | ')' | '|' | '+' | '?' | '{' | '}')) => out.push(c),
                Some('=') => out.push('?'),
                Some('<' | '>') => out.push_str("\\b"),
                Some(c @ ('s' | 'S' | 'd' | 'D' | 'w' | 'W' | 'n' | 't' | '.' | '*' | '[' | ']' | '^' | '$' | '\\' | '/')) => {
                    out.push('\\');
                    out.push(if c == 'n' { 'n' } else { c });
                }
                Some(c) => out.push_str(&regex::escape(&c.to_string())),
                None => out.push_str("\\\\"),
            },
            '(' | ')' | '|' | '+' | '?' | '{' | '}' => out.push_str(&regex::escape(&c.to_string())),
            c => out.push(c),
        }
    }
    regex::RegexBuilder::new(&out).case_insensitive(ignore_case).build()
}

/// Vim's replacement in the regex crate's: `&` (and `\0`) the match, `\1`..`\9` groups,
/// `\&` a literal &, `\r` a line break; a literal `$` is escaped.
fn replacement(vim: &str) -> String {
    let mut out = String::new();
    let mut chars = vim.chars();
    while let Some(c) = chars.next() {
        match c {
            '&' => out.push_str("${0}"),
            '$' => out.push_str("$$"),
            '\\' => match chars.next() {
                Some(d @ '0'..='9') => out.push_str(&format!("${{{d}}}")),
                Some('r' | 'n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(c) => out.push(c),
                None => out.push('\\'),
            },
            c => out.push(c),
        }
    }
    out
}

impl App {
    /// `:s...` with an optional range in front; false when `cmd` is not a substitute.
    pub fn substitute(&mut self, cmd: &str) -> bool {
        let visual = self.vim_visual_lines();
        let Some(e) = self.current() else { return false };
        let (range, rest) = match crate::ex::parse_range(e, visual, cmd) {
            Ok(parsed) => parsed,
            Err(m) => {
                self.message = Some(m);
                return true;
            }
        };
        let lines = range.map(|r| (r.first.max(1) as usize - 1, (r.last.max(1) as usize - 1)));
        self.substitute_in(lines, rest.trim_start())
    }

    /// `s/old/new/flags` on the 0-based lines `lines` (the cursor's when None); false when
    /// `cmd` is not a substitute. `:g` calls it for one line at a time.
    pub(crate) fn substitute_in(&mut self, lines: Option<(usize, usize)>, cmd: &str) -> bool {
        let Some(mut sub) = parse(cmd) else { return false };
        if sub.pattern.is_empty() {
            match self.ex.pattern.clone() {
                Some(p) => sub.pattern = p,
                None => {
                    self.message = Some("E35: No previous regular expression".into());
                    return true;
                }
            }
        }
        self.ex.pattern = Some(sub.pattern.clone());
        // & repeats it on the cursor's line.
        self.last_substitute = Some(format!("s/{}/{}/{}", sub.pattern, sub.replacement, if sub.ignore_case { "i" } else { "" }));
        let re = match pattern(&sub.pattern, sub.ignore_case) {
            Ok(re) => re,
            Err(e) => {
                self.message = Some(format!("Bad pattern {}: {e}", sub.pattern));
                return true;
            }
        };
        let with = replacement(&sub.replacement);
        let Some(e) = self.editor() else { return true };
        let current = e.line_of(e.cursor);
        let last = e.line_count().saturating_sub(1);
        let (first, end) = match lines {
            None => (current, current),
            Some((a, b)) => (a.min(b).min(last), a.max(b).min(last)),
        };
        let (from, to) = (e.line_start(first), e.line_end(end));
        let old = e.file.text.slice(from..to).to_string();
        // Line by line, as vim does: ^ and $ are each line's ends.
        let (mut count, mut changed_lines, mut last_changed) = (0, 0, None);
        let new: Vec<String> = old
            .split('\n')
            .enumerate()
            .map(|(i, line)| {
                let n = if sub.global { re.find_iter(line).count() } else { re.is_match(line) as usize };
                if n == 0 {
                    return line.to_string();
                }
                count += n;
                changed_lines += 1;
                last_changed = Some(first + i);
                if sub.global { re.replace_all(line, with.as_str()).into_owned() } else { re.replace(line, with.as_str()).into_owned() }
            })
            .collect();
        if count == 0 {
            self.message = Some(format!("Pattern not found: {}", sub.pattern));
            return true;
        }
        let new = new.join("\n");
        e.begin_group();
        e.replace_range(from, to, &new);
        e.end_group();
        // The cursor goes to the last changed line, as in vim.
        if let Some(l) = last_changed {
            let l = l.min(e.line_count().saturating_sub(1));
            e.go_to_line(l, 0);
        }
        self.follow_cursor = true;
        self.message = Some(format!(
            "{count} substitution{} on {changed_lines} line{}",
            if count == 1 { "" } else { "s" },
            if changed_lines == 1 { "" } else { "s" }
        ));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ranges_delimiters_and_flags() {
        let s = parse("s/a\\/b/c/gi").unwrap();
        assert_eq!((s.pattern.as_str(), s.replacement.as_str(), s.global, s.ignore_case), ("a/b", "c", true, true));
        let s = parse("s#x#y#").unwrap();
        assert_eq!((s.pattern.as_str(), s.replacement.as_str()), ("x", "y"));
        assert_eq!(parse("s/old/new").unwrap().replacement, "new");
        assert!(parse("set").is_none() && parse("q").is_none());
        // An empty pattern is the last one used.
        assert_eq!(parse("s//x/").unwrap().pattern, "");
    }

    #[test]
    fn vim_patterns_and_replacements() {
        let re = pattern("\\(foo\\|bar\\)(x)", false).unwrap();
        assert_eq!(re.replace("bar(x)", replacement("[\\1 &]").as_str()), "[bar bar(x)]");
        let re = pattern("\\<it\\>", false).unwrap();
        assert_eq!(re.replace_all("it bit it", "IT").as_ref(), "IT bit IT");
        let re = pattern("a\\+", true).unwrap();
        assert_eq!(re.replace_all("bAAa c", replacement("$").as_str()).as_ref(), "b$ c");
    }
}
