//! Mermaid entity relationship diagrams: entities as boxes with their attributes in columns,
//! relationships as lines with the cardinality of each end written beside it.

use std::collections::HashMap;
use std::sync::LazyLock;

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use regex::Regex;

use crate::preview::canvas::{Stroke, width as text_width};
use crate::preview::dim;
use crate::preview::graph::{self, Dir, Edge, Graph, Node};
use crate::theme::theme;

struct Attribute {
    kind: String,
    name: String,
    keys: Vec<String>,
    comment: Option<String>,
}

#[derive(Default)]
struct Entity {
    label: String,
    attrs: Vec<Attribute>,
}

struct Relationship {
    from: usize,
    to: usize,
    from_card: &'static str,
    to_card: &'static str,
    identifying: bool,
    label: String,
}

#[derive(Default)]
struct Model {
    dir: Dir,
    entities: Vec<Entity>,
    ids: HashMap<String, usize>,
    relationships: Vec<Relationship>,
}

impl Model {
    /// The entity `raw` (a name, a quoted name, or `id[Alias]`), added the first time.
    fn touch(&mut self, raw: &str) -> usize {
        let raw = raw.trim();
        let (id, alias) = match raw.find('[').filter(|_| raw.ends_with(']') && !raw.starts_with('"')) {
            Some(i) => (raw[..i].trim(), Some(unquote(&raw[i + 1..raw.len() - 1]))),
            None => (raw, None),
        };
        let id = unquote(id);
        let k = match self.ids.get(&id) {
            Some(&k) => k,
            None => {
                self.entities.push(Entity { label: id.clone(), ..Entity::default() });
                self.ids.insert(id, self.entities.len() - 1);
                self.entities.len() - 1
            }
        };
        if let Some(a) = alias.filter(|a| !a.is_empty()) {
            self.entities[k].label = a;
        }
        k
    }
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    s.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(s).to_string()
}

const ENTITY: &str = r#"(?:"[^"]+"|[\w\-]+(?:\[[^\]]*\])?)"#;
const WORDS: &str = r"only one|zero or one|one or zero|zero or more|zero or many|one or more|one or many|many\(0\)|many\(1\)|0\+|1\+|1";

static RELATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"^({ENTITY})\s*(\|o|\|\||\}}o|\}}\||o\||o\{{|\|\{{)(--|\.\.)(\|o|\|\||o\}}|\|\}}|o\||o\{{|\|\{{|\}}o|\}}\|)\s*({ENTITY})\s*(?::\s*(.*))?$")).unwrap()
});
static RELATION_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"^({ENTITY})\s+({WORDS})\s+(to|optionally to)\s+({WORDS})\s+({ENTITY})\s*(?::\s*(.*))?$")).unwrap()
});
static BLOCK: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"^({ENTITY})\s*\{{\s*(\}})?\s*$")).unwrap());
static ALONE: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"^({ENTITY})$")).unwrap());
static ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^(\S+)\s+(\S+)((?:\s+(?:PK|FK|UK)(?:\s*,\s*(?:PK|FK|UK))*)?)\s*(?:"([^"]*)")?\s*$"#).unwrap()
});

/// A crow's foot end as a cardinality: `|o` or `o|` zero or one, `||` one, `}o` or `o{`
/// zero or more, `}|` or `|{` one or more.
fn cardinality(token: &str) -> &'static str {
    let many = token.contains(['{', '}']);
    let zero = token.contains('o');
    match (many, zero) {
        (true, true) => "0..*",
        (true, false) => "1..*",
        (false, true) => "0..1",
        (false, false) => "1",
    }
}

fn cardinality_words(words: &str) -> &'static str {
    match words {
        "zero or one" | "one or zero" => "0..1",
        "zero or more" | "zero or many" | "many(0)" | "0+" => "0..*",
        "one or more" | "one or many" | "many(1)" | "1+" => "1..*",
        _ => "1",
    }
}

fn attribute(s: &str) -> Option<Attribute> {
    let c = ATTRIBUTE.captures(s.trim())?;
    let keys = c[3].split([',', ' ']).filter(|k| !k.is_empty()).map(str::to_string).collect();
    Some(Attribute {
        kind: c[1].to_string(),
        name: c[2].to_string(),
        keys,
        comment: c.get(4).map(|x| x.as_str().to_string()),
    })
}

fn parse(src: &str) -> Result<Model, String> {
    let mut m = Model::default();
    let mut current: Option<usize> = None;
    for line in src.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Some(k) = current {
            let (body, closes) = match t.strip_suffix('}') {
                Some(b) => (b, true),
                None => (t, false),
            };
            if let Some(a) = attribute(body) {
                m.entities[k].attrs.push(a);
            }
            if closes {
                current = None;
            }
            continue;
        }
        let first = t.split_whitespace().next().unwrap_or("");
        match first {
            "erDiagram" => continue,
            "direction" => {
                if let Some(d) = t.split_whitespace().nth(1).and_then(Dir::parse) {
                    m.dir = d;
                }
                continue;
            }
            "classDef" | "class" | "style" | "accTitle" | "accDescr" | "title" => continue,
            _ => {}
        }
        if let Some(c) = RELATION.captures(t) {
            let (a, b) = (m.touch(&c[1]), m.touch(&c[5]));
            m.relationships.push(Relationship {
                from: a,
                to: b,
                from_card: cardinality(&c[2]),
                to_card: cardinality(&c[4]),
                identifying: &c[3] == "--",
                label: c.get(6).map(|x| unquote(x.as_str())).unwrap_or_default(),
            });
            continue;
        }
        if let Some(c) = RELATION_WORDS.captures(t) {
            let (a, b) = (m.touch(&c[1]), m.touch(&c[5]));
            m.relationships.push(Relationship {
                from: a,
                to: b,
                from_card: cardinality_words(&c[2]),
                to_card: cardinality_words(&c[4]),
                identifying: &c[3] == "to",
                label: c.get(6).map(|x| unquote(x.as_str())).unwrap_or_default(),
            });
            continue;
        }
        if let Some(c) = BLOCK.captures(t) {
            let k = m.touch(&c[1]);
            if c.get(2).is_none() {
                current = Some(k);
            }
            continue;
        }
        if let Some(c) = ALONE.captures(t) {
            m.touch(&c[1]);
        }
    }
    if m.entities.is_empty() {
        return Err("no entities".into());
    }
    Ok(m)
}

/// An entity's box: its name bold and centered, a rule, then one row per attribute with
/// type, name, keys and comment in columns.
fn entity_node(e: &Entity) -> Node {
    let keys: Vec<String> = e.attrs.iter().map(|a| a.keys.join(",")).collect();
    let comments: Vec<String> = e.attrs.iter().map(|a| a.comment.as_ref().map(|c| format!("\"{c}\"")).unwrap_or_default()).collect();
    let col = |f: &dyn Fn(usize) -> usize| (0..e.attrs.len()).map(f).max().unwrap_or(0);
    let widths = [
        col(&|i| text_width(&e.attrs[i].kind)),
        col(&|i| text_width(&e.attrs[i].name)),
        col(&|i| text_width(&keys[i])),
        col(&|i| text_width(&comments[i])),
    ];
    let accent = Style::default().fg(theme().accent).add_modifier(Modifier::BOLD);
    let mut rows: Vec<Vec<Span<'static>>> = Vec::new();
    for (i, a) in e.attrs.iter().enumerate() {
        let cells = [
            (a.kind.clone(), Style::default()),
            (a.name.clone(), Style::default()),
            (keys[i].clone(), accent),
            (comments[i].clone(), dim()),
        ];
        // Columns no row uses are left out, and a row ends at its last filled cell.
        let last = cells.iter().rposition(|(t, _)| !t.is_empty()).unwrap_or(0);
        let mut row = Vec::new();
        let mut pad = 0;
        for (k, (text, style)) in cells.into_iter().enumerate() {
            if widths[k] == 0 || k > last {
                continue;
            }
            if pad > 0 {
                row.push(Span::raw(" ".repeat(pad)));
            }
            pad = widths[k] - text_width(&text) + 2;
            row.push(Span::styled(text, style));
        }
        rows.push(row);
    }
    let name = Span::styled(e.label.clone(), Style::default().fg(theme().strong).add_modifier(Modifier::BOLD));
    let inner = rows.iter().map(|r| r.iter().map(|s| text_width(&s.content)).sum()).max().unwrap_or(0).max(text_width(&name.content));
    let mut lines = vec![vec![Span::raw(" ".repeat((inner - text_width(&name.content)) / 2)), name]];
    let rules = if rows.is_empty() { Vec::new() } else { vec![0] };
    lines.extend(rows);
    Node { lines, rules, left: true, ..Node::default() }
}

pub fn render(src: &str, _width: usize) -> Result<Vec<Line<'static>>, String> {
    let m = parse(src)?;
    let mut g = Graph { dir: m.dir, label_style: dim(), ..Graph::default() };
    g.nodes = m.entities.iter().map(entity_node).collect();
    g.edges = m
        .relationships
        .iter()
        .map(|r| Edge {
            from: r.from,
            to: r.to,
            label: r.label.clone(),
            stroke: if r.identifying { Stroke::Light } else { Stroke::Dashed },
            from_label: r.from_card.to_string(),
            to_label: r.to_card.to_string(),
            ..Edge::default()
        })
        .collect();
    join_end_labels(&mut g);
    Ok(graph::draw(&g))
}

/// Going across, the graph writes an end label at the upper end of the layout one row above
/// the line, where it runs into the edge label or the end label of an edge leaving the same
/// row, and the one at the lower end in the same place as the edge label. So both end labels
/// join the edge label, in the order they are drawn from left to right.
fn join_end_labels(g: &mut Graph) {
    let left_is_from = match g.dir {
        Dir::Right => true,
        Dir::Left => false,
        _ => return,
    };
    for e in g.edges.iter_mut() {
        let (first, last) = if left_is_from { (&mut e.from_label, &mut e.to_label) } else { (&mut e.to_label, &mut e.from_label) };
        let parts = [std::mem::take(first), e.label.clone(), std::mem::take(last)];
        e.label = parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POSTS: &str = r#"erDiagram
  POST {
    int id PK
    string status "pending, published or rejected"
  }
  COMMENT {
    int id PK "1, 2, 3 across all posts"
    int post_id FK
    string author "1 to 40 characters"
    string body "1 to 280 characters"
    time created_at
  }
  POST ||--o{ COMMENT : has"#;

    fn plain(src: &str) -> Vec<String> {
        render(src, 100).unwrap().iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn posts_and_comments() {
        let out = plain(POSTS);
        let text = out.join("\n");
        assert!(text.contains("│ 1\n") && text.contains("│ has\n") && text.contains("│ 0..*\n"), "{text}");
        assert!(out.iter().any(|l| l.contains("│ int     id          PK  \"1, 2, 3 across all posts\" │")), "{text}");
        assert!(out.iter().any(|l| l.contains("│ time    created_at")), "{text}");
        assert!(out.iter().any(|l| l.contains("│ int     id      PK")), "{text}");
        assert!(out.iter().any(|l| l.contains("│ string  status      \"pending, published or rejected\" │")), "{text}");
        assert!(text.contains("0..*") && text.contains("has"), "{text}");
        let post = out.iter().position(|l| l.contains("POST")).unwrap();
        let comment = out.iter().position(|l| l.contains("COMMENT")).unwrap();
        assert!(post < comment, "{text}");
        assert!(!text.contains('▼') && !text.contains('▶'), "{text}");
    }

    #[test]
    fn every_cardinality_reads_as_a_range() {
        let m = parse("erDiagram\n  A |o--|| B : x\n  C }o..|{ D : y\n  E }|--o| F\n  G one or more to zero or one H : z").unwrap();
        let r = &m.relationships;
        assert_eq!((r[0].from_card, r[0].to_card, r[0].identifying), ("0..1", "1", true));
        assert_eq!((r[1].from_card, r[1].to_card, r[1].identifying), ("0..*", "1..*", false));
        assert_eq!((r[2].from_card, r[2].to_card, r[2].label.as_str()), ("1..*", "0..1", ""));
        assert_eq!((r[3].from_card, r[3].to_card, r[3].label.as_str()), ("1..*", "0..1", "z"));
    }

    #[test]
    fn aliases_and_quoted_names() {
        let m = parse("erDiagram\n  p[Person] {\n    string name\n  }\n  \"Line Item\" {\n    int qty\n  }\n  p ||--o{ \"Line Item\" : \"buys\"").unwrap();
        assert_eq!(m.entities.len(), 2);
        assert_eq!(m.entities[0].label, "Person");
        assert_eq!(m.entities[1].label, "Line Item");
        assert_eq!(m.relationships[0].label, "buys");
        let a = attribute("int a PK, FK \"note\"").unwrap();
        assert_eq!((a.keys.join(","), a.comment.as_deref()), ("PK,FK".into(), Some("note")));
    }

    #[test]
    fn going_across_the_end_labels_join_the_edge_label() {
        let out = plain("erDiagram\n  direction LR\n  CUSTOMER ||--o{ ORDER : places").join("\n");
        assert!(out.contains("1 places 0..*"), "{out}");
        let out = plain("erDiagram\n  direction RL\n  CUSTOMER ||--o{ ORDER : places").join("\n");
        assert!(out.contains("0..* places 1"), "{out}");
    }

    #[test]
    fn a_dotted_relationship_is_dashed() {
        let out = plain("erDiagram\n  A ||..o{ B : maybe").join("\n");
        assert!(out.contains('┆') && out.contains("maybe"), "{out}");
    }
}
