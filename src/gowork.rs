//! go.work colors from a small lexer: no tree-sitter grammar for go.work is published as a
//! crate, and go.mod's grammar (which colors go.mod files) has no `use` directive. The colors
//! match go.mod's: directives as keywords, module paths, versions as strings, folders as
//! special strings, `=>`, parentheses and comments.

use crate::syntax::{highlight_id, Span};

/// The directives a go.work file may hold.
const DIRECTIVES: &[&[u8]] = &[b"go", b"toolchain", b"godebug", b"use", b"replace"];

/// Colored runs of a go.work file.
pub fn spans(source: &[u8]) -> Vec<Span> {
    let mut out = Vec::new();
    // The directive whose `( ... )` block the line is in.
    let mut block: Option<&[u8]> = None;
    let mut pos = 0;
    for line in source.split_inclusive(|&b| b == b'\n') {
        let text_end = line.len() - line.iter().rev().take_while(|b| **b == b'\n' || **b == b'\r').count();
        let mut directive = block;
        let mut first = block.is_none();
        let mut i = 0;
        while i < text_end {
            let b = line[i];
            let at = pos + i;
            if b.is_ascii_whitespace() {
                i += 1;
            } else if line[i..].starts_with(b"//") {
                push(&mut out, at, pos + text_end, "comment");
                break;
            } else if line[i..].starts_with(b"=>") {
                push(&mut out, at, at + 2, "operator");
                i += 2;
            } else if b == b'(' || b == b')' {
                push(&mut out, at, at + 1, "punctuation");
                block = if b == b'(' { directive } else { None };
                i += 1;
            } else if b == b'"' || b == b'`' {
                let mut end = i + 1;
                while end < text_end && line[end] != b {
                    end += if b == b'"' && line[end] == b'\\' { 2 } else { 1 };
                }
                let end = (end + 1).min(text_end);
                push(&mut out, at, pos + end, "string");
                first = false;
                i = end;
            } else {
                let len = line[i..text_end]
                    .iter()
                    .position(|c| c.is_ascii_whitespace() || *c == b'(' || *c == b')')
                    .unwrap_or(text_end - i);
                let word = &line[i..i + len];
                let name = if first && DIRECTIVES.contains(&word) {
                    directive = Some(word);
                    "keyword"
                } else {
                    kind(directive, word)
                };
                push(&mut out, at, at + len, name);
                first = false;
                i += len;
            }
        }
        pos += line.len();
    }
    out
}

/// What a word after a directive is.
fn kind(directive: Option<&[u8]>, word: &[u8]) -> &'static str {
    match directive {
        Some(b"go" | b"toolchain") => "string",
        Some(b"use") => "string.special",
        _ if word.starts_with(b".") || word.starts_with(b"/") => "string.special",
        _ if word.len() > 1 && word[0] == b'v' && word[1].is_ascii_digit() => "string",
        _ => "module",
    }
}

fn push(out: &mut Vec<Span>, start: usize, end: usize, name: &str) {
    if let Some(highlight) = highlight_id(name).filter(|_| end > start) {
        out.push(Span { start, end, highlight });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colored(src: &str) -> Vec<(&str, &'static str)> {
        let names = ["keyword", "string", "string.special", "module", "operator", "punctuation", "comment"];
        spans(src.as_bytes())
            .iter()
            .map(|s| (&src[s.start..s.end], *names.iter().find(|n| highlight_id(n) == Some(s.highlight)).unwrap()))
            .collect()
    }

    #[test]
    fn a_workspace_is_colored_like_a_module_file() {
        let src = "go 1.24.0 // the version\n\ntoolchain go1.24.2\n\nuse (\n\t./api\n\t./store\n)\n\nuse ./tools\n\nreplace example.com/x v1.0.0 => ../x\n";
        assert_eq!(
            colored(src),
            vec![
                ("go", "keyword"),
                ("1.24.0", "string"),
                ("// the version", "comment"),
                ("toolchain", "keyword"),
                ("go1.24.2", "string"),
                ("use", "keyword"),
                ("(", "punctuation"),
                ("./api", "string.special"),
                ("./store", "string.special"),
                (")", "punctuation"),
                ("use", "keyword"),
                ("./tools", "string.special"),
                ("replace", "keyword"),
                ("example.com/x", "module"),
                ("v1.0.0", "string"),
                ("=>", "operator"),
                ("../x", "string.special"),
            ]
        );
    }

    #[test]
    fn a_quoted_path_and_crlf_lines() {
        assert_eq!(
            colored("use \"./my dir\"\r\n"),
            vec![("use", "keyword"), ("\"./my dir\"", "string")]
        );
    }
}
