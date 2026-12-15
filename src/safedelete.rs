//! `codeos edit safe-delete <file> <symbol> [--force]`: delete a symbol only when nothing uses it.
//!
//! The uses come from `textDocument/references`, without the symbol's own declaration and the
//! uses inside its own lines (recursion, doc links). A trait or interface, and a method declared
//! in one, also counts its implementations (`textDocument/implementation`). With no uses the
//! symbol is deleted with its doc comments and attributes (the lines `codeos edit replace`
//! covers), and the blank lines around it are tidied. With uses nothing is written and the uses
//! come back as `path:line:column  text`; `--force` deletes anyway and lists what now breaks.

use serde_json::{Value, json};

use crate::cli::{Sessions, full_path};
use crate::lsp::{self, Pending};
use crate::query::{self, Output, Place};
use crate::symedit;

/// Lines of the deleted text shown before the rest is summarized.
const SHOWN_LINES: usize = 40;

/// What stands in the way of the deletion: places that use the symbol, and places that implement it.
struct Blockers {
    uses: Vec<Place>,
    implementations: Vec<Place>,
}

impl Blockers {
    fn all(&self) -> impl Iterator<Item = &Place> {
        self.uses.iter().chain(&self.implementations)
    }
    fn none(&self) -> bool {
        self.uses.is_empty() && self.implementations.is_empty()
    }
}

/// The locations of `result` that are not in lines `first..=last` (0-based) of `uri`.
fn outside(result: &Value, uri: &str, first: usize, last: usize) -> Value {
    let one = |l: &Value| {
        let (u, line) = if l["targetUri"].is_string() { (&l["targetUri"], &l["targetSelectionRange"]["start"]["line"]) } else { (&l["uri"], &l["range"]["start"]["line"]) };
        let line = line.as_u64().unwrap_or(0) as usize;
        !(u.as_str() == Some(uri) && (first..=last).contains(&line))
    };
    match result {
        Value::Array(list) => Value::Array(list.iter().filter(|l| one(l)).cloned().collect()),
        Value::Object(_) if one(result) => result.clone(),
        _ => Value::Array(Vec::new()),
    }
}

fn sorted(mut places: Vec<Place>) -> Vec<Place> {
    places.sort_by(|a, b| (&a.path, a.line, a.column).cmp(&(&b.path, b.line, b.column)));
    places.dedup();
    places
}

/// Whether the symbol is an interface or trait, or declared in one.
fn can_be_implemented(syms: &[symedit::Sym], sym: &symedit::Sym) -> bool {
    sym.kind == "interface" || syms.iter().any(|s| s.kind == "interface" && s.full() == sym.path.join("/") && !sym.path.is_empty())
}

/// `path:line:column  text` lines.
fn list(places: &[&Place]) -> String {
    places.iter().map(|p| format!("{}:{}:{}  {}\n", p.path, p.line, p.column, p.text)).collect()
}

fn places_json(places: &[Place]) -> Value {
    json!(places.iter().map(|p| json!({ "path": p.path, "line": p.line, "column": p.column, "text": p.text })).collect::<Vec<_>>())
}

/// `src` without lines `first..=last` (0-based), tidied: where the symbol stood between two blank
/// lines one of them goes, and a blank line is not left at the top of the file, right after an
/// opening bracket or right before a closing one.
pub fn delete_lines(src: &str, first: usize, last: usize) -> String {
    let lines: Vec<&str> = src.split_inclusive('\n').collect();
    let blank = |i: usize| lines.get(i).is_some_and(|l| l.trim().is_empty());
    let (mut from, mut to) = (first, (last + 1).min(lines.len()));
    let opens = from == 0 || lines.get(from - 1).is_some_and(|l| l.trim_end().ends_with(['{', '(', '[']));
    let closes = lines.get(to).is_none_or(|l| l.trim_start().starts_with(['}', ')', ']']));
    if blank(from.wrapping_sub(1)) && from > 0 && (closes || blank(to)) {
        // blank above: drop the blank run below, or the one above when a closer or the end follows
        if blank(to) && !closes {
            while blank(to) {
                to += 1;
            }
        } else {
            while from > 0 && blank(from - 1) {
                from -= 1;
            }
        }
    } else if opens {
        while blank(to) {
            to += 1;
        }
    }
    lines[..from].concat() + &lines[to..].concat()
}

/// The lines removed, for printing: all of them up to `SHOWN_LINES`, then a count.
fn removed_text(removed: &[&str]) -> String {
    let mut out: String = removed.iter().take(SHOWN_LINES).map(|l| format!("- {l}\n")).collect();
    if removed.len() > SHOWN_LINES {
        out.push_str(&format!("  ... {} more lines\n", removed.len() - SHOWN_LINES));
    }
    out
}

pub fn query(sessions: &mut Sessions, positional: &[String], force: bool) -> Result<Output, String> {
    let [file, symbol] = positional else { return Err(format!("give <file> and <symbol>\n\n{}", symedit::USAGE)) };
    let path = full_path(file)?;
    let (rope, syms) = symedit::symbols_of(sessions, &path)?;
    let (shown, utf8) = {
        let s = sessions.for_path(&path)?;
        (s.shows(&path), s.utf8())
    };
    let sym = symedit::resolve(&syms, symbol, &shown)?;
    let src = rope.to_string();
    let (first, last) = symedit::span(&src, sym, symedit::is_python(&path));
    let uri = lsp::path_to_uri(&path);
    let at = symedit::name_start(&rope, sym, utf8);
    let position = move |utf8: bool| json!({ "textDocument": { "uri": uri.clone() }, "position": lsp::to_position(&rope, at, utf8) });
    let uri = lsp::path_to_uri(&path);

    let blockers = {
        let session = sessions.for_path(&path)?;
        // The answer includes the declaration itself, so one without it comes from a server that
        // has not indexed the project yet; an empty answer there must not read as "no uses".
        let mut tries = 0;
        let refs = loop {
            let refs = session.ask(
                "textDocument/references",
                |utf8| {
                    let mut p = position(utf8);
                    p["context"] = json!({ "includeDeclaration": true });
                    p
                },
                || Pending::References,
            )?;
            if outside(&refs, &uri, first, last) != refs {
                break refs;
            }
            tries += 1;
            if tries >= 15 {
                return Err(format!("{}: the references of {} come back without its own declaration, so the server has not indexed the project; nothing deleted", session.program, sym.full()));
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        };
        let uses = sorted(query::located(session, &outside(&refs, &uri, first, last)));
        let implementations = if can_be_implemented(&syms, sym) {
            let found = session.ask("textDocument/implementation", position, || Pending::Definition)?;
            sorted(query::located(session, &outside(&found, &uri, first, last)))
        } else {
            Vec::new()
        };
        Blockers { uses, implementations }
    };

    let name = format!("{} {}", sym.kind, sym.full());
    if !blockers.none() && !force {
        let mut text = String::new();
        if !blockers.uses.is_empty() {
            text.push_str(&format!("{shown}: {name} has {} uses, nothing deleted (--force deletes anyway):\n", blockers.uses.len()));
            text.push_str(&list(&blockers.uses.iter().collect::<Vec<_>>()));
        }
        if !blockers.implementations.is_empty() {
            text.push_str(&format!("{shown}: {name} has {} implementations, nothing deleted (--force deletes anyway):\n", blockers.implementations.len()));
            text.push_str(&list(&blockers.implementations.iter().collect::<Vec<_>>()));
        }
        return Ok(Output {
            text,
            json: json!({ "ok": false, "deleted": false, "symbol": sym.full(), "kind": sym.kind, "path": shown,
                "uses": places_json(&blockers.uses), "implementations": places_json(&blockers.implementations) }),
        });
    }

    let lines: Vec<&str> = src.lines().collect();
    let removed = &lines[first..=last.min(lines.len().saturating_sub(1))];
    symedit::write_atomic(&path, &delete_lines(&src, first, last))?;
    let diag = query::diagnostics(sessions, &[path.display().to_string()])?;
    let mut text = format!("{shown}:{}-{}  deleted {name}\n{}", first + 1, last + 1, removed_text(removed));
    if !blockers.none() {
        text.push_str(&format!("Forced, {} uses now break:\n{}", blockers.all().count(), list(&blockers.all().collect::<Vec<_>>())));
    }
    text.push_str(&symedit::diagnostics_text(&diag));
    Ok(Output {
        text,
        json: json!({
            "deleted": true, "forced": !blockers.none(), "symbol": sym.full(), "kind": sym.kind, "path": shown,
            "first": first + 1, "last": last + 1, "removed": removed.join("\n"),
            "uses": places_json(&blockers.uses), "implementations": places_json(&blockers.implementations),
            "errors": diag.json["errors"], "warnings": diag.json["warnings"], "diagnostics": diag.json["diagnostics"],
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_function_between_two_others_leaves_one_blank_line() {
        // spec: safe-delete.AC-004
        let src = "fn a() {}\n\nfn b() {}\n\nfn c() {}\n";
        assert_eq!(delete_lines(src, 2, 2), "fn a() {}\n\nfn c() {}\n");
        assert_eq!(delete_lines(src, 4, 4), "fn a() {}\n\nfn b() {}\n");
        assert_eq!(delete_lines(src, 0, 0), "fn b() {}\n\nfn c() {}\n");
    }

    #[test]
    fn the_last_method_of_a_block_leaves_no_blank_line_before_the_brace() {
        // spec: safe-delete.AC-004
        let src = "impl T {\n    fn a() {}\n\n    fn b() {}\n}\n";
        assert_eq!(delete_lines(src, 3, 3), "impl T {\n    fn a() {}\n}\n");
        assert_eq!(delete_lines(src, 1, 1), "impl T {\n    fn b() {}\n}\n");
    }
}
