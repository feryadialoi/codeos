//! `codeos edit structural <action> <file>:<line>:<column>` and the MCP tool `structural_edit`:
//! the editor's structural edits (`src/structural.rs`) for agents. They work on the syntax
//! tree, so no language server is started; the file is read, edited by the same functions
//! the editor calls, and saved.

use std::path::Path;

use serde_json::{Value, json};

use crate::file::File;
use crate::query::Output;
use crate::structural;
use crate::syntax::{self, Language};

pub const USAGE: &str = "\
Usage:
  codeos edit structural <action> <file>:<line>:<column> [--json]
  codeos edit structural surround <file>:<line>:<column> --with <template> [--to-line N] [--json]
  codeos edit structural list <file>:<line>:<column> [--json]

Actions: split-args, join-args (the list of arguments, parameters, array or struct literal at
the position), arg-left, arg-right (swap the argument with its neighbor), statement-up,
statement-down (swap the statement with its neighbor, doc comments and attributes with it),
remove-surrounding (take the if, for, while, loop, block or try around the position away,
keeping its body one indent unit out), surround (wrap the line, or the lines up to --to-line,
in a template: Rust if, if let, for, while, loop, block; Go if, if err != nil, for,
for range, block; Java if, for, while, try, block). For Rust, Go and Java files.
`list` names the actions that apply at the position. The file is saved; the lines changed
are printed.";

/// The most changed lines printed; the file has all of them.
const SHOWN: usize = 60;

/// `codeos edit structural ...`: the exit code.
pub fn run(list: &[String]) -> i32 {
    if list.is_empty() || list.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return 0;
    }
    let mut json = false;
    let (mut with, mut to_line) = (None, None);
    let mut positional: Vec<&String> = Vec::new();
    let mut it = list.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => json = true,
            "--with" => with = it.next().cloned(),
            "--to-line" => to_line = it.next().and_then(|n| n.parse::<usize>().ok()),
            s if s.starts_with("--") => return fail(json, &format!("unknown option {s}\n\n{USAGE}"), 2),
            _ => positional.push(a),
        }
    }
    let [action, target] = positional[..] else {
        return fail(json, &format!("give an action and <file>:<line>:<column>\n\n{USAGE}"), 2);
    };
    if list.iter().any(|a| a == "--with") && with.is_none() {
        return fail(json, "--with needs a template", 2);
    }
    if list.iter().any(|a| a == "--to-line") && to_line.is_none() {
        return fail(json, "--to-line needs a line number", 2);
    }
    crate::query::print("edit structural", json, query(action, target, with.as_deref(), to_line))
}

fn fail(as_json: bool, why: &str, code: i32) -> i32 {
    if as_json {
        println!("{}", json!({ "ok": false, "error": why }));
    } else {
        eprintln!("codeos edit structural: {why}");
    }
    code
}

/// The MCP tool `structural_edit`: its arguments as one query.
pub fn tool(args: &Value) -> Result<Output, String> {
    let text = |k: &str| args[k].as_str().filter(|s| !s.is_empty()).map(String::from).ok_or_else(|| format!("{k} is required"));
    let number = |k: &str| args[k].as_u64().filter(|n| *n >= 1).ok_or_else(|| format!("{k} is required, from 1"));
    let target = format!("{}:{}:{}", text("file")?, number("line")?, number("column")?);
    let to_line = args["end_line"].as_u64().map(|n| n as usize);
    query(&text("action")?, &target, args["with"].as_str().filter(|w| !w.is_empty()), to_line)
}

/// One structural edit (or `list`) at `target`, saved.
pub fn query(action: &str, target: &str, with: Option<&str>, to_line: Option<usize>) -> Result<Output, String> {
    let (file, line, col) = crate::cli::parse_target(target)?;
    let path = crate::cli::full_path(&file)?;
    let f = File::open(&path).map_err(|e| format!("{file}: {e}"))?;
    let language = f.language.filter(|&l| structural::supported(l)).ok_or(structural::NO_LANGUAGE)?;
    let src = f.text.to_string();
    let at = f.text.char_to_byte(crate::cli::char_at(&f.text, line, col)?);
    let unit = f.indent.unit();
    let tree = syntax::parse(language, src.as_bytes()).ok_or("The file could not be parsed")?;
    let shown = shown(&path);

    if action == "list" {
        return Ok(list(language, &tree, &src, at, &unit, &shown));
    }
    let (start, end, text, cursor, title) = if action == "surround" {
        let name = with.ok_or_else(|| format!("surround needs --with: {}", template_names(language).join(", ")))?;
        let which = template(language, name)?;
        let last = to_line.unwrap_or(line);
        if last < line || last > f.text.len_lines() {
            return Err(format!("--to-line {last} is not a line from {line} to the end of the file"));
        }
        let b = line_content_end(&f.text, last);
        let (start, end, exp) = structural::surround(language, &src, at, b.max(at), &unit, which).ok_or("No such template")?;
        let first_stop = exp.stops.iter().min_by_key(|s| (s.0 == 0, s.0, s.1)).map(|s| s.1);
        let cursor = first_stop.and_then(|c| exp.text.char_indices().nth(c)).map_or(0, |(i, _)| i);
        let title = format!("Surround With {}", template_names(language)[which]);
        (start, end, exp.text, start + cursor, title)
    } else {
        let (_, act) = structural::CLI_NAMES.iter().find(|(n, _)| *n == action).ok_or_else(|| {
            let names: Vec<&str> = structural::CLI_NAMES.iter().map(|(n, _)| *n).chain(["surround", "list"]).collect();
            format!("unknown action {action:?}: {}", names.join(", "))
        })?;
        let e = structural::edit(*act, language, &tree, &src, at, &unit)?;
        (e.start, e.end, e.text, e.cursor, structural::label(*act).to_string())
    };
    let new = format!("{}{}{}", &src[..start], text, &src[end..]);
    // An edit never turns a file that parsed into one that does not.
    if !tree.root_node().has_error() && syntax::parse(language, new.as_bytes()).is_some_and(|t| t.root_node().has_error()) {
        return Err("The edit would leave a syntax error in the file".into());
    }
    crate::symedit::write_atomic(&path, &new)?;
    Ok(report(&src, &new, cursor, &shown, action, &title))
}

/// The path as the command was given it where it can be, else the full path.
fn shown(path: &Path) -> String {
    let cwd = std::env::current_dir().unwrap_or_default();
    path.strip_prefix(&cwd).unwrap_or(path).display().to_string()
}

/// The byte where line `line` (from 1) ends, before its line break.
fn line_content_end(text: &ropey::Rope, line: usize) -> usize {
    let start = text.line_to_byte(line - 1);
    let content = text.line(line - 1).to_string();
    start + content.trim_end_matches(['\n', '\r']).len()
}

/// What to pass to `--with` for each of the language's Surround With templates: their names,
/// but `block` for `{ } block` and `try` for `try / catch`.
fn template_names(language: Language) -> Vec<&'static str> {
    structural::surround_templates(language)
        .into_iter()
        .map(|n| match n {
            "{ } block" => "block",
            "try / catch" => "try",
            other => other,
        })
        .collect()
}

/// The index of Surround With template `name`.
fn template(language: Language, name: &str) -> Result<usize, String> {
    let names = template_names(language);
    let wanted = name.trim();
    names.iter().position(|n| n.eq_ignore_ascii_case(wanted)).ok_or_else(|| format!("unknown template {name:?}: {}", names.join(", ")))
}

fn list(language: Language, tree: &tree_sitter::Tree, src: &str, at: usize, unit: &str, shown: &str) -> Output {
    let mut rows: Vec<(String, String)> = structural::available(language, tree, src, at, unit)
        .into_iter()
        .filter_map(|a| structural::CLI_NAMES.iter().find(|(_, x)| *x == a).map(|(n, _)| ((*n).to_string(), structural::label(a).to_string())))
        .collect();
    let templates = template_names(language);
    if !templates.is_empty() {
        rows.push(("surround".into(), format!("Surround With: {}", templates.join(", "))));
    }
    let text: String = rows.iter().map(|(n, t)| format!("{n:<20} {t}\n")).collect();
    let actions: Vec<Value> = rows.iter().map(|(n, t)| json!({ "name": n, "title": t })).collect();
    Output { text, json: json!({ "path": shown, "actions": actions }) }
}

/// What changed between `old` and `new`: the lines from the first to the last that differ.
fn report(old: &str, new: &str, cursor: usize, shown: &str, action: &str, title: &str) -> Output {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.split('\n').collect(), new.split('\n').collect());
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a.iter().rev().zip(b.iter().rev()).take(a.len().min(b.len()) - head).take_while(|(x, y)| x == y).count();
    let changed = &b[head..b.len() - tail];
    let (first, last) = (head + 1, (head + changed.len()).max(head + 1));
    let cursor = cursor.min(new.len());
    let (cl, cc) = (new[..cursor].matches('\n').count() + 1, new[new[..cursor].rfind('\n').map_or(0, |i| i + 1)..cursor].chars().count() + 1);
    let mut text = format!("{shown}:{first}-{last}  {title}\n");
    for (i, l) in changed.iter().take(SHOWN).enumerate() {
        text.push_str(&format!("{:>5}  {l}\n", first + i));
    }
    if changed.len() > SHOWN {
        text.push_str(&format!("      ... {} more lines\n", changed.len() - SHOWN));
    }
    text.push_str(&format!("cursor {cl}:{cc}\n"));
    Output {
        text,
        json: json!({
            "action": action, "path": shown, "first": first, "last": last,
            "cursor": { "line": cl, "column": cc }, "lines": changed,
        }),
    }
}
