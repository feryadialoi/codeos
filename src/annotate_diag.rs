//! A diagnostic drawn on the code, as rustc does it: the lines involved, a mark under each
//! place and why it matters (specs/annotated-diagnostics.md). For Rust it is rustc's own
//! drawing, which rust-analyzer passes on; for every other server it is drawn here from the
//! range, the related places and the later lines of the message.

use annotate_snippets::{AnnotationKind, Group, Level, Renderer, Snippet};
use ropey::Rope;
use serde_json::Value;

use crate::query::{Found, line_of};

/// Lines of one drawing at most; the rest are counted.
const MAX_LINES: usize = 60;

/// A range in a file, in characters of its text.
#[derive(Clone)]
pub(crate) struct Span {
    pub(crate) text: Rope,
    pub(crate) start: usize,
    pub(crate) end: usize,
}

impl Span {
    /// The range to mark: an empty one is widened to the word it is on.
    fn marked(&self) -> (usize, usize) {
        let (start, mut end) = (self.start, self.end.max(self.start));
        if start == end {
            let word = |c: char| c.is_alphanumeric() || c == '_';
            end += self.text.chars_at(start).take_while(|c| word(*c)).count();
        }
        (start, end)
    }
}

/// Whether a diagnostic is drawn at all: information and hints stay one line.
fn drawn(f: &Found) -> bool {
    matches!(f.severity, "error" | "warning")
}

/// rustc's own drawing of a diagnostic, when the server passes it on.
fn rustc_drawing(f: &Found) -> Option<&str> {
    f.raw["data"]["rendered"].as_str()
}

/// The drawings of `found`, in order: empty for one that stays a line. Two reports of one
/// error (rust-analyzer's own beside rustc's) are drawn once, as rustc draws it.
pub(crate) fn drawings(found: &[Found]) -> Vec<String> {
    let twice = |f: &Found| {
        rustc_drawing(f).is_none()
            && !f.code.is_empty()
            && found.iter().any(|o| rustc_drawing(o).is_some() && o.code == f.code && o.place.path == f.place.path && (o.place.line, o.place.column) == (f.place.line, f.place.column))
    };
    found.iter().map(|f| if drawn(f) && !twice(f) { draw(f) } else { String::new() }).collect()
}

/// The lines of `found`, each with its drawing below and an empty line after a drawing.
pub(crate) fn text(found: &[Found], drawings: &[String]) -> String {
    let mut out = String::new();
    for (i, f) in found.iter().enumerate() {
        out.push_str(&line_of(f));
        if let Some(d) = drawings.get(i).filter(|d| !d.is_empty()) {
            out.push_str(d);
            if i + 1 < found.len() {
                out.push('\n');
            }
        }
    }
    out
}

/// The drawing of one diagnostic, without its first line; it ends in a line break unless
/// there is nothing to draw.
fn draw(f: &Found) -> String {
    let all = match rustc_drawing(f) {
        Some(r) => from_rustc(f, r),
        None => from_places(f),
    };
    let lines: Vec<&str> = all.trim_end().lines().map(str::trim_end).collect();
    let mut out: String = lines.iter().take(MAX_LINES).map(|l| format!("{l}\n")).collect();
    if lines.len() > MAX_LINES {
        out.push_str(&format!("({} more lines)\n", lines.len() - MAX_LINES));
    }
    if out.trim().is_empty() { String::new() } else { out }
}

/// rustc's drawing without what the first line already says (the title, and the place when it
/// is the same), its paths written like the other paths of the answer.
fn from_rustc(f: &Found, rendered: &str) -> String {
    let lines: Vec<&str> = rendered.trim_end().lines().collect();
    let place = |l: &str| l.trim_start().strip_prefix("--> ").map(str::to_string);
    let mut out = String::new();
    let first = lines.iter().position(|l| place(l).is_some());
    // Later lines of the title, before the place.
    for l in &lines[1.min(lines.len())..first.unwrap_or(lines.len())] {
        out.push_str(&format!("{l}\n"));
    }
    for (i, l) in lines.iter().enumerate().skip(first.unwrap_or(lines.len())) {
        let trimmed = l.trim_start();
        match trimmed.strip_prefix("--> ").or_else(|| trimmed.strip_prefix("::: ")) {
            Some(at) => {
                let at = f.shown_path(at);
                if Some(i) == first && at == format!("{}:{}:{}", f.place.path, f.place.line, f.place.column) {
                    continue;
                }
                let head = &l[..l.len() - trimmed.len() + 4];
                out.push_str(&format!("{head}{at}\n"));
            }
            None => out.push_str(&format!("{l}\n")),
        }
    }
    out
}

/// The part of a file its marks are on, whole lines.
struct Part {
    source: String,
    /// The line it starts at, from 1.
    line: usize,
    /// The marks: byte ranges in `source`, the main one or not, and what each says.
    marks: Vec<(std::ops::Range<usize>, bool, String)>,
}

/// A range to mark, whether it is the main one, and what it says.
type Mark<'a> = (&'a Span, bool, &'a str);

fn part(spans: &[Mark]) -> Option<Part> {
    let text = &spans.first()?.0.text;
    let marked: Vec<(usize, usize)> = spans.iter().map(|(s, _, _)| s.marked()).collect();
    let first = text.char_to_line(marked.iter().map(|m| m.0).min()?);
    let last = text.char_to_line(marked.iter().map(|m| m.1).max()?);
    let from = text.line_to_byte(first);
    let source = text.slice(text.line_to_char(first)..text.line_to_char((last + 1).min(text.len_lines()))).to_string();
    let marks = spans.iter().zip(marked).map(|((_, main, says), (a, b))| (text.char_to_byte(a) - from..text.char_to_byte(b) - from, *main, one_line(says))).collect();
    Some(Part { source, line: first + 1, marks })
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn snippet<'a>(p: &'a Part, path: Option<&'a str>) -> Snippet<'a, annotate_snippets::Annotation<'a>> {
    let marks = p.marks.iter().map(|(range, main, says)| {
        let kind = if *main { AnnotationKind::Primary } else { AnnotationKind::Context };
        kind.span(range.clone()).label((!says.is_empty()).then_some(says.as_str()))
    });
    Snippet::source(p.source.as_str()).line_start(p.line).path(path).annotations(marks)
}

fn from_places(f: &Found) -> String {
    let mut main: Vec<Mark> = f.span.iter().map(|s| (s, true, "")).collect();
    // The other files, in the order the server names them.
    let mut others: Vec<(&str, Vec<Mark>)> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let more: Vec<&str> = f.message.lines().skip(1).filter(|l| !l.trim().is_empty()).collect();
    if !more.is_empty() {
        let indent = more.iter().map(|l| l.len() - l.trim_start().len()).min().unwrap_or(0);
        notes.push(more.iter().map(|l| l.get(indent..).unwrap_or(l).replace('\t', "  ")).collect::<Vec<_>>().join("\n"));
    }
    for r in &f.related {
        match &r.span {
            Some(s) if r.place.path == f.place.path && f.span.is_some() => main.push((s, false, &r.message)),
            Some(s) => match others.iter_mut().find(|(p, _)| *p == r.place.path) {
                Some((_, list)) => list.push((s, false, &r.message)),
                None => others.push((&r.place.path, vec![(s, false, &r.message)])),
            },
            None => notes.push(format!("{}:{}:{}  {}", r.place.path, r.place.line, r.place.column, one_line(&r.message))),
        }
    }

    let main = part(&main);
    let others: Vec<(&str, Part)> = others.iter().filter_map(|(p, list)| Some((*p, part(list)?))).collect();
    let mut group = Group::with_level(Level::ERROR);
    group = group.elements(main.iter().map(|p| snippet(p, None)));
    group = group.elements(others.iter().map(|(path, p)| snippet(p, Some(path))));
    group = group.elements(notes.iter().map(|n| Level::NOTE.no_name().message(n.as_str())));
    if group.is_empty() {
        return String::new();
    }
    Renderer::plain().render(&[group])
}

/// Whether `d` is a place of another diagnostic that rust-analyzer also sends as a hint, and
/// that diagnostic is in `list`.
pub(crate) fn repeats(d: &Value, list: &[Value]) -> bool {
    d["severity"] == 4
        && d["relatedInformation"].as_array().into_iter().flatten().any(|r| {
            r["message"] == "original diagnostic" && list.iter().any(|o| o["severity"] != 4 && o["range"] == r["location"]["range"] && o["code"] == d["code"])
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::{Place, Related, found_json};
    use serde_json::json;
    use unicode_width::UnicodeWidthStr;

    /// A place on the first `needle` of `text`; `len` 0 for an empty range.
    fn at(path: &str, text: &str, needle: &str, len: usize) -> (Place, Span) {
        let rope = Rope::from_str(text);
        let start = text[..text.find(needle).unwrap()].chars().count();
        let line = rope.char_to_line(start);
        let place = Place { path: path.into(), line: line + 1, column: start - rope.line_to_char(line) + 1, text: rope.line(line).to_string().trim().into() };
        (place, Span { text: rope, start, end: start + len })
    }

    fn found(at: (Place, Span), message: &str) -> Found {
        Found { place: at.0, span: Some(at.1), related: Vec::new(), file: "/p/a".into(), root: "/p".into(), base: "/p".into(), raw: Value::Null, severity: "error", code: "E1".into(), source: "x".into(), message: message.into() }
    }

    fn shown(f: Found) -> String {
        let list = [f];
        text(&list, &drawings(&list))
    }

    #[test]
    fn a_go_error_shows_its_line_the_whole_range_and_the_later_lines_of_its_message() {
        // spec: annotated-diagnostics.AC-001
        let src = "package main\n\nfunc main() {\n\tvar s Store = &mem{}\n}\n";
        let out = shown(found(at("main.go", src, "&mem{}", 6), "cannot use &mem{}\n\t\thave Get(int) error\n\t\twant Get(string) error"));
        assert_eq!(out, "main.go:4:16  error E1  cannot use &mem{} [x]\n  |\n4 |     var s Store = &mem{}\n  |                   ^^^^^^\n  |\n  = have Get(int) error\n    want Get(string) error\n");
    }

    #[test]
    fn a_related_place_in_the_file_has_its_own_mark_and_message() {
        // spec: annotated-diagnostics.AC-002
        let src = "interface U { age: number }\n\n\n\n\nconst u: U = {};\n";
        let mut f = found(at("a.ts", src, "u: U", 1), "Property 'age' is missing");
        let (place, span) = at("a.ts", src, "age", 3);
        f.related.push(Related { place, span: Some(span), message: "'age' is declared here.".into() });
        let out = shown(f);
        assert!(out.contains("1 | interface U { age: number }\n  |               --- 'age' is declared here.\n"), "{out}");
        assert!(out.contains("6 | const u: U = {};\n  |       ^\n"), "{out}");
    }

    #[test]
    fn a_related_place_in_another_file_is_under_that_files_place() {
        // spec: annotated-diagnostics.AC-003
        let mut f = found(at("b.go", "func dup() {}\n", "dup", 3), "dup redeclared");
        let (place, span) = at("a.go", "\n\nfunc dup() {}\n", "dup", 3);
        f.related.push(Related { place, span: Some(span), message: String::new() });
        let out = shown(f);
        assert!(out.contains("::: a.go:3:6\n  |\n3 | func dup() {}\n  |      ---\n"), "{out}");
    }

    #[test]
    fn a_related_place_nobody_can_read_is_a_note() {
        // spec: annotated-diagnostics.AC-004
        let mut f = found(at("b.go", "func dup() {}\n", "dup", 3), "dup redeclared");
        f.related.push(Related { place: Place { path: "gone.go".into(), line: 3, column: 6, text: String::new() }, span: None, message: "other declaration".into() });
        let out = shown(f);
        assert!(out.ends_with("  = gone.go:3:6  other declaration\n"), "{out}");
    }

    const BORROW: &str = "error[E0502]: cannot borrow `*v` as mutable\n --> src/main.rs:3:5\n  |\n2 |     let first = &v[0];\n  |                  - immutable borrow occurs here\n3 |     v.push(app);\n  |     ^^^^^^^^^^^ mutable borrow occurs here\n  |\nhelp: consider cloning\n ::: src/b.rs:1:1\n\n";

    fn borrow() -> Found {
        let mut f = found(at("src/main.rs", "fn f() {\n    let first = &v[0];\n    v.push(app);\n", "v.push(app)", 11), "cannot borrow `*v` as mutable\nmutable borrow occurs here");
        f.raw = json!({ "data": { "rendered": BORROW } });
        f
    }

    #[test]
    fn rust_errors_are_drawn_by_rustc_and_say_nothing_twice() {
        // spec: annotated-diagnostics.AC-005
        let out = shown(borrow());
        assert_eq!(out.matches("cannot borrow").count(), 1, "{out}");
        assert_eq!(out.matches("mutable borrow occurs here").count(), 2, "the mutable and the immutable one: {out}");
        assert!(!out.contains("-->") && out.contains("help: consider cloning"), "{out}");

        // Drawn at another place than the server says (inside a macro): the place stays.
        let mut f = borrow();
        f.place.line = 9;
        assert!(shown(f).contains(" --> src/main.rs:3:5\n"));
        // Asked from the folder above: the drawing's paths follow.
        let mut f = borrow();
        assert!(f.rebase("/".as_ref()));
        let out = shown(f);
        assert!(out.starts_with("p/src/main.rs:3:5") && out.contains(" ::: p/src/b.rs:1:1\n") && !out.contains("-->"), "{out}");
    }

    #[test]
    fn an_error_is_listed_and_drawn_once() {
        // spec: annotated-diagnostics.AC-006
        let error = json!({ "severity": 1, "code": "E0502", "range": { "start": 3 }, "message": "cannot borrow" });
        let hint = json!({ "severity": 4, "code": "E0502", "range": { "start": 2 }, "message": "immutable borrow", "relatedInformation": [{ "message": "original diagnostic", "location": { "range": { "start": 3 } } }] });
        assert!(repeats(&hint, &[error.clone(), hint.clone()]));
        assert!(!repeats(&hint, std::slice::from_ref(&hint)), "its error is in another file");
        assert!(!repeats(&error, &[error.clone(), hint]));

        let mut own = borrow();
        own.raw = Value::Null;
        let drawn = drawings(&[own, borrow()]);
        assert!(drawn[0].is_empty() && !drawn[1].is_empty());
        let mut hint = borrow();
        hint.severity = "hint";
        assert_eq!(shown(hint).lines().count(), 1);
    }

    #[test]
    fn marks_stand_under_the_text_after_tabs_and_chinese() {
        // spec: annotated-diagnostics.AC-007
        let out = shown(found(at("a.go", "\tf(\"数据库\", bad)\n", "bad", 3), "undefined: bad"));
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[2][..lines[2].find("bad").unwrap()].width(), lines[3].find("^^^").unwrap(), "{out}");
    }

    #[test]
    fn an_empty_range_marks_the_word() {
        // spec: annotated-diagnostics.AC-008
        let out = shown(found(at("a.swift", "func alpha() {}\n", "alpha", 0), "Invalid redeclaration"));
        assert!(out.ends_with("  |      ^^^^^\n"), "{out}");
        // At the end of the file, and in an empty one.
        assert!(shown(found(at("a.swift", "x\n", "\n", 0), "expected }")).ends_with("^\n"));
        assert!(shown(found(at("a.swift", "", "", 0), "empty")).starts_with("a.swift:1:1"));
    }

    #[test]
    fn a_long_range_shows_its_start_and_end() {
        // spec: annotated-diagnostics.AC-009
        let src: String = (1..=40).map(|i| format!("line{i}\n")).collect();
        let out = shown(found(at("a.ts", &src, "line1\n", src.len() - 1), "too long"));
        assert!(out.contains("line1\n") && out.contains("line40\n") && !out.contains("line20\n"), "{out}");
        assert!(out.lines().count() < 12, "{out}");
    }

    #[test]
    fn a_wide_line_is_cut_around_the_mark_and_a_long_drawing_at_60_lines() {
        // spec: annotated-diagnostics.AC-010
        let src = format!("{}BAD{}", "a ".repeat(200), "b ".repeat(100));
        let out = shown(found(at("a.js", &src, "BAD", 3), "bad"));
        assert!(out.contains("BAD") && out.lines().all(|l| l.width() <= 150), "{out}");

        let mut f = borrow();
        f.raw = json!({ "data": { "rendered": format!("error: x\n --> a.rs:1:1\n{}", "  |\n".repeat(100)) } });
        let out = shown(f);
        assert_eq!(out.lines().count(), 1 + MAX_LINES + 1);
        assert!(out.ends_with("(41 more lines)\n"), "{out}");
    }

    #[test]
    fn json_keeps_its_fields_and_adds_the_end_and_the_related_places() {
        // spec: annotated-diagnostics.AC-013
        let src = "interface U { age: number }\nconst u: U = {};\n";
        let mut f = found(at("a.ts", src, "u: U", 1), "missing");
        let (place, span) = at("a.ts", src, "age", 3);
        f.related.push(Related { place, span: Some(span), message: "declared here".into() });
        let j = found_json(&f, "  |\n");
        assert_eq!((&j["path"], &j["line"], &j["column"], &j["text"]), (&json!("a.ts"), &json!(2), &json!(7), &json!("const u: U = {};")));
        assert_eq!((&j["end_line"], &j["end_column"], &j["rendered"]), (&json!(2), &json!(8), &json!("  |\n")));
        assert_eq!(j["related"], json!([{ "path": "a.ts", "line": 1, "column": 15, "end_line": 1, "end_column": 18, "message": "declared here", "text": "interface U { age: number }" }]));
        assert!(found_json(&f, "")["rendered"].is_null());
    }
}
