//! TODO comments, as todo-comments.nvim marks them: `TODO:`, `FIXME:`, `HACK:`, `WARN:`,
//! `PERF:`, `NOTE:` and `TEST:` (also `TODO(name):`) inside a comment get their keyword in
//! the kind's color and the rest of the comment tinted. `Space Y` lists every one in the
//! project, `]t` and `[t` move between them in the file.

use std::path::Path;
use std::sync::OnceLock;

use ratatui::style::Color;
use regex::Regex;

use crate::palette::{Item, Mode, Palette, Target};
use crate::syntax::{self, Language};

/// The kinds, each with its color: named colors, so a bundled theme draws them in its own.
pub const KINDS: &[(&str, Color)] = &[
    ("FIXME", Color::Red),
    ("TODO", Color::Blue),
    ("HACK", Color::Yellow),
    ("WARN", Color::Yellow),
    ("PERF", Color::Magenta),
    ("NOTE", Color::Green),
    ("TEST", Color::Cyan),
];

pub fn color(kind: &str) -> Color {
    KINDS.iter().find(|k| k.0 == kind).map_or(Color::Blue, |k| k.1)
}

fn keyword() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b(FIXME|TODO|HACK|WARN|PERF|NOTE|TEST)(\([^)\n]*\))?:").expect("valid"))
}

/// One TODO comment: byte offsets in the text of its keyword (with any `(name)` and the
/// colon) and of the end of its comment, and its kind.
#[derive(Clone, Debug, PartialEq)]
pub struct Todo {
    pub start: usize,
    pub keyword_end: usize,
    pub end: usize,
    pub kind: &'static str,
}

/// The TODO comments of `text`, found in the comment runs of its highlights (tree-sitter's
/// comment captures). A comment ends at its line's end, so one in a block comment tints
/// its own line.
pub fn find(text: &str, highlights: &[syntax::Span]) -> Vec<Todo> {
    let Some(comment) = syntax::highlight_id("comment") else { return Vec::new() };
    let mut out = Vec::new();
    for span in highlights.iter().filter(|s| s.highlight == comment) {
        let Some(body) = text.get(span.start..span.end) else { continue };
        for m in keyword().captures_iter(body) {
            let (Some(all), Some(kind)) = (m.get(0), m.get(1)) else { continue };
            let start = span.start + all.start();
            let line_end = body[all.end()..].find('\n').map_or(span.end, |i| span.start + all.end() + i);
            let kind = KINDS.iter().find(|k| k.0 == kind.as_str()).map_or("TODO", |k| k.0);
            out.push(Todo { start, keyword_end: span.start + all.end(), end: line_end, kind });
        }
    }
    out
}

/// Whether `line` has a comment marker before `at`: for files without a grammar, where no
/// comment captures say what is a comment.
fn after_comment_marker(line: &str, at: usize) -> bool {
    let before = &line[..at];
    ["//", "#", "/*", "--", "<!--", ";", "*"].iter().any(|m| before.contains(m))
}

/// Every TODO comment in the project's files git does not ignore, as picker items grouped
/// by kind order, at most `limit`.
pub fn project(root: &Path, limit: usize) -> Vec<Item> {
    let walker = ignore::WalkBuilder::new(root).hidden(false).require_git(false).filter_entry(|e| e.file_name() != ".git").build();
    let mut items = Vec::new();
    for entry in walker.flatten() {
        if !entry.file_type().is_some_and(|t| t.is_file()) || entry.metadata().is_ok_and(|m| m.len() > 2_000_000) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(entry.path()) else { continue };
        // Most files have none: only those get parsed.
        if !keyword().is_match(&text) {
            continue;
        }
        let path = entry.into_path();
        let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().into_owned();
        let spans = Language::detect(&path).and_then(|l| syntax::highlight(l, text.as_bytes()));
        let found: Vec<(usize, &'static str)> = match &spans {
            Some(spans) => find(&text, spans).into_iter().map(|t| (t.start, t.kind)).collect(),
            None => {
                let mut v = Vec::new();
                let mut offset = 0;
                for line in text.split_inclusive('\n') {
                    for m in keyword().captures_iter(line) {
                        let (all, kind) = (m.get(0).unwrap(), m.get(1).unwrap());
                        if after_comment_marker(line, all.start()) {
                            let kind = KINDS.iter().find(|k| k.0 == kind.as_str()).map_or("TODO", |k| k.0);
                            v.push((offset + all.start(), kind));
                        }
                    }
                    offset += line.len();
                }
                v
            }
        };
        for (at, kind) in found {
            let line = text[..at].matches('\n').count();
            let line_start = text[..at].rfind('\n').map_or(0, |i| i + 1);
            let rest = text[at..].lines().next().unwrap_or("");
            let rest = rest.split_once(':').map_or(rest, |(_, r)| r).trim();
            let rest = rest.trim_end_matches("*/").trim_end_matches("-->").trim_end();
            items.push(Item {
                label: format!("{kind:<5}  {}", rest.chars().take(160).collect::<String>()),
                detail: format!("{rel}:{}", line + 1),
                target: Target::Location(path.clone(), serde_json::json!({ "line": line, "character": at - line_start }), true),
            });
            if items.len() >= limit {
                return items;
            }
        }
    }
    items
}

/// Splits a filter typed in the TODO picker into the kinds it names (`fix todo ...`, any
/// case) and the rest, which matches the text.
pub fn split_filter(input: &str) -> (Vec<&'static str>, String) {
    let mut kinds = Vec::new();
    let mut rest = Vec::new();
    for word in input.split_whitespace() {
        match KINDS.iter().find(|k| k.0.eq_ignore_ascii_case(word)) {
            Some(k) => kinds.push(k.0),
            None => rest.push(word),
        }
    }
    (kinds, rest.join(" "))
}

impl crate::app::App {
    /// Space Y: every TODO comment in the project, in the picker. Typing a kind's name
    /// (`fixme`, `note`) shows only that kind.
    pub fn show_todos(&mut self) {
        let items = project(&self.root, 5000);
        if items.is_empty() {
            self.message = Some("No TODO, FIXME, HACK, WARN, PERF, NOTE or TEST comments in the project".into());
            return;
        }
        self.palette = Some(Palette::new(Mode::Todos, items, String::new()));
    }

    /// ]t and [t: the `count`th TODO comment after or before the cursor, wrapping.
    pub fn jump_todo(&mut self, forward: bool, count: usize) {
        let Some(e) = self.editor() else { return };
        e.file.update_highlights();
        let text = e.file.text.to_string();
        let starts: Vec<usize> = match e.file.highlights() {
            Some(spans) => find(&text, spans).iter().map(|t| e.file.text.byte_to_char(t.start)).collect(),
            None => Vec::new(),
        };
        match crate::language::diagnostic_jump(&starts, e.cursor, forward, count) {
            Some(pos) => {
                e.place(pos, false);
                self.follow_cursor = true;
            }
            None => self.message = Some("No TODO comments in this file".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todos_only_in_comments() {
        let src = "// TODO: one\nlet s = \"TODO: not this\";\n/* FIXME(zxl): two\n   still */\nfn x() {} // NOTE: three\n// TODO no colon\n";
        let spans = syntax::highlight(Language::Rust, src.as_bytes()).unwrap();
        let found = find(src, &spans);
        let kinds: Vec<&str> = found.iter().map(|t| t.kind).collect();
        assert_eq!(kinds, ["TODO", "FIXME", "NOTE"]);
        assert_eq!(&src[found[0].start..found[0].keyword_end], "TODO:");
        assert_eq!(&src[found[0].start..found[0].end], "TODO: one");
        assert_eq!(&src[found[1].start..found[1].keyword_end], "FIXME(zxl):");
        assert_eq!(&src[found[1].keyword_end..found[1].end], " two");
    }

    #[test]
    fn the_project_list_and_its_kind_filter() {
        let dir = std::env::temp_dir().join(format!("codeos-todo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.go"), "package a\n\n// HACK: quick fix\nvar s = \"PERF: no\"\n").unwrap();
        std::fs::write(dir.join("b.txt"), "# WARN: plain file\nTODO: not a comment\n").unwrap();
        let items = project(&dir, 100);
        let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert!(labels.contains(&"HACK   quick fix"), "{labels:?}");
        assert!(labels.contains(&"WARN   plain file"), "{labels:?}");
        assert_eq!(items.len(), 2);
        let hack = items.iter().find(|i| i.label.starts_with("HACK")).unwrap();
        assert_eq!(hack.detail, "a.go:3");
        assert_eq!(split_filter("fixme Note parser"), (vec!["FIXME", "NOTE"], "parser".to_string()));
        std::fs::remove_dir_all(&dir).ok();
    }
}
