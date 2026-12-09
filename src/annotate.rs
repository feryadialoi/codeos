//! Annotations: what the person writes on a line or on several lines of any file (Space N, or
//! "Agent: Annotate Lines"), for the agent working in the same checkout.
//!
//! They are review comments (comments.rs) on the branch that is checked out, kept in the
//! repository's shared git folder. So an agent reads them the way it reads review comments,
//! `codeos review comments` or the `review_comments` MCP tool, and answers with `codeos
//! review done <id> [reply]`. The editor shows each one after its first line, and the reply
//! once the agent has answered, re-read when the file watcher sees the comments change.

use std::path::{Path, PathBuf};

use crate::app::App;
use crate::comments::{self, Comment};
use crate::palette::{Mode, Palette};

/// The checked-out branch's annotations.
pub struct Annotations {
    /// Where the comments are kept; empty when the project is not in a git repository.
    pub dir: PathBuf,
    pub label: String,
    pub list: Vec<Comment>,
}

/// What the prompt is for: the file (relative to the repository), the first line (from 1) and
/// the lines' text, with the lines above and below them.
pub struct Pending {
    file: String,
    first: usize,
    lines: Vec<String>,
    around: (Option<String>, Option<String>),
}

/// One annotation as the editor draws it, on the line (from 0) it is on now.
pub struct Shown {
    pub line: usize,
    pub id: u32,
    /// How many lines it is about.
    pub lines: usize,
    pub text: String,
    pub done: bool,
    pub reply: Option<String>,
}

impl App {
    /// Reads the annotations again (on a start, a checkout, or a change to the comments).
    pub(crate) fn annotations_load(&mut self) {
        let Some(top) = self.git.top.clone() else {
            self.annotations = None;
            return;
        };
        let dir = comments::dir_of(&top).unwrap_or_default();
        let label = comments::label_of(&top).unwrap_or_default();
        let list = if dir.as_os_str().is_empty() { Vec::new() } else { comments::load(&dir, &label).into_iter().filter(|c| c.end.is_some()).collect() };
        self.annotations = Some(Annotations { dir, label, list });
    }

    /// The folder the file watcher should watch for the agent's replies, once it exists.
    pub(crate) fn annotations_dir(&self) -> Option<PathBuf> {
        self.annotations.as_ref().map(|a| a.dir.clone()).filter(|d| d.is_dir())
    }

    /// A file's path relative to the repository, as comments name it.
    fn repo_path(&self, path: &Path) -> Option<String> {
        let top = self.git.top.as_ref()?;
        let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let rel = real(path).strip_prefix(real(top)).ok()?.to_string_lossy().replace('\\', "/");
        Some(rel)
    }

    /// The annotations on tab `tab`'s file, each on the line it is on now.
    pub(crate) fn annotations_shown(&self, tab: usize) -> Vec<Shown> {
        let Some(a) = self.annotations.as_ref().filter(|a| !a.list.is_empty()) else { return Vec::new() };
        let Some(e) = self.tabs.get(tab) else { return Vec::new() };
        let Some(rel) = e.file.path.as_deref().and_then(|p| self.repo_path(p)) else { return Vec::new() };
        let count = e.file.text.len_lines();
        let line_text = |i: usize| e.file.text.line(i).to_string().trim_end_matches(['\n', '\r']).to_string();
        a.list
            .iter()
            .filter(|c| c.file == rel)
            .map(|c| Shown {
                line: comments::annotation_line(c, count, line_text),
                id: c.id,
                lines: c.hunk.len().max(1),
                text: c.text.clone(),
                done: c.done,
                reply: c.reply.clone(),
            })
            .collect()
    }

    /// Space N: a prompt for an annotation on the cursor's line, or the selected lines.
    pub(crate) fn annotate_prompt(&mut self) {
        if self.git.top.is_none() {
            self.message = Some("Annotations need a git repository: the agent reads them from it".into());
            return;
        }
        let Some(e) = self.current() else { return };
        let Some(path) = e.file.path.clone() else {
            self.message = Some("Save the file first, so the agent can find it".into());
            return;
        };
        let (first, last) = match e.selection() {
            // A selection ending at a line's start does not take that line.
            Some((a, b)) => (e.line_of(a), e.line_of(if b > a && b == e.line_start(e.line_of(b)) { b - 1 } else { b })),
            None => (e.line_of(e.cursor), e.line_of(e.cursor)),
        };
        let text_of = |l: usize| e.file.text.line(l).to_string().trim_end_matches(['\n', '\r']).to_string();
        let lines: Vec<String> = (first..=last).map(text_of).collect();
        let around = (first.checked_sub(1).map(text_of), (last + 1 < e.file.text.len_lines()).then(|| text_of(last + 1)));
        let Some(file) = self.repo_path(&path) else {
            self.message = Some("This file is outside the repository".into());
            return;
        };
        self.annotating = Some(Pending { file, first: first + 1, lines, around });
        self.palette = Some(Palette::new(Mode::Annotate, Vec::new(), String::new()));
    }

    /// Enter in the prompt: the annotation is saved where the agent reads it.
    pub(crate) fn annotate(&mut self, text: &str) {
        let Some(p) = self.annotating.take() else { return };
        let text = text.trim();
        if text.is_empty() {
            self.message = Some("Empty annotation: nothing saved".into());
            return;
        }
        if self.annotations.is_none() {
            self.annotations_load();
        }
        let Some(a) = self.annotations.as_ref().filter(|a| !a.dir.as_os_str().is_empty()) else { return };
        let (dir, label) = (a.dir.clone(), a.label.clone());
        self.message = Some(match comments::annotate(&dir, &label, &p.file, p.first, &p.lines, p.around, text) {
            Ok(id) => format!("Annotation #{id} saved: the agent reads it with codeos review comments"),
            Err(e) => format!("Annotation not saved: {e}"),
        });
        self.annotations_load();
    }

    /// "Agent: Remove Annotations on Line": the ones shown on the cursor's line go.
    pub(crate) fn annotations_remove_here(&mut self) {
        let Some(line) = self.current().map(|e| e.line_of(e.cursor)) else { return };
        let ids: Vec<u32> = self.annotations_shown(self.active).iter().filter(|s| s.line == line).map(|s| s.id).collect();
        let Some(a) = self.annotations.as_ref().filter(|_| !ids.is_empty()) else {
            self.message = Some("No annotation on this line".into());
            return;
        };
        let (dir, label) = (a.dir.clone(), a.label.clone());
        self.message = Some(match comments::remove(&dir, &label, |c| ids.contains(&c.id)) {
            Ok(n) => format!("Removed {n} annotation{}", if n == 1 { "" } else { "s" }),
            Err(e) => format!("Not removed: {e}"),
        });
        self.annotations_load();
    }
}

#[cfg(test)]
mod tests {
    use crate::comments;
    use crate::gitview::tests::{app_in, keys, repo};

    fn screen(a: &mut crate::app::App) -> String {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 20)).unwrap();
        term.draw(|f| crate::ui::draw(f, a)).unwrap();
        let buf = term.backend().buffer();
        (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n").collect()
    }

    #[test]
    fn space_n_annotates_selected_lines_and_shows_the_agents_reply() {
        let dir = repo();
        let mut a = app_in(&dir, "a.txt");
        // Lines 2 and 3 selected in Visual Line mode, then Space N and the annotation.
        keys(&mut a, "jVj N");
        keys(&mut a, "make these upper case<cr>");
        let store = comments::dir_of(&dir).unwrap();
        let saved = comments::load(&store, "main");
        assert_eq!(saved.len(), 1);
        assert_eq!((saved[0].place(), saved[0].hunk.clone()), ("a.txt:2-3".to_string(), vec!["TWO".to_string(), "three".into()]));
        // The agent reads it the way it reads review comments.
        let (listed, _) = comments::list(&dir, None, false).unwrap();
        assert!(listed.starts_with("#1 a.txt:2-3 (open)\n  make these upper case\n  on these lines:\n    TWO\n    three\n"), "{listed}");
        let s = screen(&mut a);
        assert!(s.contains("TWO  ◆ #1 make these upper case (2 lines)"), "{s}");
        assert!(s.contains("three  ┊"), "{s}");
        // Its reply, as the watcher reads it again.
        comments::done(&dir, None, 1, Some("THREE now")).unwrap();
        a.annotations_load();
        let s = screen(&mut a);
        assert!(s.contains("TWO  ✓ #1 make these upper case (2 lines) → THREE now"), "{s}");
        // Removed from its line.
        keys(&mut a, "gg");
        keys(&mut a, "j");
        a.run(crate::keymap::Action::RemoveAnnotations);
        assert!(comments::load(&store, "main").is_empty());
        assert!(!screen(&mut a).contains("#1"));
        std::fs::remove_dir_all(dir).ok();
    }
}
