//! Hunks in the editor, like gitsigns: jump between changes, preview one, stage it, or put
//! the base lines back. The base is the file in the index, the same text the gutter marks use.

use std::path::PathBuf;

use crate::app::App;
use crate::git::{Hunk, hunk_lines, hunk_patch_of, hunks};
use crate::language::Popup;
use crate::scm::git_stdin;

/// The file under the cursor with what the hunk commands need.
struct Here {
    top: PathBuf,
    rel: String,
    path: PathBuf,
    base: String,
    text: String,
    line: usize,
}

/// Where a hunk is shown: its first line, kept inside the text.
fn shown_at(h: &Hunk, last: usize) -> usize {
    h.new_start.min(last)
}

/// The index of the hunk holding `line`.
fn hunk_at(list: &[Hunk], line: usize, last: usize) -> Option<usize> {
    list.iter().position(|h| if h.new_len == 0 { shown_at(h, last) == line } else { h.contains(line) })
}

impl App {
    fn hunk_here(&mut self) -> Option<Here> {
        let Some(top) = self.git.top.clone() else {
            self.message = Some("Not a Git repository".into());
            return None;
        };
        let e = self.current()?;
        let Some(path) = e.file.path.clone() else {
            self.message = Some("Save the file first: hunks compare it with Git".into());
            return None;
        };
        let text = e.file.text.to_string();
        let line = e.line_of(e.cursor);
        let Ok(rel) = path.strip_prefix(&top) else { return None };
        let rel = rel.to_string_lossy().replace('\\', "/");
        let Some(base) = self.git.base_text(&path).map(str::to_string) else {
            self.message = Some("Git does not track this file yet".into());
            return None;
        };
        Some(Here { top, rel, path, base, text, line })
    }

    /// ]c and [c: the `n`th next or previous changed hunk, wrapping.
    pub fn jump_hunk(&mut self, forward: bool, n: usize) {
        // A diff or review tab moves between its @@ lines.
        if self.current().is_some_and(|e| e.file.diff_of.is_some() || e.file.review_of.is_some()) || self.git_view_here().is_some() {
            self.jump_diff_hunk(forward, n);
            return;
        }
        let Some(h) = self.hunk_here() else { return };
        let list = hunks(&h.base, &h.text);
        if list.is_empty() {
            self.message = Some("No changes in this file".into());
            return;
        }
        let last = h.text.lines().count().max(1) - 1;
        let mut line = h.line;
        let mut index = 0;
        for _ in 0..n.max(1) {
            index = if forward {
                list.iter().position(|x| shown_at(x, last) > line).unwrap_or(0)
            } else {
                list.iter().rposition(|x| shown_at(x, last) < line).unwrap_or(list.len() - 1)
            };
            line = shown_at(&list[index], last);
        }
        if let Some(e) = self.editor() {
            e.go_to_line(line, 0);
        }
        self.follow_cursor = true;
        self.message = Some(format!("Change {} of {}", index + 1, list.len()));
    }

    /// The hunk under the cursor, or a message why there is none.
    fn current_hunk(&mut self) -> Option<(Here, Hunk, usize, usize)> {
        let h = self.hunk_here()?;
        let list = hunks(&h.base, &h.text);
        let last = h.text.lines().count().max(1) - 1;
        let Some(i) = hunk_at(&list, h.line, last) else {
            self.message = Some("The cursor is not in a changed hunk".into());
            return None;
        };
        let hunk = list[i];
        let total = list.len();
        Some((h, hunk, i + 1, total))
    }

    /// Git: Preview Hunk: the hunk under the cursor as a diff in a popup.
    pub fn preview_hunk(&mut self) {
        let Some((h, hunk, i, total)) = self.current_hunk() else { return };
        let mut text = format!("{}\n", hunk.header());
        text.push_str(&hunk_lines(&h.base, &h.text, &hunk).concat().replace("\n\\ No newline at end of file", ""));
        self.popup = Some(Popup { title: format!("Hunk {i} of {total}"), text, diff: true, scroll: 0 });
    }

    /// Git: Stage Hunk, from the editor: the hunk goes to the index; the file is not touched.
    pub fn stage_editor_hunk(&mut self) {
        let Some((h, hunk, i, total)) = self.current_hunk() else { return };
        let patch = hunk_patch_of(&h.rel, &h.base, &h.text, &hunk);
        match git_stdin(&h.top, &["apply", "--cached", "--unidiff-zero", "--whitespace=nowarn", "-"], patch.as_bytes()) {
            Ok(_) => {
                self.git.invalidate(&h.path);
                self.message = Some(format!("Staged hunk {i} of {total} of {}", h.rel));
            }
            Err(e) => {
                self.message = Some(format!("Can't stage the hunk: {e}"));
                return;
            }
        }
        self.git.refresh(true);
        if self.show_scm {
            self.scm_refresh();
        }
    }

    /// Git: Reset Hunk: the base lines come back into the buffer as one undo step. Not saved.
    pub fn reset_hunk(&mut self) {
        let Some((h, hunk, _, _)) = self.current_hunk() else { return };
        let old: String = h.base.split_inclusive('\n').skip(hunk.old_start).take(hunk.old_len).collect();
        let Some(e) = self.editor() else { return };
        let start = if hunk.new_start >= e.line_count() { e.len() } else { e.line_start(hunk.new_start) };
        let end_line = hunk.new_start + hunk.new_len;
        let end = if end_line >= e.line_count() { e.len() } else { e.line_start(end_line) };
        e.begin_group();
        e.replace_range(start, end, &old);
        e.end_group();
        self.follow_cursor = true;
        self.message = Some("Reset the hunk (not saved)".into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hunks_and_headers() {
        let base = "a\nb\nc\nd\ne\n";
        let text = "a\nB\nc\nx\ny\ne\n";
        let list = hunks(base, text);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].header(), "@@ -2 +2 @@");
        assert_eq!(list[1].header(), "@@ -4 +4,2 @@");
        let gone = hunks(base, "a\nb\nd\ne\n");
        assert_eq!(gone[0].header(), "@@ -3 +2,0 @@");
        let added = hunks(base, "a\nb\nq\nc\nd\ne\n");
        assert_eq!(added[0].header(), "@@ -2,0 +3 @@");
    }
}
