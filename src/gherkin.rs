//! Gherkin feature files (.feature), Karate's included: colors and the outline from a small
//! lexer, as no tree-sitter grammar for Gherkin is published as a crate. Karate steps get
//! their verbs (def, match, url, method ...) colored, and their JavaScript and JSON values,
//! doc strings among them, colored as expressions.

use std::ops::Range;

use crate::syntax::{Span, highlight_id};

/// Headings a line can open with, longest first so `Scenario Outline:` wins over `Scenario:`.
const HEADINGS: &[&str] = &[
    "Scenario Outline:",
    "Scenario Template:",
    "Background:",
    "Scenario:",
    "Examples:",
    "Scenarios:",
    "Example:",
    "Feature:",
    "Ability:",
    "Business Need:",
    "Rule:",
];

const STEPS: &[&str] = &["Given ", "When ", "Then ", "And ", "But ", "* "];

/// Karate's step verbs.
pub(crate) const VERBS: &[&str] = &[
    "def", "set", "remove", "replace", "text", "json", "string", "xml", "xmlstring", "yaml", "csv", "copy", "table", "bytes", "match", "assert", "print",
    "call", "callonce", "eval", "configure", "url", "path", "param", "params", "header", "headers", "cookie", "cookies", "form", "multipart", "soap",
    "method", "status", "request", "retry", "listen", "doc", "driver", "robot", "if",
];

/// Verbs whose next word is a variable they set.
pub(crate) const SETTERS: &[&str] = &["def", "set", "remove", "replace", "text", "json", "string", "xml", "xmlstring", "yaml", "csv", "copy", "table", "bytes"];

/// Words after a Karate verb that belong to it: `match each`, `form field`, `retry until` ...
const VERB_WORDS: &[&str] = &["each", "field", "fields", "file", "files", "entity", "action", "until"];

/// Words of `match` between its two values.
const MATCH_WORDS: &[&str] = &["contains", "!contains", "only", "any", "deep", "within"];

/// Names Karate gives values in every scenario.
pub(crate) const BUILTINS: &[&str] = &[
    "karate", "driver", "response", "responseStatus", "responseHeaders", "responseCookies", "responseTime", "responseBytes", "responseType",
    "requestTimeStamp", "__arg", "__loop", "__row", "__num", "this",
];

const JS_KEYWORDS: &[&str] = &["function", "var", "let", "const", "return", "if", "else", "for", "while", "new", "typeof", "in", "of"];

struct Out(Vec<Span>);

impl Out {
    fn push(&mut self, start: usize, end: usize, name: &str) {
        if let Some(highlight) = highlight_id(name).filter(|_| end > start) {
            self.0.push(Span { start, end, highlight });
        }
    }

    /// `line[from..to]` as an expression: strings (JSON keys as properties), numbers,
    /// true/false/null, Karate's names, calls, `<placeholders>`; with `matching`, the words
    /// of `match` too.
    fn expression(&mut self, line: &str, at: usize, from: usize, to: usize, matching: bool) {
        let b = line.as_bytes();
        let mut i = from;
        while i < to {
            let c = b[i];
            if c == b'\'' || c == b'"' || c == b'`' {
                let mut end = i + 1;
                while end < to && b[end] != c {
                    end += if b[end] == b'\\' { 2 } else { 1 };
                }
                let end = (end + 1).min(to);
                let after = line[end..to].trim_start();
                let name = if after.starts_with(':') {
                    "property"
                } else if line[i + 1..end].starts_with('#') {
                    // Karate's fuzzy markers ('#string', '#? _ > 0') and embedded '#(expr)'.
                    "string.special"
                } else {
                    "string"
                };
                self.push(at + i, at + end, name);
                i = end;
            } else if c == b'<' && let Some(len) = placeholder(&line[i..to]) {
                self.push(at + i, at + i + len, "variable.parameter");
                i += len;
            } else if c.is_ascii_digit() && (i == from || !is_word(b[i - 1])) {
                let len = line[i..to].bytes().take_while(|c| c.is_ascii_alphanumeric() || *c == b'.' || *c == b'_').count();
                self.push(at + i, at + i + len, "number");
                i += len;
            } else if is_word(c) || (c == b'!' && line[i..to].starts_with("!contains")) {
                let len = 1 + line[i + 1..to].bytes().take_while(|c| is_word(*c)).count();
                let word = &line[i..i + len];
                let name = if word == "true" || word == "false" {
                    Some("boolean")
                } else if word == "null" || word == "undefined" {
                    Some("constant.builtin")
                } else if (word == "call" || word == "callonce") && (i == from || b[i - 1] != b'.') {
                    // `* def x = call read(...)`: Karate's call, not a JavaScript name.
                    Some("function.builtin")
                } else if (matching && MATCH_WORDS.contains(&word)) || (JS_KEYWORDS.contains(&word) && (i == from || b[i - 1] != b'.')) {
                    Some("keyword")
                } else if BUILTINS.contains(&word) && (i == from || b[i - 1] != b'.') {
                    Some("variable.builtin")
                } else if b.get(i + len) == Some(&b'(') {
                    Some("function")
                } else {
                    None
                };
                if let Some(name) = name {
                    self.push(at + i, at + i + len, name);
                }
                i += len;
            } else if matches!(c, b'=' | b'!' | b'<' | b'>' | b'+' | b'-' | b'&' | b'|') {
                let len = line[i..to].bytes().take_while(|c| matches!(c, b'=' | b'!' | b'<' | b'>' | b'+' | b'-' | b'&' | b'|')).count();
                self.push(at + i, at + i + len, "operator");
                i += len;
            } else {
                i += line[i..].chars().next().map_or(1, char::len_utf8);
            }
        }
    }
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$'
}

/// The length of a Scenario Outline `<placeholder>` at the start of `text`.
fn placeholder(text: &str) -> Option<usize> {
    let close = text.find('>')?;
    let inner = &text[1..close];
    let ok = !inner.is_empty() && !inner.starts_with(' ') && !inner.ends_with(' ') && inner.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b' ' | b'.'));
    ok.then_some(close + 1)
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

/// The heading a trimmed line opens with.
fn heading(trimmed: &str) -> Option<&'static str> {
    HEADINGS.iter().copied().find(|h| trimmed.starts_with(h))
}

/// Colored runs of a feature file.
pub fn spans(source: &[u8]) -> Vec<Span> {
    let source = String::from_utf8_lossy(source);
    let mut out = Out(Vec::new());
    // Inside a doc string: the fence that closes it.
    let mut doc: Option<&str> = None;
    // The next table row is the head of an Examples table.
    let mut examples_head = false;
    for (at, line) in lines(&source) {
        let indent = line.len() - line.trim_start().len();
        let trimmed = line.trim();
        let end = indent + trimmed.len();
        if let Some(fence) = doc {
            if trimmed.starts_with(fence) {
                out.push(at + indent, at + end, "string");
                doc = None;
            } else {
                out.expression(line, at, indent, end, false);
            }
            continue;
        }
        if trimmed.starts_with("\"\"\"") || trimmed.starts_with("```") {
            let fence = if trimmed.starts_with("```") { "```" } else { "\"\"\"" };
            out.push(at + indent, at + end, "string");
            doc = Some(fence);
            continue;
        }
        if trimmed.starts_with('#') {
            out.push(at + indent, at + end, "comment");
            continue;
        }
        if trimmed.starts_with('@') {
            tags(&mut out, line, at, indent, end);
            continue;
        }
        if trimmed.starts_with('|') {
            table_row(&mut out, line, at, indent, end, examples_head);
            examples_head = false;
            continue;
        }
        if let Some(h) = heading(trimmed) {
            out.push(at + indent, at + indent + h.len(), "keyword");
            let title = match h {
                "Feature:" | "Ability:" | "Business Need:" => "text.title",
                "Rule:" => "type",
                "Examples:" | "Scenarios:" => "",
                _ => "function",
            };
            let start = indent + h.len();
            let start = start + (line[start..end].len() - line[start..end].trim_start().len());
            if !title.is_empty() {
                out.push(at + start, at + end, title);
            }
            examples_head = h == "Examples:" || h == "Scenarios:";
            continue;
        }
        if let Some(step) = STEPS.iter().find(|s| trimmed.starts_with(*s)) {
            out.push(at + indent, at + indent + step.trim_end().len(), "keyword");
            karate_step(&mut out, line, at, indent + step.len(), end);
        }
        // Anything else is a description: plain text.
    }
    out.0
}

/// A tags line: `@smoke @ignore # why`.
fn tags(out: &mut Out, line: &str, at: usize, from: usize, to: usize) {
    let b = line.as_bytes();
    let mut i = from;
    while i < to {
        if b[i] == b'#' {
            out.push(at + i, at + to, "comment");
            return;
        }
        if b[i] == b'@' {
            let len = line[i..to].find(char::is_whitespace).unwrap_or(to - i);
            out.push(at + i, at + i + len, "attribute");
            i += len;
        } else {
            i += 1;
        }
    }
}

/// A table row: pipes as punctuation, the head of an Examples table as properties, other
/// cells as expressions.
fn table_row(out: &mut Out, line: &str, at: usize, from: usize, to: usize, head: bool) {
    let b = line.as_bytes();
    let mut cell = from;
    for i in from..to {
        if b[i] == b'|' && (i == from || b[i - 1] != b'\\') {
            if i > cell {
                let text = &line[cell..i];
                let (s, e) = (cell + (text.len() - text.trim_start().len()), cell + text.trim_end().len());
                if head {
                    out.push(at + s, at + e, "property");
                } else {
                    out.expression(line, at, s, e, false);
                }
            }
            out.push(at + i, at + i + 1, "punctuation");
            cell = i + 1;
        }
    }
}

/// What follows a step keyword: a Karate verb and its values, or a plain Gherkin step whose
/// strings, numbers and placeholders are colored.
fn karate_step(out: &mut Out, line: &str, at: usize, from: usize, to: usize) {
    let word_end = |s: usize| s + line[s..to].bytes().take_while(|c| !c.is_ascii_whitespace() && *c != b'(').count();
    let skip = |s: usize| s + line[s..to].bytes().take_while(|c| c.is_ascii_whitespace()).count();
    let verb_end = word_end(from);
    let verb = &line[from..verb_end];
    if !VERBS.contains(&verb) || line[verb_end..to].trim_start().starts_with('=') {
        out.expression(line, at, from, to, false);
        return;
    }
    let mut i = verb_end;
    let mut verb_to = verb_end;
    let next = skip(i);
    let next_end = word_end(next);
    if VERB_WORDS.contains(&&line[next..next_end]) {
        verb_to = next_end;
        i = next_end;
    }
    out.push(at + from, at + verb_to, if verb == "if" { "keyword" } else { "function.builtin" });
    match verb {
        _ if SETTERS.contains(&verb) => {
            let name = skip(i);
            let name_end = name + line[name..to].bytes().take_while(|c| !c.is_ascii_whitespace() && *c != b'=').count();
            out.push(at + name, at + name_end, "variable.parameter");
            out.expression(line, at, name_end, to, false);
        }
        "method" => {
            let s = skip(i);
            out.push(at + s, at + word_end(s), "constant");
        }
        "status" => out.expression(line, at, i, to, false),
        _ => out.expression(line, at, i, to, verb == "match"),
    }
}

/// The definitions of a feature file for the outline and Go to Symbol: the feature as a
/// module holding its rules (classes) and its background and scenarios (functions). Each is
/// (name, kind, bytes it covers, byte of its name).
pub fn definitions(source: &[u8]) -> Vec<(String, String, Range<usize>, usize)> {
    let source = String::from_utf8_lossy(source);
    let mut out: Vec<(String, String, Range<usize>, usize)> = Vec::new();
    // Open definitions by level (feature 0, rule 1, scenario 2): their index in `out`.
    let mut open: [Option<usize>; 3] = [None; 3];
    let mut last_end = 0;
    let mut doc: Option<&str> = None;
    for (at, line) in lines(&source) {
        let trimmed = line.trim();
        let content_end = at + line.trim_end().len();
        if let Some(fence) = doc {
            if trimmed.starts_with(fence) {
                doc = None;
            }
            last_end = content_end;
            continue;
        }
        if trimmed.starts_with("\"\"\"") || trimmed.starts_with("```") {
            doc = Some(if trimmed.starts_with("```") { "```" } else { "\"\"\"" });
            last_end = content_end;
            continue;
        }
        let found = heading(trimmed).and_then(|h| {
            let level = match h {
                "Feature:" | "Ability:" | "Business Need:" => 0,
                "Rule:" => 1,
                "Examples:" | "Scenarios:" => return None,
                _ => 2,
            };
            Some((h, level))
        });
        if let Some((h, level)) = found {
            for slot in open.iter_mut().skip(level) {
                if let Some(d) = slot.take() {
                    out[d].2.end = last_end;
                }
            }
            let title = trimmed[h.len()..].trim();
            let name = if title.is_empty() { h.trim_end_matches(':').to_string() } else { title.to_string() };
            let kind = ["module", "class", "function"][level];
            let name_at = at + line.len() - line.trim_start().len();
            open[level] = Some(out.len());
            out.push((name, kind.into(), at..content_end, name_at));
        }
        if !trimmed.is_empty() {
            last_end = content_end;
        }
    }
    for d in open.into_iter().flatten() {
        out[d].2.end = last_end;
    }
    out
}

/// The scenarios of a feature (Scenario, Scenario Outline, Example; not Background), for
/// Run Test: name, heading line and last line (from 0).
pub fn scenarios(source: &str) -> Vec<(String, usize, usize)> {
    let line_of = |byte: usize| source[..byte.min(source.len())].matches('\n').count();
    definitions(source.as_bytes())
        .into_iter()
        .filter(|(_, kind, _, at)| kind == "function" && !source[*at..].starts_with("Background:"))
        .map(|(name, _, range, at)| (name, line_of(at), line_of(range.end.saturating_sub(1).max(at))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::name_of;

    #[test]
    fn scenarios_leave_out_the_background() {
        let src = "Feature: F\n  Background:\n    * def a = 1\n  Scenario: one\n    * print 1\n\n  Scenario Outline: two <n>\n    * print 2\n    Examples:\n      | n |\n      | 1 |\n";
        assert_eq!(scenarios(src), [("one".to_string(), 3, 4), ("two <n>".to_string(), 6, 10)]);
    }

    fn colored(src: &str) -> Vec<(&str, &'static str)> {
        spans(src.as_bytes()).iter().map(|s| (&src[s.start..s.end], name_of(s.highlight))).collect()
    }

    const KARATE: &str = "@users @smoke\nFeature: Users API\n\n  Background:\n    * url baseUrl\n    * def token = call read('classpath:auth.feature')\n\n  Scenario: get a user # not a comment\n    Given path 'users', 1\n    And header Authorization = 'Bearer ' + token.id\n    When method get\n    Then status 200\n    And match response == { id: '#number', name: '#string', active: true }\n    And match each response.tags contains 'a'\n    * def body =\n      \"\"\"\n      { \"name\": \"x\", \"age\": 3 }\n      \"\"\"\n\n  Scenario Outline: create <name>\n    * request { name: '<name>' }\n    # a comment\n    Examples:\n      | name | age |\n      | bob  | 4   |\n";

    #[test]
    fn a_karate_feature_is_colored() {
        let c = colored(KARATE);
        for want in [
            ("@users", "attribute"),
            ("Feature:", "keyword"),
            ("Users API", "text.title"),
            ("Background:", "keyword"),
            ("*", "keyword"),
            ("url", "function.builtin"),
            ("def", "function.builtin"),
            ("token", "variable.parameter"),
            ("call", "function.builtin"),
            ("read", "function"),
            ("'classpath:auth.feature'", "string"),
            ("get a user # not a comment", "function"),
            ("Given", "keyword"),
            ("path", "function.builtin"),
            ("'users'", "string"),
            ("1", "number"),
            ("header", "function.builtin"),
            ("method", "function.builtin"),
            ("get", "constant"),
            ("200", "number"),
            ("match", "function.builtin"),
            ("response", "variable.builtin"),
            ("==", "operator"),
            ("'#number'", "string.special"),
            ("true", "boolean"),
            ("match each", "function.builtin"),
            ("contains", "keyword"),
            ("\"\"\"", "string"),
            ("\"name\"", "property"),
            ("\"x\"", "string"),
            ("3", "number"),
            ("Scenario Outline:", "keyword"),
            ("'<name>'", "string"),
            ("# a comment", "comment"),
            ("Examples:", "keyword"),
            ("|", "punctuation"),
            ("age", "property"),
            ("bob", ""),
        ] {
            if want.1.is_empty() {
                assert!(!c.iter().any(|(t, _)| *t == want.0), "{want:?} colored in {c:?}");
            } else {
                assert!(c.contains(&want), "{want:?} not in {c:?}");
            }
        }
    }

    #[test]
    fn a_plain_gherkin_step_colors_strings_numbers_and_placeholders() {
        let c = colored("Feature: F\n  Scenario Outline: S\n    Given the user \"bob\" has <count> items and 3 carts\n");
        assert!(c.contains(&("\"bob\"", "string")), "{c:?}");
        assert!(c.contains(&("<count>", "variable.parameter")), "{c:?}");
        assert!(c.contains(&("3", "number")), "{c:?}");
        // The words stay plain: `the` is not a Karate verb.
        assert!(!c.iter().any(|(t, _)| *t == "the" || *t == "user"), "{c:?}");
    }

    #[test]
    fn the_outline_has_the_feature_rules_and_scenarios() {
        let src = "Feature: Shop\n  Background:\n    * def a = 1\n  Rule: pay\n    Scenario: card\n      * def b =\n        \"\"\"\n        Scenario: not one\n        \"\"\"\n    Scenario Outline: cash\n      * print 1\n";
        let defs = definitions(src.as_bytes());
        let names: Vec<(&str, &str)> = defs.iter().map(|d| (d.0.as_str(), d.1.as_str())).collect();
        assert_eq!(names, [("Shop", "module"), ("Background", "function"), ("pay", "class"), ("card", "function"), ("cash", "function")]);
        assert!(src[defs[1].2.clone()].ends_with("def a = 1"));
        assert!(src[defs[3].2.clone()].ends_with("\"\"\""));
        assert!(src[defs[2].2.clone()].ends_with("print 1") && defs[0].2.end == defs[2].2.end);
    }
}
