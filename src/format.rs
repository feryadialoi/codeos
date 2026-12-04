//! External formatters, as conform.nvim runs them: per language, commands that read the
//! file on stdin and write it formatted on stdout. The first installed one runs (or, for a
//! chain such as Go's goimports then gofumpt, every installed one in turn); with none
//! installed the language server formats. `[format.<language>]` in config.toml replaces the
//! built-in list.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use crate::syntax::Language;
use crate::tools::{self, Spec};

/// How long one formatter may take before the text is kept as it was.
const TIMEOUT: Duration = Duration::from_secs(5);

/// The built-in formatters of a language.
pub fn builtin(language: Language) -> Option<Spec> {
    let prettier: &[&[&str]] = &[&["prettier", "--stdin-filepath", "{path}"]];
    Some(match language {
        Language::Go => Spec { commands: tools::owned(&[&["goimports"], &["gofumpt"]]), chain: true, fallback: tools::owned(&[&["gofmt"]]) },
        Language::Rust => Spec::first(&[&["rustfmt", "--edition", "{edition}"]]),
        Language::Python => Spec::first(&[&["ruff", "format", "--stdin-filename", "{path}", "-"]]),
        Language::JavaScript
        | Language::TypeScript
        | Language::Tsx
        | Language::Json
        | Language::Css
        | Language::Html
        | Language::Markdown
        | Language::Yaml => Spec::first(prettier),
        Language::Toml => Spec::first(&[&["taplo", "fmt", "-"]]),
        Language::Shell => Spec::first(&[&["shfmt"]]),
        _ => return None,
    })
}

/// The command lines that format `file`, in order, each filled in for it; empty when none
/// of its formatters is installed (the language server formats then).
pub fn commands(language: Language, file: &Path, root: &Path, config: &HashMap<String, Spec>) -> Vec<Vec<String>> {
    let Some(spec) = config.get(&tools::key(language)).cloned().or_else(|| builtin(language)) else { return Vec::new() };
    let installed = |list: &[Vec<String>]| -> Vec<Vec<String>> { list.iter().filter_map(|c| tools::fill(c, file, root)).collect() };
    let mut found = installed(&spec.commands);
    if found.is_empty() {
        found = installed(&spec.fallback);
    }
    if !spec.chain {
        found.truncate(1);
    }
    found
}

/// `text` through each command in turn. Err with the failing formatter's stderr.
pub fn run(commands: &[Vec<String>], text: &str, root: &Path) -> Result<String, String> {
    let mut text = text.to_string();
    for command in commands {
        let name = tools::short(&command[0]).to_string();
        let out = tools::run(command, Some(&text), root, TIMEOUT)?;
        if !out.success {
            let err = out.stderr.trim();
            let err = if err.is_empty() { out.stdout.trim() } else { err };
            return Err(format!("{name}: {}", err.lines().take(3).collect::<Vec<_>>().join(" ")));
        }
        // A formatter that prints nothing for a non-empty file failed without saying so.
        if out.stdout.is_empty() && !text.trim().is_empty() {
            return Err(format!("{name} printed nothing"));
        }
        text = out.stdout;
    }
    Ok(text)
}

/// The changes from `old` to `new` as whole-line replacements: (first old line, old line
/// count, new lines). Only changed lines are touched, so marks and the view stay put.
pub fn line_edits(old: &str, new: &str) -> Vec<(usize, usize, String)> {
    use similar::{DiffOp, TextDiff};
    let diff = TextDiff::from_lines(old, new);
    let new_lines: Vec<&str> = diff.new_slices().to_vec();
    let mut out = Vec::new();
    for op in diff.ops() {
        match *op {
            DiffOp::Equal { .. } => {}
            DiffOp::Delete { old_index, old_len, .. } => out.push((old_index, old_len, String::new())),
            DiffOp::Insert { old_index, new_index, new_len } => out.push((old_index, 0, new_lines[new_index..new_index + new_len].concat())),
            DiffOp::Replace { old_index, old_len, new_index, new_len } => {
                out.push((old_index, old_len, new_lines[new_index..new_index + new_len].concat()))
            }
        }
    }
    out
}

/// Where the cursor at (`line`, `col`) of `old` is after `edits`: an unchanged line moves
/// by what came before it; in a replaced block it goes to the new line most like its own
/// (the same line reindented, say), its column shifted by the change in indentation.
pub fn moved_cursor(old: &str, edits: &[(usize, usize, String)], line: usize, col: usize) -> (usize, usize) {
    let mut delta: isize = 0;
    for (start, len, text) in edits {
        let new_lines: Vec<&str> = text.split_inclusive('\n').collect();
        if line < *start {
            break;
        }
        if line < start + len {
            let Some(mine) = old.split_inclusive('\n').nth(line) else { break };
            let compact = |l: &str| l.chars().filter(|c| !c.is_whitespace()).collect::<String>();
            let indent = |l: &str| l.chars().take_while(|c| *c == ' ' || *c == '\t').count();
            let offset = (line - start).min(new_lines.len().saturating_sub(1));
            let best = new_lines
                .iter()
                .position(|l| compact(l) == compact(mine))
                .or_else(|| {
                    let ratio = |l: &str| similar::TextDiff::from_chars(mine.trim(), l.trim()).ratio();
                    let (i, r) = new_lines.iter().enumerate().map(|(i, l)| (i, ratio(l))).max_by(|a, b| a.1.total_cmp(&b.1))?;
                    (r > 0.6).then_some(i)
                })
                .unwrap_or(offset);
            let at = (*start as isize + delta) as usize + best;
            let (was, now) = (indent(mine), new_lines.get(best).map_or(0, |l| indent(l)));
            let col = if col >= was { col - was + now } else { col.min(now) };
            return (at, col);
        }
        delta += new_lines.len() as isize - *len as isize;
    }
    ((line as isize + delta).max(0) as usize, col)
}

impl crate::app::App {
    /// Formats the current file with its external formatters. None when it has none
    /// installed (the language server formats then); else whether it worked, with the
    /// message set either way. The text changes as one undo step, only where it differs,
    /// and the cursor stays on its line.
    pub fn format_external(&mut self) -> Option<bool> {
        let root = self.root.clone();
        let e = self.current()?;
        let (path, language) = (e.file.path.clone()?, e.file.language?);
        let cmds = commands(language, &path, &root, &self.formatters);
        if cmds.is_empty() {
            return None;
        }
        let names: Vec<&str> = cmds.iter().map(|c| tools::short(&c[0])).collect();
        let names = names.join(" + ");
        let old = e.file.text.to_string();
        let new = match run(&cmds, &old, &root) {
            Ok(new) => new,
            Err(err) => {
                self.message = Some(format!("Not formatted: {err}"));
                return Some(false);
            }
        };
        let e = self.editor()?;
        let name = e.file.name();
        let edits = line_edits(&old, &new);
        if edits.is_empty() {
            self.message = Some(format!("{name} is already formatted ({names})"));
            return Some(true);
        }
        let (line, col) = e.line_col(e.cursor);
        let (line, col) = moved_cursor(&old, &edits, line, col);
        let text_edits: Vec<crate::lsp::TextEdit> = edits
            .iter()
            .map(|(start, len, text)| crate::lsp::TextEdit {
                start: serde_json::json!({ "line": start, "character": 0 }),
                end: serde_json::json!({ "line": start + len, "character": 0 }),
                text: text.clone(),
            })
            .collect();
        e.apply_lsp_edits(&text_edits, true);
        let line = line.min(e.line_count().saturating_sub(1));
        e.cursor = (e.line_start(line) + col).min(e.line_end(line));
        self.message = Some(format!("Formatted {name} ({names})"));
        Some(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(old: &str, edits: &[(usize, usize, String)]) -> String {
        let mut lines: Vec<String> = old.split_inclusive('\n').map(String::from).collect();
        for (start, len, text) in edits.iter().rev() {
            lines.splice(start..&(start + len), std::iter::once(text.clone()));
        }
        lines.concat()
    }

    #[test]
    fn only_changed_lines_are_replaced() {
        let old = "package main\nimport \"fmt\"\nfunc main() {\nfmt.Println(1)\n}\n";
        let new = "package main\n\nimport \"fmt\"\n\nfunc main() {\n\tfmt.Println(1)\n}\n";
        let edits = line_edits(old, new);
        assert_eq!(apply(old, &edits), new);
        assert!(edits.iter().all(|e| e.0 != 0), "the first line was not touched: {edits:?}");
        // The cursor follows its line: fmt.Println (3) is line 5 now, a tab further in.
        assert_eq!(moved_cursor(old, &edits, 3, 4), (5, 5));
        assert_eq!(moved_cursor(old, &edits, 0, 2), (0, 2));
        assert_eq!(moved_cursor(old, &edits, 2, 0), (4, 0));
        assert_eq!(moved_cursor(old, &edits, 4, 0), (6, 0));
        assert!(line_edits(new, new).is_empty());
    }

    #[test]
    fn go_runs_both_formatters_and_rust_reads_its_edition() {
        let go = builtin(Language::Go).unwrap();
        assert!(go.chain && go.commands.len() == 2 && go.fallback[0][0] == "gofmt");
        let mut config = HashMap::new();
        config.insert("go".to_string(), Spec::first(&[&["no-such-formatter"]]));
        assert!(commands(Language::Go, Path::new("/tmp/x.go"), Path::new("/tmp"), &config).is_empty());
        assert!(builtin(Language::Rust).unwrap().commands[0].contains(&"{edition}".to_string()));
    }

    #[test]
    fn a_failing_formatter_reports_its_stderr() {
        let cwd = std::env::temp_dir();
        let sh = |script: &str| vec!["sh".to_string(), "-c".to_string(), script.to_string()];
        assert_eq!(run(&[sh("tr a-z A-Z")], "abc\n", &cwd).unwrap(), "ABC\n");
        let err = run(&[sh("echo 'syntax error at 3:1' >&2; exit 2")], "x\n", &cwd).unwrap_err();
        assert!(err.contains("syntax error at 3:1"), "{err}");
        // Chained: the second reads the first's output.
        assert_eq!(run(&[sh("tr a b"), sh("tr b c")], "a\n", &cwd).unwrap(), "c\n");
    }

    #[test]
    fn real_formatters_when_installed() {
        let cwd = std::env::temp_dir();
        let file = cwd.join("x.go");
        let cmds = commands(Language::Go, &file, &cwd, &HashMap::new());
        if cmds.is_empty() {
            eprintln!("skipped: no Go formatter installed");
            return;
        }
        let out = run(&cmds, "package main\nfunc main() {\nprintln(1)\n}\n", &cwd).unwrap();
        assert_eq!(out, "package main\n\nfunc main() {\n\tprintln(1)\n}\n");
    }
}
