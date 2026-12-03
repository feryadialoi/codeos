//! Rename / Move that keeps imports working: before a file or folder moves, the language
//! server is asked (`workspace/willRenameFiles`) for the edits that follow it, such as
//! `mod shop;` becoming `mod cart;` or `from "./shop"` becoming `from "./cart"`. The editor's
//! Rename / Move and `codeos mv` both use it. A server that does not offer it (gopls,
//! where imports name packages, not files) leaves the move as a plain rename.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::cli::{Session, full_path};
use crate::lsp::{self, Pending};

pub const USAGE: &str = "\
Usage: codeos mv <from> <to> [--dry-run] [--json]

Moves or renames a file or folder and updates what refers to it, through the language
server: Rust's mod declarations (rust-analyzer), and import paths in TypeScript and
JavaScript (TypeScript 7's tsc --lsp, typescript-language-server). The edits are made first,
then the move. <to> is a path, relative to the current folder like <from>; its folders are
created. --dry-run prints the edits without making them or moving anything.
Exit code 0 when moved, 1 on an error, 2 for bad usage.";

/// Whether a server's `willRename` registration (`{ filters: [...] }`) covers `path`.
pub fn wants(registration: &Value, path: &Path, is_dir: bool) -> bool {
    let Some(filters) = registration["filters"].as_array() else { return false };
    let text = path.to_string_lossy();
    filters.iter().any(|f| {
        if f["scheme"].as_str().is_some_and(|s| s != "file") {
            return false;
        }
        let pattern = &f["pattern"];
        let kind_ok = match pattern["matches"].as_str() {
            Some("file") => !is_dir,
            Some("folder") => is_dir,
            _ => true,
        };
        let ignore_case = pattern["options"]["ignoreCase"] == true;
        kind_ok
            && pattern["glob"].as_str().is_some_and(|g| {
                if ignore_case { glob(&g.to_lowercase(), &text.to_lowercase()) } else { glob(g, &text) }
            })
    })
}

/// LSP glob: `**` any path, `*` within one segment, `?` one character, `{a,b}`
/// alternatives, `[abc]` one of. A pattern without a `/` matches the file name.
pub fn glob(pattern: &str, path: &str) -> bool {
    let target = if pattern.contains('/') { path } else { path.rsplit('/').next().unwrap_or(path) };
    expand(pattern).iter().any(|p| matches(p.as_bytes(), target.as_bytes()))
}

/// `{a,b}` alternatives spelled out, nested ones included.
fn expand(pattern: &str) -> Vec<String> {
    let Some(open) = pattern.find('{') else { return vec![pattern.to_string()] };
    let mut depth = 0;
    let mut close = None;
    let mut cuts = Vec::new();
    for (i, c) in pattern[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + i);
                    break;
                }
            }
            ',' if depth == 1 => cuts.push(open + i),
            _ => {}
        }
    }
    let Some(close) = close else { return vec![pattern.to_string()] };
    let (head, tail) = (&pattern[..open], &pattern[close + 1..]);
    let mut bounds = vec![open];
    bounds.extend(cuts);
    bounds.push(close);
    bounds
        .windows(2)
        .flat_map(|w| expand(&format!("{head}{}{tail}", &pattern[w[0] + 1..w[1]])))
        .collect()
}

fn matches(p: &[u8], s: &[u8]) -> bool {
    match p.first() {
        None => s.is_empty(),
        Some(b'*') if p.get(1) == Some(&b'*') => {
            // `**/` also matches no folder at all.
            let rest = if p.get(2) == Some(&b'/') { &p[3..] } else { &p[2..] };
            (0..=s.len()).any(|i| matches(rest, &s[i..])) || (p.get(2) == Some(&b'/') && matches(&p[2..], s))
        }
        Some(b'*') => (0..=s.len()).take_while(|&i| i == 0 || s[i - 1] != b'/').any(|i| matches(&p[1..], &s[i..])),
        Some(b'?') => s.first().is_some_and(|&c| c != b'/') && matches(&p[1..], &s[1..]),
        Some(b'[') => match p.iter().position(|&c| c == b']') {
            Some(end) if !s.is_empty() => p[1..end].contains(&s[0]) && matches(&p[end + 1..], &s[1..]),
            _ => false,
        },
        Some(&c) => s.first() == Some(&c) && matches(&p[1..], &s[1..]),
    }
}

/// The parameters of willRenameFiles and didRenameFiles.
pub fn params(from: &Path, to: &Path) -> Value {
    json!({ "files": [{ "oldUri": lsp::path_to_uri(from), "newUri": lsp::path_to_uri(to) }] })
}

/// Moves `from` to `to` on disk, making `to`'s folders.
pub fn move_on_disk(from: &Path, to: &Path) -> std::io::Result<()> {
    if to.exists() {
        return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "it already exists"));
    }
    to.parent().map_or(Ok(()), std::fs::create_dir_all)?;
    std::fs::rename(from, to)
}

/// A file whose language server decides for `path`: the file itself, or for a folder the
/// first source file inside it a server knows.
fn representative(path: &Path) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir).ok()?.filter_map(|e| e.ok().map(|e| e.path())).collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                stack.push(p);
            } else if crate::syntax::Language::detect(&p).and_then(lsp::spec_for).is_some() {
                return Some(p);
            }
        }
    }
    None
}

pub fn cli(args: &[String]) -> i32 {
    let mut dry_run = false;
    let mut as_json = false;
    let mut positional = Vec::new();
    for a in args {
        match a.as_str() {
            "--dry-run" => dry_run = true,
            "--json" => as_json = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                return 0;
            }
            s if s.starts_with('-') => {
                eprintln!("codeos mv: unknown option {s}\n\n{USAGE}");
                return 2;
            }
            _ => positional.push(a.clone()),
        }
    }
    let [from, to] = positional.as_slice() else {
        eprintln!("{USAGE}");
        return 2;
    };
    match run(from, to, dry_run) {
        Ok(out) => {
            if as_json {
                println!("{}", out.json);
            } else {
                print!("{}", out.text);
            }
            0
        }
        Err(e) => {
            if as_json {
                println!("{}", json!({ "ok": false, "error": e }));
            } else {
                eprintln!("codeos mv: {e}");
            }
            1
        }
    }
}

pub struct Report {
    pub text: String,
    pub json: Value,
}

pub fn run(from: &str, to: &str, dry_run: bool) -> Result<Report, String> {
    let from_path = full_path(from)?;
    let is_dir = from_path.is_dir();
    // The destination does not exist yet: make it absolute from the current folder.
    let to_path = {
        let t = PathBuf::from(to.trim_end_matches('/'));
        let t = if t.is_absolute() { t } else { std::env::current_dir().map_err(|e| e.to_string())?.join(t) };
        let parent = t.parent().map(Path::to_path_buf).unwrap_or_default();
        let parent = std::fs::canonicalize(&parent).unwrap_or(parent);
        parent.join(t.file_name().ok_or_else(|| format!("{to}: not a file name"))?)
    };
    if to_path.exists() {
        return Err(format!("{to}: it already exists"));
    }
    if to_path.starts_with(&from_path) {
        return Err(format!("can't move {from} into itself"));
    }

    // Ask the server for the edits that follow the move.
    let mut changes: Vec<(PathBuf, Vec<lsp::TextEdit>)> = Vec::new();
    let mut server = String::new();
    let mut root = from_path.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut note = None;
    match representative(&from_path).map(|f| (Session::start(&f), f)) {
        Some((Ok(mut session), file)) => {
            session.doc(&file)?;
            session.loaded()?;
            root = session.root.clone();
            server = session.program.clone();
            let registration = session.capabilities()["workspace"]["fileOperations"]["willRename"].clone();
            if wants(&registration, &from_path, is_dir) {
                let p = params(&from_path, &to_path);
                let pending = || Pending::WillRename { from: from_path.clone(), to: to_path.clone(), input: to.to_string() };
                let result = session.ask("workspace/willRenameFiles", |_| p.clone(), pending)?;
                changes = lsp::workspace_edits(&result);
                if !dry_run {
                    let utf8 = session.utf8();
                    for (file, list) in &changes {
                        let mut f = crate::file::File::open(file).map_err(|e| format!("{}: {e}", file.display()))?;
                        lsp::apply_edits(&mut f.text, list, utf8);
                        f.changed();
                        f.save().map_err(|e| format!("{}: {e}", file.display()))?;
                    }
                }
            } else {
                note = Some(format!("{server} does not update references when files move; moved as a plain rename"));
            }
        }
        Some((Err(e), _)) => note = Some(format!("no language server ({e}); moved as a plain rename")),
        None => note = Some("no source file a language server knows; moved as a plain rename".into()),
    }
    if !dry_run {
        move_on_disk(&from_path, &to_path).map_err(|e| format!("can't move {from}: {e}"))?;
    }

    let rel = |p: &Path| p.strip_prefix(&root).unwrap_or(p).display().to_string();
    let edits: usize = changes.iter().map(|(_, e)| e.len()).sum();
    let mut text = format!("{} {} -> {}\n", if dry_run { "Would move" } else { "Moved" }, rel(&from_path), rel(&to_path));
    if let Some(n) = &note {
        text.push_str(&format!("  {n}\n"));
    } else if edits == 0 {
        text.push_str(&format!("  {server}: nothing refers to it by path\n"));
    } else {
        let verb = if dry_run { "would update" } else { "updated" };
        text.push_str(&format!("  {server} {verb} {edits} {} in {} {}:\n", plural(edits, "reference"), changes.len(), plural(changes.len(), "file")));
        for (p, list) in &changes {
            for e in list {
                let line = e.start["line"].as_u64().unwrap_or(0) + 1;
                text.push_str(&format!("    {}:{line}  {}\n", rel(p), e.text.lines().next().unwrap_or("").trim()));
            }
        }
    }
    let json = json!({
        "ok": true,
        "dry_run": dry_run,
        "from": rel(&from_path),
        "to": rel(&to_path),
        "server": server,
        "note": note,
        "edits": edits,
        "files": changes.iter().map(|(p, e)| json!({ "path": rel(p), "edits": e.len() })).collect::<Vec<_>>(),
    });
    Ok(Report { text, json })
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 { word.to_string() } else { format!("{word}s") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_match_like_lsp_filters() {
        assert!(glob("**/*.rs", "/p/src/shop.rs"));
        assert!(!glob("**/*.rs", "/p/src/shop.rsx"));
        assert!(glob("**", "/p/src/a"));
        assert!(glob("**/*.{ts,tsx,js}", "/p/web/cart.tsx"));
        assert!(!glob("**/*.{ts,tsx,js}", "/p/web/cart.css"));
        assert!(glob("*.json", "/p/a/package.json"));
        assert!(glob("src/**/*.rs", "src/main.rs"));
        assert!(!glob("src/*.rs", "src/a/main.rs"));
        assert!(glob("file.[jt]s", "/x/file.ts"));
    }

    #[test]
    fn registrations_say_which_moves_they_want() {
        let ra = json!({ "filters": [
            { "scheme": "file", "pattern": { "glob": "**/*.rs", "matches": "file" } },
            { "scheme": "file", "pattern": { "glob": "**", "matches": "folder" } }
        ] });
        assert!(wants(&ra, Path::new("/p/src/shop.rs"), false));
        assert!(wants(&ra, Path::new("/p/src/shop"), true));
        assert!(!wants(&ra, Path::new("/p/README.md"), false));
        assert!(!wants(&Value::Null, Path::new("/p/src/shop.rs"), false));
        let tsc = json!({ "filters": [{ "scheme": "file", "pattern": { "glob": "**/*.{ts,tsx,js,jsx,cts,cjs,mts,mjs,json}" } }] });
        assert!(wants(&tsc, Path::new("/p/shop.ts"), false));
        assert_eq!(params(Path::new("/p/a.rs"), Path::new("/p/b.rs"))["files"][0]["newUri"], "file:///p/b.rs");
    }
}
