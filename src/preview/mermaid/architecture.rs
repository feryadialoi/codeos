//! Mermaid architecture-beta diagrams: services as boxes with an icon mark, groups as
//! frames, junctions as small points, and edges laid out along the sides they name.

use regex::Regex;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::preview::canvas::Stroke;
use crate::preview::dim;
use crate::preview::graph::{self, Border, Cluster, Dir, Edge, Graph, Head, Node};
use crate::theme::theme;

struct Service {
    id: String,
    icon: Option<String>,
    title: String,
    parent: Option<String>,
    junction: bool,
}

struct Group {
    id: String,
    icon: Option<String>,
    title: String,
    parent: Option<String>,
}

struct Link {
    from: String,
    from_side: char,
    to: String,
    to_side: char,
    start: bool,
    end: bool,
    label: String,
}

/// The mark for one of Mermaid's icons; other icon names get a plain square.
fn mark(icon: &str) -> &'static str {
    match icon {
        "database" | "db" => "⛁",
        "cloud" => "☁",
        "disk" | "storage" => "▤",
        "server" => "◫",
        "internet" | "web" | "globe" => "⊕",
        "queue" => "⇶",
        _ => "▣",
    }
}

/// A side as a step: (columns, rows).
fn step(side: char) -> (i32, i32) {
    match side {
        'L' => (-1, 0),
        'R' => (1, 0),
        'T' => (0, -1),
        _ => (0, 1),
    }
}

/// An architecture diagram drawn as text.
pub fn render(src: &str, _width: usize) -> Result<Vec<Line<'static>>, String> {
    let decl = Regex::new(r"^(group|service|junction)\s+([\w.-]+)\s*(?:\(([^)]*)\))?\s*(?:\[([^\]]*)\])?\s*(?:in\s+([\w.-]+))?\s*$").unwrap();
    let link = Regex::new(r"^([\w.-]+)(?:\{group\})?\s*:\s*([LRTB])\s*(<)?-(?:\[([^\]]*)\])?-(>)?\s*([LRTB])\s*:\s*([\w.-]+)(?:\{group\})?\s*$").unwrap();
    let mut services: Vec<Service> = Vec::new();
    let mut groups: Vec<Group> = Vec::new();
    let mut links: Vec<Link> = Vec::new();
    let mut title = String::new();
    for (n, raw) in src.lines().enumerate() {
        let line = raw.split("%%").next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with("architecture") || line.starts_with("acc") {
            continue;
        }
        if line.to_ascii_lowercase().starts_with("title") {
            title = line[5..].trim_matches(|c: char| c == ' ' || c == ':').to_string();
            continue;
        }
        let text = |c: Option<regex::Match>| c.map(|m| m.as_str().trim().to_string());
        if let Some(c) = decl.captures(line) {
            let (kind, id) = (&c[1], c[2].to_string());
            let label = text(c.get(4)).unwrap_or_else(|| if kind == "junction" { String::new() } else { id.clone() });
            let (icon, parent) = (text(c.get(3)), text(c.get(5)));
            if kind == "group" {
                groups.push(Group { id, icon, title: label, parent });
            } else {
                services.push(Service { id, icon, title: label, parent, junction: kind == "junction" });
            }
        } else if let Some(c) = link.captures(line) {
            links.push(Link {
                from: c[1].to_string(),
                from_side: c[2].chars().next().unwrap_or('R'),
                to: c[7].to_string(),
                to_side: c[6].chars().next().unwrap_or('L'),
                start: c.get(3).is_some(),
                end: c.get(5).is_some(),
                label: text(c.get(4)).unwrap_or_default(),
            });
        } else {
            return Err(format!("line {}: cannot read '{line}'", n + 1));
        }
    }
    if services.is_empty() {
        return Err("no services".into());
    }
    // Where each edge puts its target from its source, as the sides say: R to L is to the
    // right, B to T below.
    let offsets: Vec<(i32, i32)> = links
        .iter()
        .map(|l| {
            let (a, b) = (step(l.from_side), step(l.to_side));
            let o = ((a.0 - b.0).clamp(-1, 1), (a.1 - b.1).clamp(-1, 1));
            if o == (0, 0) { (0, 1) } else { o }
        })
        .collect();
    let across = offsets.iter().filter(|o| o.1 == 0).count();
    let down = offsets.iter().filter(|o| o.0 == 0).count();
    let dir = if across > down { Dir::Right } else { Dir::Down };
    let mut g = Graph { dir, ..Graph::default() };
    let group_at = |id: &Option<String>| id.as_ref().and_then(|p| groups.iter().position(|gr| &gr.id == p));
    g.clusters = groups
        .iter()
        .map(|gr| Cluster {
            title: match &gr.icon {
                Some(i) => format!("{} {}", mark(i), gr.title),
                None => gr.title.clone(),
            },
            parent: group_at(&gr.parent),
            style: dim(),
            stroke: Stroke::Dashed,
        })
        .collect();
    let accent = Style::default().fg(theme().accent);
    g.nodes = services
        .iter()
        .map(|s| {
            let cluster = group_at(&s.parent);
            if s.junction {
                return Node { lines: vec![vec![Span::styled("┼", accent)]], border: Border::None, cluster, ..Node::default() };
            }
            let mut line = Vec::new();
            if let Some(i) = &s.icon {
                line.push(Span::styled(format!("{} ", mark(i)), accent));
            }
            line.push(Span::styled(s.title.clone(), Style::default().add_modifier(Modifier::BOLD)));
            Node { lines: vec![line], border: Border::Round, style: accent, cluster, ..Node::default() }
        })
        .collect();
    let find = |id: &str| services.iter().position(|s| s.id == id);
    for (l, o) in links.iter().zip(&offsets) {
        let (Some(a), Some(b)) = (find(&l.from), find(&l.to)) else { continue };
        let head = |on: bool| if on { Head::Arrow } else { Head::None };
        // A target before its source along the layout is drawn the other way round. An edge
        // across the layout (T to B going right) goes from the upper or left end, so the
        // lower one lands in the next rank beside what follows.
        let back = if dir == Dir::Right { o.0 < 0 || (o.0 == 0 && o.1 < 0) } else { o.1 < 0 || (o.1 == 0 && o.0 < 0) };
        let e = if back {
            Edge { from: b, to: a, label: l.label.clone(), head: head(l.start), tail: head(l.end), ..Edge::default() }
        } else {
            Edge { from: a, to: b, label: l.label.clone(), head: head(l.end), tail: head(l.start), ..Edge::default() }
        };
        g.edges.push(e);
    }
    let mut lines = Vec::new();
    if !title.is_empty() {
        lines.push(Line::styled(title, Style::default().fg(theme().strong).add_modifier(Modifier::BOLD)));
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

    #[test]
    fn services_in_groups_go_right_when_edges_say_so() {
        let src = "architecture-beta
    group api(cloud)[API]
    service db(database)[Database] in api
    service server(server)[Server] in api
    service disk1(disk)[Storage] in api
    service web(internet)[Web]
    web:R --> L:server
    db:L -- R:server
    disk1:T -- B:server";
        let out = plain(src);
        let text = out.join("\n");
        assert!(text.contains("☁ API"), "{text}");
        assert!(text.contains("│ ⛁ Database │"), "{text}");
        assert!(text.contains("│ ◫ Server ├"), "{text}");
        assert!(text.contains("▤ Storage"), "{text}");
        // The column a name starts at, in characters.
        let col = |name: &str| out.iter().find_map(|l| l.find(name).map(|b| l[..b].chars().count())).unwrap();
        assert!(col("Web") < col("Server") && col("Server") < col("Database"), "web, server and db go left to right: {text}");
        assert!(col("Server") < col("Storage"), "storage under server goes to the next rank: {text}");
    }

    #[test]
    fn arrows_and_labels() {
        let src = "architecture-beta\n service a(internet)[Web]\n service b[Plain]\n a:B -[calls]-> T:b";
        let out = plain(src);
        let text = out.join("\n");
        assert!(text.contains("⊕ Web") && text.contains("│ Plain │") && text.contains("calls") && text.contains('▼'), "{text}");
    }

    #[test]
    fn a_left_arrow_points_back_at_the_source() {
        let src = "architecture-beta\n service a[A]\n service b[B]\n a:R <-- L:b";
        let out = plain(src);
        assert!(out.iter().any(|l| l.contains("◀")), "{out:#?}");
    }

    #[test]
    fn junctions_and_group_edges() {
        let src = "architecture-beta\n group g[G]\n service a[A] in g\n junction j in g\n service b[B]\n a{group}:R -- L:j\n j:R --> L:b{group}";
        let text = plain(src).join("\n");
        assert!(text.contains('┼') && text.contains("╭╌ G ╌"), "{text}");
    }

    #[test]
    fn unknown_lines_are_errors() {
        assert!(render("architecture-beta\n nonsense here", 80).is_err());
    }
}
