//! Colors drawn over the syntax colors: TODO comments (todo.rs). Worked out once per
//! revision of a file and kept on its editor.

use ratatui::style::{Color, Modifier, Style};

/// How a run of text is drawn over its syntax color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Patch {
    /// A TODO comment's keyword: its kind's color, bold.
    Keyword(Color),
    /// The rest of a TODO comment: its kind's color, dimmer.
    Tint(Color),
}

impl Patch {
    pub fn apply(self, style: Style) -> Style {
        match self {
            Patch::Keyword(c) => style.fg(c).add_modifier(Modifier::BOLD),
            Patch::Tint(c) => style.fg(c).add_modifier(Modifier::DIM),
        }
    }
}

/// A run of text, in bytes, and how it is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Deco {
    pub start: usize,
    pub end: usize,
    pub patch: Patch,
}

/// The decorations of an editor's text, for one revision.
#[derive(Default)]
pub struct Cache {
    key: Option<u64>,
    /// Sorted by start; they may nest (a TODO keyword inside its comment's tint).
    pub decos: Vec<Deco>,
}

impl Cache {
    /// The decorations that start in bytes `start..end` (a line), in order: a later one is
    /// drawn over an earlier one. None crosses a line break, so these are all of the line's.
    pub fn within(&self, start: usize, end: usize) -> &[Deco] {
        let a = self.decos.partition_point(|d| d.start < start);
        let b = self.decos.partition_point(|d| d.start < end);
        &self.decos[a..b.max(a)]
    }
}

/// Every decoration of `text`, from its syntax runs.
pub fn compute(text: &str, highlights: Option<&[crate::syntax::Span]>) -> Vec<Deco> {
    let mut out = Vec::new();
    if let Some(spans) = highlights {
        for t in crate::todo::find(text, spans) {
            let color = crate::todo::color(t.kind);
            out.push(Deco { start: t.keyword_end, end: t.end, patch: Patch::Tint(color) });
            out.push(Deco { start: t.start, end: t.keyword_end, patch: Patch::Keyword(color) });
        }
    }
    // Stable: at one start the one pushed later (a keyword) still draws over the other.
    out.sort_by_key(|d| d.start);
    out
}

impl crate::editor::Editor {
    /// Works the decorations out again when the text changed. Call after
    /// `file.update_highlights`.
    pub fn update_decorations(&mut self) {
        let revision = self.file.revision();
        if self.deco.key == Some(revision) {
            return;
        }
        let text = self.file.text.to_string();
        self.deco.decos = compute(&text, self.file.highlights());
        self.deco.key = Some(revision);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_todo_comment_has_its_keyword_and_a_tint() {
        let src = "fn a() {} // FIXME: later\n";
        let spans = crate::syntax::highlight(crate::syntax::Language::Rust, src.as_bytes()).unwrap();
        let decos = compute(src, Some(&spans));
        let at = src.find("FIXME").unwrap();
        assert_eq!(decos[0], Deco { start: at, end: at + 6, patch: Patch::Keyword(Color::Red) });
        assert_eq!(decos[1], Deco { start: at + 6, end: src.len() - 1, patch: Patch::Tint(Color::Red) });
        let cache = Cache { key: None, decos };
        assert_eq!(cache.within(0, 5).len(), 0);
        assert_eq!(cache.within(0, src.len()).len(), 2);
    }
}
