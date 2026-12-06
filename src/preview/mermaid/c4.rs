//! C4 diagrams (Mermaid C4Context, C4Container, C4Component, C4Dynamic, C4Deployment, and
//! C4-PlantUML sources) drawn as cards in boxes, boundaries as frames around them.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::preview::canvas::{Stroke, width as text_width};
use crate::preview::dim;
use crate::preview::graph::{self, Border, Cluster, Dir, Edge, Graph, Head, Node};
use crate::theme::theme;

/// Columns a description wraps at.
const WRAP: usize = 30;
/// Columns a name or type line may take before it wraps.
const WIDEST: usize = 40;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Person,
    System,
    Container,
    Component,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Shape {
    Box,
    Db,
    Queue,
}

#[derive(Debug)]
struct Element {
    alias: String,
    label: String,
    techn: String,
    descr: String,
    kind: Kind,
    shape: Shape,
    ext: bool,
    parent: Option<usize>,
}

#[derive(Debug)]
struct Boundary {
    label: String,
    kind: String,
    node: bool,
    parent: Option<usize>,
}

#[derive(Debug)]
struct Rel {
    from: String,
    to: String,
    label: String,
    techn: String,
    both: bool,
    /// U, D, L, R, Back or empty.
    dir: String,
    index: Option<String>,
}

#[derive(Default, Debug)]
struct Model {
    title: String,
    dynamic: bool,
    right: bool,
    elements: Vec<Element>,
    boundaries: Vec<Boundary>,
    rels: Vec<Rel>,
}

/// The kind, shape and whether it is external, for an element macro.
fn element_macro(name: &str) -> Option<(Kind, Shape, bool)> {
    let (base, ext) = match name.strip_suffix("_Ext") {
        Some(b) => (b, true),
        None => (name, false),
    };
    if base == "Person" {
        return Some((Kind::Person, Shape::Box, ext));
    }
    for (prefix, kind) in [("System", Kind::System), ("Container", Kind::Container), ("Component", Kind::Component)] {
        let Some(rest) = base.strip_prefix(prefix) else { continue };
        let shape = match rest {
            "" => Shape::Box,
            "Db" => Shape::Db,
            "Queue" => Shape::Queue,
            _ => return None,
        };
        return Some((kind, shape, ext));
    }
    None
}

/// The default type of a boundary macro, and whether it is a deployment node.
fn boundary_macro(name: &str) -> Option<(&'static str, bool)> {
    Some(match name {
        "Boundary" => ("", false),
        "Enterprise_Boundary" => ("Enterprise", false),
        "System_Boundary" => ("System", false),
        "Container_Boundary" => ("Container", false),
        "Deployment_Node" | "Deployment_Node_L" | "Deployment_Node_R" | "Node" | "Node_L" | "Node_R" => ("", true),
        _ => return None,
    })
}

/// Rel, BiRel, RelIndex and their direction forms: (both ways, indexed, direction).
fn rel_macro(name: &str) -> Option<(bool, bool, String)> {
    let (both, rest) = match name.strip_prefix("Bi") {
        Some(r) => (true, r),
        None => (false, name),
    };
    let rest = rest.strip_prefix("Rel")?;
    let (indexed, rest) = match rest.strip_prefix("Index") {
        Some(r) => (true, r),
        None => (false, rest),
    };
    let dir = match rest {
        "" | "_Neighbor" => "",
        "_U" | "_Up" => "U",
        "_D" | "_Down" => "D",
        "_L" | "_Left" => "L",
        "_R" | "_Right" => "R",
        "_Back" => "Back",
        _ => return None,
    };
    Some((both, indexed, dir.to_string()))
}

/// A macro call on one line: its name, what is inside the parentheses, and whether a `{`
/// opens and a `}` closes after it.
fn call(line: &str) -> Option<(&str, &str, bool, bool)> {
    let open = line.find('(')?;
    let name = line[..open].trim();
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let mut quoted = false;
    let mut depth = 0;
    let mut close = None;
    for (i, c) in line[open..].char_indices() {
        match c {
            '"' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close?;
    let rest = line[close + 1..].trim();
    Some((name, &line[open + 1..close], rest.starts_with('{'), rest.contains('}')))
}

/// `a, "b, c", $key="v"` split into positional and named arguments. `\n` and `<br>` become
/// spaces, since a card wraps its own text.
fn args(s: &str) -> (Vec<String>, Vec<(String, String)>) {
    let mut pos = Vec::new();
    let mut named = Vec::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        let mut key = None;
        if chars[i] == '$' {
            let mut j = i + 1;
            while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            let k: String = chars[i + 1..j].iter().collect();
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if j < chars.len() && chars[j] == '=' {
                key = Some(k);
                i = j + 1;
                while i < chars.len() && chars[i].is_whitespace() {
                    i += 1;
                }
            }
        }
        let mut v = String::new();
        if i < chars.len() && chars[i] == '"' {
            i += 1;
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    v.push(if chars[i + 1] == 'n' { ' ' } else { chars[i + 1] });
                    i += 2;
                } else {
                    v.push(chars[i]);
                    i += 1;
                }
            }
            i += 1;
            while i < chars.len() && chars[i] != ',' {
                i += 1;
            }
        } else {
            while i < chars.len() && chars[i] != ',' {
                v.push(chars[i]);
                i += 1;
            }
            v = v.trim().to_string();
        }
        let v = v.replace("<br/>", " ").replace("<br>", " ").split_whitespace().collect::<Vec<_>>().join(" ");
        match key {
            Some(k) => named.push((k, v)),
            None => pos.push(v),
        }
        if i < chars.len() && chars[i] == ',' {
            i += 1;
        }
    }
    (pos, named)
}

fn parse(src: &str) -> Model {
    let mut m = Model::default();
    let mut stack: Vec<usize> = Vec::new();
    // A boundary whose `{` comes on the next line.
    let mut pending: Option<usize> = None;
    let mut rel_count = 0;
    for raw in src.lines() {
        let mut line = raw.trim();
        if line.is_empty() || ["'", "//", "%%", "!", "@", "skinparam", "hide ", "show "].iter().any(|p| line.starts_with(p)) {
            continue;
        }
        let head = line.split_whitespace().next().unwrap_or("");
        if matches!(head, "C4Context" | "C4Container" | "C4Component" | "C4Dynamic" | "C4Deployment") {
            m.dynamic = head == "C4Dynamic";
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("title ") || lower.starts_with("title:") {
            m.title = line[6..].trim_matches(|c: char| c == ' ' || c == ':' || c == '"').to_string();
            continue;
        }
        if line.starts_with("LAYOUT_LEFT_RIGHT") || line.starts_with("LAYOUT_LANDSCAPE") {
            m.right = true;
            continue;
        }
        if line.starts_with("LAYOUT_TOP_DOWN") {
            m.right = false;
            continue;
        }
        if line == "{" {
            if let Some(p) = pending.take() {
                stack.push(p);
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix('}') {
            stack.pop();
            line = rest.trim();
            if line.is_empty() {
                continue;
            }
        }
        pending = None;
        let Some((name, inside, open, close)) = call(line) else { continue };
        let (pos, named) = args(inside);
        let arg = |i: usize| pos.get(i).cloned().unwrap_or_default();
        let named_arg = |k: &str| named.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let parent = stack.last().copied();
        if let Some((kind, shape, ext)) = element_macro(name) {
            let alias = arg(0);
            if alias.is_empty() {
                continue;
            }
            let label = if arg(1).is_empty() { alias.clone() } else { arg(1) };
            let (mut techn, mut descr) = if matches!(kind, Kind::Person | Kind::System) { (String::new(), arg(2)) } else { (arg(2), arg(3)) };
            if let Some(t) = named_arg("techn") {
                techn = t;
            }
            if let Some(d) = named_arg("descr") {
                descr = d;
            }
            m.elements.retain(|e| e.alias != alias);
            m.elements.push(Element { alias, label, techn, descr, kind, shape, ext, parent });
        } else if let Some((default, node)) = boundary_macro(name) {
            let alias = arg(0);
            if alias.is_empty() {
                continue;
            }
            let label = if arg(1).is_empty() { alias } else { arg(1) };
            let kind = if !arg(2).is_empty() {
                arg(2)
            } else {
                named_arg("type").unwrap_or_else(|| default.to_string())
            };
            m.boundaries.push(Boundary { label, kind, node, parent });
            let b = m.boundaries.len() - 1;
            if open && !close {
                stack.push(b);
            } else if !open {
                pending = Some(b);
            }
        } else if let Some((both, indexed, dir)) = rel_macro(name) {
            let rest: Vec<String> = if indexed { pos.iter().skip(1).cloned().collect() } else { pos.clone() };
            if rest.len() < 2 || rest[0].is_empty() || rest[1].is_empty() {
                continue;
            }
            rel_count += 1;
            let index = if indexed {
                pos.first().cloned()
            } else if m.dynamic {
                Some(rel_count.to_string())
            } else {
                None
            };
            let techn = named_arg("techn").unwrap_or_else(|| rest.get(3).cloned().unwrap_or_default());
            m.rels.push(Rel { from: rest[0].clone(), to: rest[1].clone(), label: rest.get(2).cloned().unwrap_or_default(), techn, both, dir, index });
        }
    }
    m
}

/// Words wrapped to `room` columns; a word longer than that is cut.
fn wrap(text: &str, room: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let mut word = word.to_string();
        while text_width(&word) > room {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            let mut head = String::new();
            let mut rest = String::new();
            for ch in word.chars() {
                if rest.is_empty() && text_width(&head) + text_width(ch.encode_utf8(&mut [0; 4])) <= room {
                    head.push(ch);
                } else {
                    rest.push(ch);
                }
            }
            out.push(head);
            word = rest;
        }
        if cur.is_empty() {
            cur = word;
        } else if text_width(&cur) + 1 + text_width(&word) <= room {
            cur.push(' ');
            cur.push_str(&word);
        } else {
            out.push(std::mem::replace(&mut cur, word));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The line under the name: its kind, technology and a mark for its shape.
fn type_line(e: &Element) -> String {
    let name = match e.kind {
        Kind::Person => "Person",
        Kind::System => "Software System",
        Kind::Container => "Container",
        Kind::Component => "Component",
    };
    let ext = if e.ext { "External " } else { "" };
    let techn = if e.techn.is_empty() { String::new() } else { format!(": {}", e.techn) };
    let mark = match (e.kind, e.shape) {
        (Kind::Person, _) => "☺ ",
        (_, Shape::Db) => "⛁ ",
        (_, Shape::Queue) => "⇶ ",
        _ => "",
    };
    format!("{mark}[{ext}{name}{techn}]")
}

/// A card: the name bold and centered, the type dim and centered, then the description.
fn card(e: &Element) -> Node {
    // The name and the type line may make the card wider; the description then uses it.
    let kind = type_line(e);
    let room = WRAP.max(text_width(&kind).min(WIDEST)).max(text_width(&e.label).min(WIDEST));
    let name = wrap(&e.label, room);
    let kind = wrap(&kind, room);
    let descr = wrap(&e.descr, room);
    let inner = name.iter().chain(&kind).chain(&descr).map(|l| text_width(l)).max().unwrap_or(0);
    let centered = |text: &str, style: Style| {
        let pad = (inner - text_width(text)) / 2;
        vec![Span::raw(" ".repeat(pad)), Span::styled(text.to_string(), style)]
    };
    let mut lines: Vec<Vec<Span<'static>>> = Vec::new();
    let bold = Style::default().add_modifier(Modifier::BOLD);
    lines.extend(name.iter().map(|l| centered(l, bold)));
    lines.extend(kind.iter().map(|l| centered(l, dim())));
    if !descr.is_empty() {
        lines.push(Vec::new());
        lines.extend(descr.into_iter().map(|l| vec![Span::raw(l)]));
    }
    let border = match (e.ext, e.kind) {
        (true, _) => Border::Dashed,
        (false, Kind::Person) => Border::Round,
        _ => Border::Square,
    };
    let style = if e.ext { dim() } else { Style::default().fg(theme().accent) };
    Node { lines, border, style, left: true, cluster: e.parent, ..Node::default() }
}

/// A C4 diagram drawn as text.
pub fn render(src: &str, _width: usize) -> Result<Vec<Line<'static>>, String> {
    let m = parse(src);
    if m.elements.is_empty() {
        return Err("no C4 elements found (expected Person(...), System(...), Container(...))".into());
    }
    let dir = if m.right { Dir::Right } else { Dir::Down };
    let mut g = Graph { dir, ..Graph::default() };
    g.nodes = m.elements.iter().map(card).collect();
    g.clusters = m
        .boundaries
        .iter()
        .map(|b| Cluster {
            title: if b.kind.is_empty() { b.label.clone() } else { format!("{} [{}]", b.label, b.kind) },
            parent: b.parent,
            style: if b.node { Style::default() } else { dim() },
            stroke: if b.node { Stroke::Light } else { Stroke::Dashed },
        })
        .collect();
    let find = |alias: &str| m.elements.iter().position(|e| e.alias == alias);
    for r in &m.rels {
        let (Some(a), Some(b)) = (find(&r.from), find(&r.to)) else { continue };
        let mut label = r.label.clone();
        if !r.techn.is_empty() {
            label = if label.is_empty() { format!("[{}]", r.techn) } else { format!("{label} [{}]", r.techn) };
        }
        if let Some(i) = &r.index {
            label = if label.is_empty() { i.clone() } else { format!("{i}: {label}") };
        }
        // A target placed before the source along the layout is drawn as an edge the other
        // way, with the arrow kept at the target.
        let back = r.dir == "Back" || (dir == Dir::Down && r.dir == "U") || (dir == Dir::Right && r.dir == "L");
        let tail = if r.both { Head::Arrow } else { Head::None };
        let e = if back {
            Edge { from: b, to: a, label, head: tail, tail: Head::Arrow, ..Edge::default() }
        } else {
            Edge { from: a, to: b, label, head: Head::Arrow, tail, ..Edge::default() }
        };
        g.edges.push(e);
    }
    let mut lines = Vec::new();
    if !m.title.is_empty() {
        lines.push(Line::styled(m.title.clone(), Style::default().fg(theme().strong).add_modifier(Modifier::BOLD)));
    }
    lines.extend(graph::draw(&g));
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(src: &str) -> Vec<String> {
        render(src, 100).unwrap().iter().map(|l| l.to_string()).collect()
    }

    const CONTEXT: &str = "C4Context
  title Comments in context
  Person(reader, \"Reader\", \"Comments on posts in a browser\")
  System(app, \"Newsfeed\", \"Go web app, data in memory\")
  Rel(reader, app, \"adds and reads comments\", \"HTTP/JSON\")";

    #[test]
    fn a_context_draws_cards_and_the_relation() {
        let out = plain(CONTEXT);
        let text = out.join("\n");
        assert_eq!(out[0], "Comments in context");
        assert!(out[1].starts_with('╭'), "{text}");
        assert!(out.iter().any(|l| l.contains("│ ") && l.contains("Reader") && !l.contains("Comments")), "{text}");
        assert!(out.iter().any(|l| l.contains("☺ [Person]")), "{text}");
        assert!(out.iter().any(|l| l.contains("[Software System]")), "{text}");
        assert!(out.iter().any(|l| l.contains("│ Go web app, data in memory │")), "{text}");
        assert!(text.contains("adds and reads comments [HTTP/JSON]"), "{text}");
        assert!(text.contains('▼'), "{text}");
    }

    #[test]
    fn quoted_commas_and_named_args() {
        let (pos, named) = args(r#"a, "b, c", "d\ne", $tags="x", $link = "y""#);
        assert_eq!(pos, ["a", "b, c", "d e"]);
        assert_eq!(named, [("tags".to_string(), "x".to_string()), ("link".to_string(), "y".to_string())]);
    }

    #[test]
    fn boundaries_nest_and_title_with_type() {
        let src = "C4Container
  Person_Ext(u, \"User\")
  System_Boundary(s, \"Shop\") {
    Container(web, \"Web\", \"Go\", \"Serves pages\")
    ContainerDb(db, \"Store\", \"Postgres\")
  }
  Rel(u, web, \"Uses\")
  Rel(web, db, \"Reads\", \"SQL\")
  UpdateRelStyle(u, web, $textColor=\"red\")
  SHOW_LEGEND()";
        let out = plain(src);
        let text = out.join("\n");
        assert!(text.contains("Shop [System]"), "{text}");
        assert!(text.contains("[Container: Go]"), "{text}");
        assert!(text.contains("⛁ [Container: Postgres]"), "{text}");
        assert!(text.contains("[External Person]"), "{text}");
        assert!(text.contains('╌'), "{text}");
    }

    #[test]
    fn plantuml_with_brace_on_next_line_and_rel_r() {
        let src = "@startuml\n!include <C4/C4_Container>\nLAYOUT_LEFT_RIGHT()\nSystem_Boundary(b, \"B\")\n{\n  Container(a, \"A\", \"Rust\")\n}\nSystem_Ext(x, \"X\")\nRel_R(a, x, \"calls\")\n@enduml";
        let m = parse(src);
        assert!(m.right);
        assert_eq!(m.elements[0].parent, Some(0));
        assert_eq!(m.elements[1].parent, None);
        assert_eq!(m.rels[0].dir, "R");
        let out = plain(src);
        assert!(out.iter().any(|l| l.contains("▶")), "{out:#?}");
    }

    #[test]
    fn dynamic_numbers_relations() {
        let src = "C4Dynamic\n Container(a, \"A\")\n Container(b, \"B\")\n Container(c, \"C\")\n RelIndex(5, a, b, \"first\")\n Rel(b, c, \"then\")";
        let text = plain(src).join("\n");
        assert!(text.contains("5: first") && text.contains("2: then"), "{text}");
    }

    #[test]
    fn rel_up_keeps_the_arrow_at_the_target() {
        let src = "C4Context\n System(a, \"A\")\n System(b, \"B\")\n Rel_U(a, b, \"up\")";
        let out = plain(src);
        let b = out.iter().position(|l| l.contains(" B ")).unwrap();
        let a = out.iter().position(|l| l.contains(" A ")).unwrap();
        assert!(b < a, "{out:#?}");
        assert!(out.iter().any(|l| l.contains('▲')), "{out:#?}");
    }

    #[test]
    fn no_elements_is_an_error() {
        assert!(render("C4Context\n title Nothing", 80).is_err());
    }
}
