//! `codeos imports <file>...`: after an edit, remove the unused imports and sort the rest
//! through the language server (the code action `source.organizeImports` over the whole
//! file), save the file and say which lines changed. The steps of a code action are in
//! `src/actions.rs`.

use serde_json::{Value, json};
use similar::{ChangeTag, TextDiff};

use crate::actions;
use crate::cli::{Sessions, full_path};
use crate::query::Output;

const KIND: &str = "source.organizeImports";

/// Lines with their numbers, from 1.
type Lines = Vec<(usize, String)>;

/// What happened to one file.
#[derive(Debug, PartialEq)]
enum Status {
    /// Written: the lines taken out (old line number, text) and put in (new line number, text).
    Organized { removed: Vec<(usize, String)>, added: Vec<(usize, String)> },
    Already,
    /// The server does not offer the action.
    Unsupported(String),
    Error(String),
}

/// Organizes the imports of each file; the answer lists every file. Fails only when every
/// file failed with an error.
pub fn query(sessions: &mut Sessions, files: &[String]) -> Result<Output, String> {
    let results: Vec<(String, Status)> = files
        .iter()
        .map(|file| match organize(sessions, file) {
            Ok(done) => done,
            Err(e) => (file.clone(), Status::Error(without_path(file, &e))),
        })
        .collect();
    if results.iter().all(|(_, s)| matches!(s, Status::Error(_))) {
        return Err(results.iter().map(|(file, s)| text_of(file, s)).collect());
    }
    let text = results.iter().map(|(file, s)| text_of(file, s)).collect();
    let list: Vec<Value> = results.iter().map(|(file, s)| json_of(file, s)).collect();
    Ok(Output { text, json: json!({ "files": list }) })
}

/// An error without the file's full path in front of it: the answer names the file as given.
fn without_path(file: &str, error: &str) -> String {
    let full = full_path(file).map(|p| p.display().to_string()).unwrap_or_else(|_| file.to_string());
    error.strip_prefix(&format!("{full}: ")).unwrap_or(error).to_string()
}

fn organize(sessions: &mut Sessions, file: &str) -> Result<(String, Status), String> {
    let path = full_path(file)?;
    let session = sessions.for_path(&path)?;
    let shown = session.shows(&path);
    let text = session.doc(&path)?;
    // The server's capabilities come with its answer to initialize.
    session.loaded()?;
    if !actions::supports(session.capabilities(), KIND) {
        return Ok((shown, Status::Unsupported(format!("{} does not organize imports", session.program))));
    }
    let found = actions::list(session, &path, &text, None, KIND)?;
    // The server's preferred action first; an exact kind before a sub kind.
    let Some(action) = found.iter().find(|a| a["kind"] == KIND).or(found.first()) else {
        return Ok((shown, Status::Already));
    };
    let changed = actions::run(session, action)?;
    let Some(mine) = changed.iter().find(|c| c.path == path) else {
        return Ok((shown, Status::Already));
    };
    let (removed, added) = line_changes(&mine.before.to_string(), &mine.after.to_string());
    Ok((shown, Status::Organized { removed, added }))
}

/// The lines taken out of `before` and put into `after`, with their line numbers (from 1).
fn line_changes(before: &str, after: &str) -> (Lines, Lines) {
    let (mut removed, mut added) = (Vec::new(), Vec::new());
    for change in TextDiff::from_lines(before, after).iter_all_changes() {
        let line = change.value().trim_end_matches(['\n', '\r']).to_string();
        match change.tag() {
            ChangeTag::Delete => removed.push((change.old_index().unwrap_or(0) + 1, line)),
            ChangeTag::Insert => added.push((change.new_index().unwrap_or(0) + 1, line)),
            ChangeTag::Equal => {}
        }
    }
    (removed, added)
}

fn plural(n: usize) -> String {
    format!("{n} line{}", if n == 1 { "" } else { "s" })
}

fn text_of(file: &str, status: &Status) -> String {
    match status {
        Status::Organized { removed, added } => {
            let mut out = format!("{file}: organized, {} removed, {} added\n", plural(removed.len()), plural(added.len()));
            for (n, line) in removed {
                out.push_str(&format!("  -{n}  {line}\n"));
            }
            for (n, line) in added {
                out.push_str(&format!("  +{n}  {line}\n"));
            }
            out
        }
        Status::Already => format!("{file}: already organized\n"),
        Status::Unsupported(why) => format!("{file}: {why}\n"),
        Status::Error(e) => format!("{file}: {e}\n"),
    }
}

fn json_of(file: &str, status: &Status) -> Value {
    let lines = |list: &[(usize, String)]| list.iter().map(|(n, l)| json!({ "line": n, "text": l })).collect::<Vec<_>>();
    match status {
        Status::Organized { removed, added } => json!({ "path": file, "status": "organized", "removed": lines(removed), "added": lines(added) }),
        Status::Already => json!({ "path": file, "status": "already organized" }),
        Status::Unsupported(why) => json!({ "path": file, "status": "unsupported", "reason": why }),
        Status::Error(e) => json!({ "path": file, "status": "error", "error": e }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_taken_out_and_put_in_are_listed_with_their_numbers() {
        // spec: organize-imports.AC-001
        let before = "import (\n\t\"os\"\n\t\"fmt\"\n)\n";
        let after = "import (\n\t\"fmt\"\n)\n";
        let (removed, added) = line_changes(before, after);
        assert_eq!(removed, vec![(2, "\t\"os\"".to_string())]);
        assert!(added.is_empty());
        let text = text_of("main.go", &Status::Organized { removed, added });
        assert_eq!(text, "main.go: organized, 1 line removed, 0 lines added\n  -2  \t\"os\"\n");
    }

    #[test]
    fn a_file_the_server_cannot_organize_is_reported_beside_the_others() {
        // spec: organize-imports.AC-003
        let results = [
            ("a.go".to_string(), Status::Organized { removed: vec![(3, "\"os\"".into())], added: Vec::new() }),
            ("b.rs".to_string(), Status::Unsupported("rust-analyzer does not organize imports".into())),
            ("c.go".to_string(), Status::Already),
        ];
        let text: String = results.iter().map(|(f, s)| text_of(f, s)).collect();
        assert!(text.contains("a.go: organized, 1 line removed"), "{text}");
        assert!(text.contains("b.rs: rust-analyzer does not organize imports"), "{text}");
        assert!(text.contains("c.go: already organized"), "{text}");
        assert_eq!(json_of("b.rs", &results[1].1)["status"], "unsupported");
    }
}
