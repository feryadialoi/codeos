//! Source Control: the sidebar view of what changed (Staged and Changes), diffs in a tab,
//! stage and unstage, and commit. Everything goes through the git command.

use std::path::{Path, PathBuf};
use std::process::Command;

use ropey::Rope;

use crate::app::{App, Focus};
use crate::editor::Editor;
use crate::file::File;
use crate::palette::{Mode, Palette};

/// One row of the view: a section title or a file in it.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Header { staged: bool, count: usize },
    File { rel: String, staged: bool, status: char },
}

#[derive(Default)]
pub struct Scm {
    pub rows: Vec<Row>,
    pub selected: usize,
    pub scroll: usize,
}

/// Runs git in `dir`: its output, or its error text.
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let err = if err.is_empty() { String::from_utf8_lossy(&out.stdout).trim().to_string() } else { err };
        Err(err.lines().last().unwrap_or("git failed").to_string())
    }
}

/// The rows for `git status --porcelain=v1 -z` output: staged files, then the rest.
pub fn rows(status: &[u8]) -> Vec<Row> {
    let mut staged = Vec::new();
    let mut changes = Vec::new();
    let mut parts = status.split(|b| *b == 0).filter(|p| p.len() > 3);
    while let Some(entry) = parts.next() {
        let (x, y) = (entry[0] as char, entry[1] as char);
        let rel = String::from_utf8_lossy(&entry[3..]).into_owned();
        if x == 'R' || x == 'C' {
            parts.next();
        }
        if x == '?' {
            changes.push(Row::File { rel, staged: false, status: 'U' });
            continue;
        }
        if x != ' ' {
            staged.push(Row::File { rel: rel.clone(), staged: true, status: x });
        }
        if y != ' ' {
            changes.push(Row::File { rel, staged: false, status: y });
        }
    }
    let mut out = Vec::new();
    if !staged.is_empty() {
        out.push(Row::Header { staged: true, count: staged.len() });
        out.extend(staged);
    }
    out.push(Row::Header { staged: false, count: changes.len() });
    out.extend(changes);
    out
}

impl Scm {
    pub fn selected_file(&self) -> Option<(&str, bool, char)> {
        match self.rows.get(self.selected)? {
            Row::File { rel, staged, status } => Some((rel, *staged, *status)),
            Row::Header { .. } => None,
        }
    }

    pub fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    pub fn down(&mut self) {
        if self.selected + 1 < self.rows.len() {
            self.selected += 1;
        }
    }
}

impl App {
    fn git_top(&self) -> Option<PathBuf> {
        self.git.top.clone()
    }

    /// Reads the changes again, keeping the selection on the same file when it is still there.
    pub fn scm_refresh(&mut self) {
        let Some(top) = self.git_top() else {
            self.scm.rows.clear();
            return;
        };
        let keep = self.scm.selected_file().map(|(r, s, _)| (r.to_string(), s));
        let out = Command::new("git").arg("-C").arg(&top).args(["status", "--porcelain=v1", "-z"]).output();
        self.scm.rows = out.map(|o| rows(&o.stdout)).unwrap_or_default();
        let found = keep.and_then(|(rel, staged)| {
            self.scm.rows.iter().position(|r| matches!(r, Row::File { rel: r2, staged: s2, .. } if *r2 == rel && *s2 == staged))
        });
        self.scm.selected = found.unwrap_or_else(|| self.scm.rows.iter().position(|r| matches!(r, Row::File { .. })).unwrap_or(0));
        self.scm.selected = self.scm.selected.min(self.scm.rows.len().saturating_sub(1));
        self.git.refresh(true);
    }

    /// ⌃⇧G: shows Source Control in the sidebar and focuses it; again, back to the Explorer.
    pub fn toggle_scm(&mut self) {
        if self.git_top().is_none() {
            self.message = Some("Not a Git repository".into());
            return;
        }
        if self.show_scm && self.focus == Focus::SourceControl {
            self.show_scm = false;
            self.focus = Focus::Explorer;
            return;
        }
        self.show_scm = true;
        self.show_explorer = true;
        self.focus = Focus::SourceControl;
        self.scm_refresh();
    }

    /// Opens the selected file's diff in a read-only tab.
    pub fn scm_open_diff(&mut self) {
        let Some(top) = self.git_top() else { return };
        let Some((rel, staged, status)) = self.scm.selected_file().map(|(r, s, c)| (r.to_string(), s, c)) else { return };
        let text = if status == 'U' {
            // Untracked: the whole file is new.
            std::fs::read_to_string(top.join(&rel))
                .map(|t| format!("new file {rel}\n@@ +1,{} @@\n{}", t.lines().count(), t.lines().map(|l| format!("+{l}\n")).collect::<String>()))
                .unwrap_or_else(|e| format!("{rel}: {e}\n"))
        } else {
            let mut args = vec!["diff", "--no-color", "--no-ext-diff"];
            if staged {
                args.push("--cached");
            }
            args.extend(["--", &rel]);
            git(&top, &args).unwrap_or_else(|e| format!("git diff failed: {e}\n"))
        };
        let title = format!("{} ({})", Path::new(&rel).file_name().unwrap_or_default().to_string_lossy(), if staged { "staged" } else { "changes" });
        // The same diff tab is reused.
        let mut file = File::view(title.clone(), Rope::from_str(&text), Some(crate::syntax::Language::Diff));
        file.indent = crate::file::Indent::Spaces(4);
        match self.tabs.iter().position(|e| e.file.title.as_deref() == Some(&title)) {
            Some(i) => {
                self.tabs[i] = Editor::new(file);
                self.active = i;
            }
            None => {
                self.tabs.push(Editor::new(file));
                self.active = self.tabs.len() - 1;
            }
        }
        self.follow_cursor = true;
    }

    /// Stages a file from Changes, or unstages one from Staged.
    pub fn scm_toggle_stage(&mut self) {
        let Some(top) = self.git_top() else { return };
        let Some((rel, staged, _)) = self.scm.selected_file().map(|(r, s, c)| (r.to_string(), s, c)) else { return };
        let result = if staged { git(&top, &["restore", "--staged", "--", &rel]) } else { git(&top, &["add", "--", &rel]) };
        match result {
            Ok(_) => self.message = Some(format!("{} {rel}", if staged { "Unstaged" } else { "Staged" })),
            Err(e) => self.message = Some(format!("Can't {} {rel}: {e}", if staged { "unstage" } else { "stage" })),
        }
        self.scm_refresh();
    }

    pub fn scm_stage_all(&mut self) {
        let Some(top) = self.git_top() else { return };
        match git(&top, &["add", "-A"]) {
            Ok(_) => self.message = Some("Staged all changes".into()),
            Err(e) => self.message = Some(format!("Can't stage: {e}")),
        }
        self.scm_refresh();
    }

    /// Asks for the commit message.
    pub fn scm_commit_prompt(&mut self) {
        if !self.scm.rows.iter().any(|r| matches!(r, Row::File { staged: true, .. })) {
            self.message = Some("Nothing staged: stage files with s, or all with a".into());
            return;
        }
        self.palette = Some(Palette::new(Mode::Commit, Vec::new(), String::new()));
    }

    pub fn scm_commit(&mut self, message: &str) {
        let message = message.trim();
        let Some(top) = self.git_top() else { return };
        if message.is_empty() {
            self.message = Some("Commit message is empty: nothing committed".into());
            return;
        }
        match git(&top, &["commit", "-m", message]) {
            Ok(out) => {
                // "[branch abc1234] message"
                let first = out.lines().next().unwrap_or("").to_string();
                self.message = Some(format!("Committed {first}"));
            }
            Err(e) => self.message = Some(format!("Commit failed: {e}")),
        }
        self.scm_refresh();
        self.branch = crate::app::git_branch(&self.root);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_split_staged_and_changes() {
        let out = b"M  a.rs\0MM b.rs\0 M c.rs\0?? d.rs\0R  new.rs\0old.rs\0";
        let r = rows(out);
        let f = |rel: &str, staged, status| Row::File { rel: rel.into(), staged, status };
        assert_eq!(
            r,
            vec![
                Row::Header { staged: true, count: 3 },
                f("a.rs", true, 'M'),
                f("b.rs", true, 'M'),
                f("new.rs", true, 'R'),
                Row::Header { staged: false, count: 3 },
                f("b.rs", false, 'M'),
                f("c.rs", false, 'M'),
                f("d.rs", false, 'U'),
            ]
        );
        assert_eq!(rows(b""), vec![Row::Header { staged: false, count: 0 }]);
    }
}
