//! Robot Framework files (.robot, .resource): colors and the outline from a small lexer, as
//! no tree-sitter grammar for Robot Framework is published as a crate. A line splits into
//! cells at a tab or two or more spaces; what a cell is depends on its section and place.

use std::ops::Range;

use crate::syntax::{Span, highlight_id};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Section {
    Settings,
    Variables,
    /// Test Cases, Tasks and Keywords: definitions with steps under them.
    Steps,
    Comments,
}

/// The section a `*** ... ***` header opens.
fn section(header: &str) -> Option<Section> {
    let name = header.trim_matches(|c: char| c == '*' || c.is_whitespace()).to_ascii_lowercase();
    match name.as_str() {
        "settings" | "setting" => Some(Section::Settings),
        "variables" | "variable" => Some(Section::Variables),
        "test cases" | "test case" | "tasks" | "task" | "keywords" | "keyword" => Some(Section::Steps),
        "comments" | "comment" => Some(Section::Comments),
        _ => None,
    }
}

/// Words that start control structures where a keyword call would be.
const CONTROL: &[&str] = &[
    "FOR", "END", "IF", "ELSE IF", "ELSE", "TRY", "EXCEPT", "FINALLY", "WHILE", "BREAK", "CONTINUE", "RETURN", "VAR", "GROUP",
];

/// Control words that come between arguments.
const INLINE: &[&str] = &["IN", "IN RANGE", "IN ENUMERATE", "IN ZIP", "ELSE", "ELSE IF", "AND", "AS"];

/// Cells of a line, as byte ranges: split at a tab or two or more spaces.
fn cells(line: &str) -> Vec<Range<usize>> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && (b[i] == b' ' || b[i] == b'\t') {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let start = i;
        while i < b.len() {
            let sep = b[i] == b'\t' || (b[i] == b' ' && (i + 1 >= b.len() || b[i + 1] == b' ' || b[i + 1] == b'\t'));
            if sep {
                break;
            }
            i += 1;
        }
        out.push(start..i);
    }
    out
}

/// Where a `${..}`, `@{..}`, `&{..}` or `%{..}` starting at `i` ends (past its `}` and any
/// `[item]` after it), braces nested.
fn variable_end(b: &[u8], i: usize) -> Option<usize> {
    if i + 1 >= b.len() || !matches!(b[i], b'$' | b'@' | b'&' | b'%') || b[i + 1] != b'{' {
        return None;
    }
    let mut depth = 0;
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    j += 1;
                    while j < b.len() && b[j] == b'[' {
                        let close = b[j..].iter().position(|c| *c == b']')?;
                        j += close + 1;
                    }
                    return Some(j);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// The lines of `source` with their byte offset, without line endings.
fn lines(source: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut pos = 0;
    source.split_inclusive('\n').map(move |l| {
        let at = pos;
        pos += l.len();
        (at, l.trim_end_matches(['\n', '\r']))
    })
}

struct Out(Vec<Span>);

impl Out {
    fn push(&mut self, start: usize, end: usize, name: &str) {
        if let Some(highlight) = highlight_id(name).filter(|_| end > start) {
            self.0.push(Span { start, end, highlight });
        }
    }

    /// A cell colored `base` (None: no color), its variables and escapes colored on their own.
    fn text(&mut self, line: &str, at: usize, cell: Range<usize>, base: Option<&str>) {
        let b = line.as_bytes();
        let mut run = cell.start;
        let mut i = cell.start;
        while i < cell.end {
            let special = if b[i] == b'\\' && i + 1 < cell.end {
                Some((i + 2, "escape"))
            } else {
                variable_end(b, i).filter(|e| *e <= cell.end).map(|e| (e, "variable.parameter"))
            };
            match special {
                Some((end, name)) => {
                    if let Some(base) = base {
                        self.push(at + run, at + i, base);
                    }
                    self.push(at + i, at + end, name);
                    i = end;
                    run = end;
                }
                None => i += line[i..].chars().next().map_or(1, char::len_utf8),
            }
        }
        if let Some(base) = base {
            self.push(at + run, at + cell.end, base);
        }
    }
}

/// Whether a cell is only a variable, maybe with `=` after it: an assignment.
fn is_assignment(cell: &str) -> bool {
    let cell = cell.trim_end_matches('=').trim_end();
    variable_end(cell.as_bytes(), 0) == Some(cell.len())
}

/// Colored runs of a Robot Framework file.
pub fn spans(source: &[u8]) -> Vec<Span> {
    let source = String::from_utf8_lossy(source);
    let mut out = Out(Vec::new());
    let mut current: Option<Section> = None;
    for (at, line) in lines(&source) {
        if line.starts_with('*') {
            current = section(line);
            out.push(at, at + line.trim_end().len(), "text.title");
            continue;
        }
        if current == Some(Section::Comments) {
            out.push(at, at + line.len(), "comment");
            continue;
        }
        let indented = line.starts_with([' ', '\t']);
        let list = cells(line);
        // A setting's name, while its value cells follow.
        let mut setting: Option<String> = None;
        // The keyword of a step is passed: what follows is arguments.
        let mut called = false;
        for (n, cell) in list.iter().enumerate() {
            let text = &line[cell.clone()];
            if text.starts_with('#') {
                out.push(at + cell.start, at + line.len(), "comment");
                break;
            }
            if text == "..." {
                out.push(at + cell.start, at + cell.end, "punctuation");
                called = true;
                continue;
            }
            match current {
                Some(Section::Settings) if n == 0 && !indented => {
                    out.push(at + cell.start, at + cell.end, "keyword");
                    setting = Some(text.to_ascii_lowercase());
                }
                Some(Section::Settings) if n == 1 && matches!(setting.as_deref(), Some("library" | "resource" | "variables")) => {
                    out.text(line, at, cell.clone(), Some("module"));
                }
                Some(Section::Variables) if n == 0 && !indented => out.text(line, at, cell.clone(), None),
                Some(Section::Steps) if n == 0 && !indented => out.text(line, at, cell.clone(), Some("function")),
                Some(Section::Steps) if text.starts_with('[') && text.ends_with(']') && !called => {
                    out.push(at + cell.start, at + cell.end, "attribute");
                    called = true;
                }
                Some(Section::Steps) if !called && is_assignment(text) => out.text(line, at, cell.clone(), None),
                Some(Section::Steps) if !called && CONTROL.contains(&text) => {
                    out.push(at + cell.start, at + cell.end, "keyword");
                    // ELSE, TRY, FINALLY and END may have a step after them on the same line.
                    called = !matches!(text, "ELSE" | "TRY" | "FINALLY" | "END");
                }
                Some(Section::Steps) if !called => {
                    // Given/When/Then/And/But in front of a keyword name.
                    let prefix = ["Given ", "When ", "Then ", "And ", "But "].iter().find(|p| text.len() > p.len() && text[..p.len()].eq_ignore_ascii_case(p));
                    let mut name = cell.clone();
                    if let Some(p) = prefix {
                        out.push(at + cell.start, at + cell.start + p.len() - 1, "keyword");
                        name.start += p.len();
                    }
                    out.text(line, at, name, Some("function"));
                    called = true;
                }
                Some(Section::Steps) if INLINE.contains(&text) => out.push(at + cell.start, at + cell.end, "keyword"),
                _ => argument(&mut out, line, at, cell.clone()),
            }
        }
    }
    out.0
}

/// An argument: `name=value` shows the name as a property; variables everywhere.
fn argument(out: &mut Out, line: &str, at: usize, cell: Range<usize>) {
    let text = &line[cell.clone()];
    if let Some(eq) = text.find('=')
        && eq > 0
        && text[..eq].bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        out.push(at + cell.start, at + cell.start + eq, "property");
        out.text(line, at, cell.start + eq + 1..cell.end, None);
        return;
    }
    out.text(line, at, cell, None);
}

/// The definitions of a Robot Framework file for the outline and Go to Symbol: sections as
/// modules holding their tests, tasks and keywords (functions) and variables (constants).
/// Each is (name, kind, bytes it covers, byte of its name).
pub fn definitions(source: &[u8]) -> Vec<(String, String, Range<usize>, usize)> {
    let source = String::from_utf8_lossy(source);
    let mut out: Vec<(String, String, Range<usize>, usize)> = Vec::new();
    // Indexes of the open section and the open definition in `out`, to close them.
    let (mut open_section, mut open_def): (Option<usize>, Option<usize>) = (None, None);
    let mut current: Option<Section> = None;
    let mut last_end = 0;
    for (at, line) in lines(&source) {
        let content_end = at + line.len();
        if line.starts_with('*') {
            if let Some(d) = open_def.take() {
                out[d].2.end = last_end;
            }
            if let Some(s) = open_section.take() {
                out[s].2.end = last_end;
            }
            current = section(line);
            let name = line.trim_matches(|c: char| c == '*' || c.is_whitespace()).to_string();
            open_section = Some(out.len());
            out.push((name, "module".into(), at..content_end, at));
            last_end = content_end;
            continue;
        }
        let first = cells(line).into_iter().next();
        let starts = !line.starts_with([' ', '\t']) && first.as_ref().is_some_and(|c| !line[c.clone()].starts_with('#') && &line[c.clone()] != "...");
        if starts && let Some(cell) = first {
            match current {
                Some(Section::Steps) => {
                    if let Some(d) = open_def.take() {
                        out[d].2.end = last_end;
                    }
                    open_def = Some(out.len());
                    out.push((line[cell.clone()].to_string(), "function".into(), at..content_end, at));
                }
                Some(Section::Variables) => {
                    let name = line[cell].trim_end_matches('=').trim_end().to_string();
                    out.push((name, "constant".into(), at..content_end, at));
                }
                _ => {}
            }
        }
        if !line.trim().is_empty() {
            last_end = content_end;
        }
    }
    for i in [open_def, open_section].into_iter().flatten() {
        out[i].2.end = last_end;
    }
    out
}

/// The tests and tasks of a suite, for Run Test: name, first line and last line (from 0),
/// the last being the last non-blank line of its steps. Keywords are not tests.
pub fn tests(source: &str) -> Vec<(String, usize, usize)> {
    let mut out: Vec<(String, usize, usize)> = Vec::new();
    let mut in_tests = false;
    // Whether the last entry is still open (its steps may follow).
    let mut open = false;
    for (n, (_, line)) in lines(source).enumerate() {
        if line.starts_with('*') {
            let name = line.trim_matches(|c: char| c == '*' || c.is_whitespace()).to_ascii_lowercase();
            in_tests = matches!(name.as_str(), "test cases" | "test case" | "tasks" | "task");
            open = false;
            continue;
        }
        if !in_tests || line.trim().is_empty() {
            continue;
        }
        let first = cells(line).into_iter().next();
        let starts = !line.starts_with([' ', '\t']) && first.as_ref().is_some_and(|c| !line[c.clone()].starts_with('#') && &line[c.clone()] != "...");
        match first {
            Some(cell) if starts => {
                out.push((line[cell].to_string(), n, n));
                open = true;
            }
            _ if open => {
                if let Some(last) = out.last_mut() {
                    last.2 = n;
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::name_of;

    #[test]
    fn tests_are_found_in_test_and_task_sections_only() {
        let found = super::tests(SUITE);
        assert_eq!(found, [("Valid Login".to_string(), 8, 14)]);
        assert!(super::tests("*** Keywords ***\nK\n    Log    x\n").is_empty());
        assert_eq!(super::tests("*** Tasks ***\nA\n    Log    1\n\nB\n    Log    2\n"), [("A".to_string(), 1, 2), ("B".to_string(), 4, 5)]);
    }

    fn colored(src: &str) -> Vec<(&str, &'static str)> {
        spans(src.as_bytes()).iter().map(|s| (&src[s.start..s.end], name_of(s.highlight))).collect()
    }

    const SUITE: &str = "*** Settings ***\nLibrary    SeleniumLibrary    timeout=5s\nResource    ${CURDIR}/common.resource\n\n*** Variables ***\n${URL}    https://example.com\n\n*** Test Cases ***\nValid Login\n    [Tags]    smoke\n    Given Open Browser    ${URL}    chrome\n    ${title}=    Get Title\n    FOR    ${i}    IN RANGE    3\n        Log    ${i}    # each one\n    END\n\n*** Keywords ***\nOpen Login Page\n    [Arguments]    ${user}\n    Go To    ${URL}/login\n    ...    retry=2\n";

    #[test]
    fn a_suite_is_colored_by_section_and_cell() {
        let c = colored(SUITE);
        for want in [
            ("*** Settings ***", "text.title"),
            ("Library", "keyword"),
            ("SeleniumLibrary", "module"),
            ("timeout", "property"),
            ("${CURDIR}", "variable.parameter"),
            ("/common.resource", "module"),
            ("${URL}", "variable.parameter"),
            ("Valid Login", "function"),
            ("[Tags]", "attribute"),
            ("Given", "keyword"),
            ("Open Browser", "function"),
            ("${title}", "variable.parameter"),
            ("Get Title", "function"),
            ("FOR", "keyword"),
            ("IN RANGE", "keyword"),
            ("Log", "function"),
            ("# each one", "comment"),
            ("END", "keyword"),
            ("[Arguments]", "attribute"),
            ("...", "punctuation"),
            ("retry", "property"),
        ] {
            assert!(c.contains(&want), "{want:?} not in {c:?}");
        }
        // smoke and chrome are plain arguments.
        assert!(!c.iter().any(|(t, _)| *t == "smoke" || *t == "chrome"), "{c:?}");
    }

    #[test]
    fn nested_variables_items_and_escapes() {
        let c = colored("*** Test Cases ***\nT\n    Log    ${user}[name] and @{list}[0] \\${not}\n");
        assert!(c.contains(&("${user}[name]", "variable.parameter")), "{c:?}");
        assert!(c.contains(&("@{list}[0]", "variable.parameter")), "{c:?}");
        assert!(c.contains(&("\\$", "escape")), "{c:?}");
        let c = colored("*** Test Cases ***\nT\n    Log    ${a${b}}\n");
        assert!(c.contains(&("${a${b}}", "variable.parameter")), "{c:?}");
    }

    #[test]
    fn the_outline_has_sections_tests_keywords_and_variables() {
        let defs = definitions(SUITE.as_bytes());
        let names: Vec<(&str, &str)> = defs.iter().map(|d| (d.0.as_str(), d.1.as_str())).collect();
        assert_eq!(
            names,
            [
                ("Settings", "module"),
                ("Variables", "module"),
                ("${URL}", "constant"),
                ("Test Cases", "module"),
                ("Valid Login", "function"),
                ("Keywords", "module"),
                ("Open Login Page", "function"),
            ]
        );
        // A test covers its steps and stays inside its section.
        let test = &defs[4];
        assert!(SUITE[test.2.clone()].ends_with("    END"), "{:?}", &SUITE[test.2.clone()]);
        assert!(defs[3].2.start <= test.2.start && test.2.end <= defs[3].2.end);
        assert!(SUITE[defs[6].2.clone()].ends_with("retry=2"));
    }
}
