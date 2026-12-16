//! Mermaid diagrams drawn as text: the first word of the diagram picks the kind.

pub mod architecture;
pub mod c4;
pub mod class;
pub mod er;
pub mod flowchart;
pub mod sequence;
pub mod state;

use ratatui::style::{Modifier, Style};
use ratatui::text::Line;

use crate::theme::theme;

/// The first words of the diagrams `render` draws.
const KINDS: [&str; 15] = [
    "sequenceDiagram",
    "flowchart",
    "graph",
    "classDiagram",
    "classDiagram-v2",
    "stateDiagram",
    "stateDiagram-v2",
    "erDiagram",
    "C4Context",
    "C4Container",
    "C4Component",
    "C4Dynamic",
    "C4Deployment",
    "architecture-beta",
    "architecture",
];

/// Whether `src` is one diagram `render` draws: its first word, after front matter and `%%`
/// lines, names one.
pub fn is_diagram(src: &str) -> bool {
    let (_, body) = clean(src);
    body.split_whitespace().next().is_some_and(|kind| KINDS.contains(&kind))
}

/// A diagram, `width` columns wide when it can be: a diagram that needs more keeps its size
/// and the preview scrolls sideways. An error says what could not be read.
pub fn render(src: &str, width: usize) -> Result<Vec<Line<'static>>, String> {
    let (title, body) = clean(src);
    let kind = body.split_whitespace().next().unwrap_or("");
    let mut lines = match kind {
        "sequenceDiagram" => sequence::render(&body, width)?,
        "flowchart" | "graph" => flowchart::render(&body, width)?,
        "classDiagram" | "classDiagram-v2" => class::render(&body, width)?,
        "stateDiagram" | "stateDiagram-v2" => state::render(&body, width)?,
        "erDiagram" => er::render(&body, width)?,
        "C4Context" | "C4Container" | "C4Component" | "C4Dynamic" | "C4Deployment" => c4::render(&body, width)?,
        "architecture-beta" | "architecture" => architecture::render(&body, width)?,
        "" => return Err("empty diagram".into()),
        other => return Err(format!("{other} diagrams are not drawn")),
    };
    if let Some(title) = title {
        lines.insert(0, Line::styled(title, Style::default().fg(theme().strong).add_modifier(Modifier::BOLD)));
    }
    Ok(lines)
}

/// The diagram without its front matter, %%{init}%% directives and %% comments, and the
/// title its front matter gives.
pub fn clean(src: &str) -> (Option<String>, String) {
    let mut lines: Vec<&str> = src.lines().collect();
    let mut title = None;
    if lines.first().is_some_and(|l| l.trim() == "---")
        && let Some(end) = lines.iter().skip(1).position(|l| l.trim() == "---")
    {
        for l in &lines[1..=end] {
            if let Some(t) = l.trim().strip_prefix("title:") {
                title = Some(t.trim().trim_matches('"').to_string());
            }
        }
        lines.drain(..=end + 1);
    }
    let body: Vec<&str> = lines.into_iter().filter(|l| !l.trim_start().starts_with("%%")).collect();
    (title, body.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_matter_and_comments_are_taken_out() {
        let (title, body) = clean("---\ntitle: Orders\n---\n%%{init: {}}%%\nflowchart LR\n  %% a note\n  A --> B");
        assert_eq!(title.as_deref(), Some("Orders"));
        assert_eq!(body, "flowchart LR\n  A --> B");
    }

    #[test]
    fn every_kind_is_drawn_and_only_those_are_diagrams() {
        for kind in KINDS {
            let err = render(kind, 80).err().unwrap_or_default();
            assert!(!err.contains("are not drawn"), "{kind}: {err}");
            assert!(is_diagram(&format!("%% note\n{kind}")), "{kind}");
        }
        assert!(!is_diagram("# Title\n\nflowchart words"));
        assert!(!is_diagram("pie title Pets"));
    }
}
