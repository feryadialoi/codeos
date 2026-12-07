//! Bend 2 colors from a small lexer. The tree-sitter grammar CodeOS ships reads Bend 1, so
//! Bend 2 forms (`import ./x.bend as M`, `law`, `{==}`, `0n`, `1n+p`, `+a: Nat`, `%e : P`)
//! become parse errors and lose their colors line by line. Each token here is colored by
//! itself and the word before it, so the same form always gets the same color.

use crate::syntax::{highlight_id, Span};

const KEYWORDS: &[&[u8]] = &[
    b"import", b"as", b"type", b"is", b"def", b"law", b"for", b"exs", b"where", b"match", b"case", b"do",
    b"return",
];

/// Kinds and quantities, the types the language itself defines.
const BUILTIN_TYPES: &[&[u8]] = &[b"Type", b"Data", b"Kind", b"Quant"];

const OPERATOR_CHARS: &[u8] = b"=+-*/%<>!&|^~@$\\";

/// Colored runs of a Bend 2 file.
pub fn spans(source: &[u8]) -> Vec<Span> {
    let mut out = Vec::new();
    // The keyword before the current word, for what a name after it is.
    let mut after: Option<&[u8]> = None;
    let mut i = 0;
    while i < source.len() {
        let b = source[i];
        if b == b'\n' {
            after = None;
            i += 1;
        } else if b.is_ascii_whitespace() {
            i += 1;
        } else if b == b'#' {
            let end = line_end(source, i);
            push(&mut out, i, end, "comment");
            i = end;
        } else if b == b'"' || b == b'\'' {
            let end = quoted(source, i);
            push(&mut out, i, end, "string");
            i = end;
        } else if b.is_ascii_digit() {
            let end = number(source, i);
            push(&mut out, i, end, "number");
            i = end;
        } else if b == b'&' && source.get(i + 1).is_some_and(u8::is_ascii_digit) {
            // A quantity: &0, &1, &2.
            let end = number(source, i + 1);
            push(&mut out, i, end, "number");
            i = end;
        } else if b == b'@' && source.get(i + 1).is_some_and(|c| c.is_ascii_alphabetic()) {
            // @unsafe
            let end = word(source, i + 1);
            push(&mut out, i, end, "attribute");
            i = end;
        } else if b == b'?' && source.get(i + 1).is_some_and(|c| starts_word(*c)) {
            // ?name prints the goal, ?TODO leaves it open.
            let end = word(source, i + 1);
            push(&mut out, i, end, "label");
            i = end;
        } else if b == b'.' && after == Some(b"import") && source.get(i + 1).is_some_and(|c| *c == b'/' || *c == b'.') {
            // A module path: ./file.bend
            let end = source[i..].iter().position(|c| c.is_ascii_whitespace()).map_or(source.len(), |n| i + n);
            push(&mut out, i, end, "string.special");
            i = end;
        } else if starts_word(b) {
            let end = word(source, i);
            let text = &source[i..end];
            let next = source.get(end).copied();
            if KEYWORDS.contains(&text) {
                push(&mut out, i, end, "keyword");
                after = Some(text);
            } else {
                push(&mut out, i, end, kind(text, after, next));
                after = None;
            }
            i = end;
        } else if OPERATOR_CHARS.contains(&b) {
            // A run of operator characters, up to a quantity (List<&2, Nat>).
            let mut end = i + 1;
            while end < source.len()
                && OPERATOR_CHARS.contains(&source[end])
                && !(source[end] == b'&' && source.get(end + 1).is_some_and(u8::is_ascii_digit))
            {
                end += 1;
            }
            push(&mut out, i, end, "operator");
            i = end;
        } else {
            if b"()[]{}:,;.".contains(&b) {
                push(&mut out, i, i + 1, "punctuation");
            }
            i += 1;
        }
    }
    out
}

/// What a name is, from the keyword before it and the character after it.
fn kind(text: &[u8], after: Option<&[u8]>, next: Option<u8>) -> &'static str {
    let last = text.rsplit(|c| *c == b'.').next().unwrap_or(text);
    let upper = last.first().is_some_and(u8::is_ascii_uppercase);
    match after {
        Some(b"def" | b"law") => return "function",
        Some(b"type") => return "type",
        Some(b"import" | b"as") => return "module",
        _ => {}
    }
    if BUILTIN_TYPES.contains(&text) {
        "type.builtin"
    } else if next == Some(b'{') && upper {
        "constructor"
    } else if next == Some(b'(') && !BUILTIN_TYPES.contains(&text) {
        "function"
    } else if upper {
        "type"
    } else {
        ""
    }
}

fn starts_word(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

/// The end of a name: letters, digits, `_` and `.` between parts (List.append), with a `?`
/// (def f?) or `!` before a call (f!(a)) kept on it.
fn word(source: &[u8], start: usize) -> usize {
    let mut i = start;
    while i < source.len() {
        let c = source[i];
        let next = source.get(i + 1).copied();
        let part = c.is_ascii_alphanumeric()
            || c == b'_'
            || (c == b'.' && next.is_some_and(starts_word))
            || ((c == b'?' || c == b'!') && next == Some(b'('));
        if !part {
            break;
        }
        i += 1;
    }
    i
}

/// The end of a literal: 42, 1.5, 3n, 0xff.
fn number(source: &[u8], start: usize) -> usize {
    let mut i = start;
    while i < source.len() {
        let c = source[i];
        let part = c.is_ascii_alphanumeric()
            || c == b'_'
            || (c == b'.' && source.get(i + 1).is_some_and(u8::is_ascii_digit));
        if !part {
            break;
        }
        i += 1;
    }
    i
}

/// The end of a string or character, past its closing quote (or the line's end).
fn quoted(source: &[u8], start: usize) -> usize {
    let quote = source[start];
    let mut i = start + 1;
    while i < source.len() && source[i] != quote && source[i] != b'\n' {
        i += if source[i] == b'\\' { 2 } else { 1 };
    }
    if source.get(i) == Some(&quote) { i + 1 } else { i.min(source.len()) }
}

fn line_end(source: &[u8], start: usize) -> usize {
    source[start..].iter().position(|c| *c == b'\n').map_or(source.len(), |n| start + n)
}

/// The top-level definitions of a Bend 2 file, for Go to Symbol, the outline and sticky
/// headers: name, kind, the bytes the definition covers, the name's first byte. A `def`
/// (also `@unsafe def`) is a function, a `law` an interface (a claim a def must meet), a
/// `type` a class. A definition runs to its last non-blank line before the next line that
/// starts at column 0.
pub fn definitions(source: &[u8]) -> Vec<(String, String, std::ops::Range<usize>, usize)> {
    // Each line's start and end (without its newline).
    let mut lines: Vec<(usize, usize)> = Vec::new();
    let mut pos = 0;
    for line in source.split_inclusive(|&b| b == b'\n') {
        let end = pos + line.len() - line.iter().rev().take_while(|b| **b == b'\n' || **b == b'\r').count();
        lines.push((pos, end));
        pos += line.len();
    }
    let mut out = Vec::new();
    for (n, &(start, end)) in lines.iter().enumerate() {
        let line = &source[start..end];
        let mut rest = line;
        if let Some(r) = rest.strip_prefix(b"@unsafe ") {
            rest = r.trim_ascii_start();
        }
        let Some((kind, keyword)) = [("function", "def "), ("interface", "law "), ("class", "type ")]
            .into_iter()
            .find(|(_, k)| rest.starts_with(k.as_bytes()))
        else {
            continue;
        };
        let at = start + (line.len() - rest.len()) + keyword.len();
        let at = at + source[at..end].iter().take_while(|b| **b == b' ').count();
        let name_end = word(source, at);
        if name_end == at {
            continue;
        }
        let name = String::from_utf8_lossy(&source[at..name_end]).trim_end_matches(['?', '!']).to_string();
        // The definition's last line: the last non-blank line before the next top-level one.
        let mut last = n;
        for (m, &(s, e)) in lines.iter().enumerate().skip(n + 1) {
            let text = &source[s..e];
            if text.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            if !text[0].is_ascii_whitespace() {
                break;
            }
            last = m;
        }
        out.push((name, kind.to_string(), start..lines[last].1, at));
    }
    out
}

/// The sticky header lines for `top` (0-based): the line of the definition `top` is inside,
/// when that line has scrolled above it.
pub fn headers(source: &[u8], top: usize) -> Vec<usize> {
    let row = |byte: usize| source[..byte].iter().filter(|b| **b == b'\n').count();
    definitions(source)
        .into_iter()
        .map(|(_, _, range, _)| (row(range.start), row(range.end)))
        .find(|&(first, last)| first < top && top <= last)
        .map(|(first, _)| vec![first])
        .unwrap_or_default()
}

fn push(out: &mut Vec<Span>, start: usize, end: usize, name: &str) {
    if let Some(highlight) = highlight_id(name).filter(|_| end > start) {
        out.push(Span { start, end, highlight });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::name_of;

    fn colored(src: &str) -> Vec<(&str, &'static str)> {
        spans(src.as_bytes())
            .iter()
            .filter(|s| !matches!(name_of(s.highlight), "punctuation" | "operator"))
            .map(|s| (&src[s.start..s.end], name_of(s.highlight)))
            .collect()
    }

    const PROOF: &str = "import Base\n\n# a law\nlaw limit_zero:\n  for xs: List<Nat>\n  {F.limit(0n, xs) == [] : List<Nat>}\n\ndef Laws.limit_zero(xs):\n  {==}\n\n@unsafe def f?(x: Nat) -> Nat:\n  match x:\n    case 0n:\n\n      0n\n    case 1n+p:\n      p\n\ntype Pair<-A: Type> is Type:\n  P{a: A, b: A}\n";

    #[test]
    fn defs_laws_and_types_are_definitions() {
        let got: Vec<(String, String, &str, &str)> = definitions(PROOF.as_bytes())
            .into_iter()
            .map(|(name, kind, r, at)| (name, kind, PROOF[r].lines().last().unwrap(), &PROOF[at..at + 3]))
            .collect();
        assert_eq!(
            got.iter().map(|(n, k, last, at)| (n.as_str(), k.as_str(), *last, *at)).collect::<Vec<_>>(),
            vec![
                ("limit_zero", "interface", "  {F.limit(0n, xs) == [] : List<Nat>}", "lim"),
                ("Laws.limit_zero", "function", "  {==}", "Law"),
                ("f", "function", "      p", "f?("),
                ("Pair", "class", "  P{a: A, b: A}", "Pai"),
            ]
        );
    }

    #[test]
    fn the_definition_above_is_pinned() {
        let lines: Vec<&str> = PROOF.lines().collect();
        let at = |text: &str| lines.iter().position(|l| *l == text).unwrap();
        assert_eq!(headers(PROOF.as_bytes(), at("      0n")), vec![at("@unsafe def f?(x: Nat) -> Nat:")]);
        assert_eq!(headers(PROOF.as_bytes(), at("  {==}")), vec![at("def Laws.limit_zero(xs):")]);
        // Its own line, a blank line between definitions, and an import pin nothing.
        assert!(headers(PROOF.as_bytes(), at("def Laws.limit_zero(xs):")).is_empty());
        assert!(headers(PROOF.as_bytes(), 1).is_empty());
        assert!(headers(PROOF.as_bytes(), 0).is_empty());
    }

    #[test]
    fn imports_color_the_same_on_every_line() {
        assert_eq!(
            colored("import Base\nimport ./LAWS.bend as Laws\nimport ./model.bend as F\n"),
            vec![
                ("import", "keyword"),
                ("Base", "module"),
                ("import", "keyword"),
                ("./LAWS.bend", "string.special"),
                ("as", "keyword"),
                ("Laws", "module"),
                ("import", "keyword"),
                ("./model.bend", "string.special"),
                ("as", "keyword"),
                ("F", "module"),
            ]
        );
    }

    #[test]
    fn a_proof_def_with_cases() {
        let src = "def Laws.limit_at_most(n, xs):\n  match n xs:\n    case 1n+p Nil{}:\n      {==}\n    case 1n+p Con{h, t}:\n      Laws.limit_at_most(p, t)\n";
        assert_eq!(
            colored(src),
            vec![
                ("def", "keyword"),
                ("Laws.limit_at_most", "function"),
                ("match", "keyword"),
                ("case", "keyword"),
                ("1n", "number"),
                ("Nil", "constructor"),
                ("case", "keyword"),
                ("1n", "number"),
                ("Con", "constructor"),
                ("Laws.limit_at_most", "function"),
            ]
        );
    }

    #[test]
    fn types_laws_rewrites_and_holes() {
        let src = "# note\n@unsafe def min_le(+a: Nat) -> {Nat.is_le(a, b) == True{} : Bool}:\n  %e : {x == _ : List<&2, Nat>}\n  ?TODO\nlaw f:\n  for -A: Type\n  \"s\" 'c'\n";
        assert_eq!(
            colored(src),
            vec![
                ("# note", "comment"),
                ("@unsafe", "attribute"),
                ("def", "keyword"),
                ("min_le", "function"),
                ("Nat", "type"),
                ("Nat.is_le", "function"),
                ("True", "constructor"),
                ("Bool", "type"),
                ("List", "type"),
                ("&2", "number"),
                ("Nat", "type"),
                ("?TODO", "label"),
                ("law", "keyword"),
                ("f", "function"),
                ("for", "keyword"),
                ("A", "type"),
                ("Type", "type.builtin"),
                ("\"s\"", "string"),
                ("'c'", "string"),
            ]
        );
    }
}
