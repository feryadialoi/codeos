//! Mermaid class diagrams: classes as boxes with a name, attributes and methods, and the
//! relations between them as lines with UML ends (triangle, diamond, arrow).

use std::collections::HashMap;
use std::sync::LazyLock;

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use regex::Regex;

use crate::preview::canvas::{Stroke, width as text_width};
use crate::preview::dim;
use crate::preview::graph::{self, Border, Cluster, Dir, Edge, Graph, Head, Node};
use crate::theme::theme;

#[derive(Default)]
struct Class {
    name: String,
    annotation: Option<String>,
    attrs: Vec<String>,
    methods: Vec<String>,
    space: Option<usize>,
}

struct Relation {
    from: usize,
    to: usize,
    tail: Head,
    head: Head,
    dashed: bool,
    label: String,
    from_label: String,
    to_label: String,
}

#[derive(Default)]
struct Model {
    dir: Dir,
    classes: Vec<Class>,
    ids: HashMap<String, usize>,
    spaces: Vec<(String, Option<usize>)>,
    relations: Vec<Relation>,
    notes: Vec<(String, Option<usize>)>,
}

impl Model {
    /// The class named `raw` (generics after `~`), added the first time it is seen.
    fn touch(&mut self, raw: &str, space: Option<usize>) -> usize {
        let raw = raw.trim();
        let raw = raw.split(":::").next().unwrap_or(raw).trim();
        let (id, generic) = match raw.find('~') {
            Some(i) => (&raw[..i], Some(raw[i + 1..].trim_end_matches('~'))),
            None => (raw, None),
        };
        let k = match self.ids.get(id) {
            Some(&k) => k,
            None => {
                self.classes.push(Class { name: id.to_string(), space, ..Class::default() });
                self.ids.insert(id.to_string(), self.classes.len() - 1);
                self.classes.len() - 1
            }
        };
        if self.classes[k].space.is_none() {
            self.classes[k].space = space;
        }
        if let Some(g) = generic.filter(|g| !g.is_empty()) {
            self.classes[k].name = format!("{id}<{}>", generics(g));
        }
        k
    }

    fn member(&mut self, k: usize, raw: &str) {
        let t = raw.trim();
        if t.is_empty() {
            return;
        }
        if let Some(a) = t.strip_prefix("<<").and_then(|a| a.strip_suffix(">>")) {
            self.classes[k].annotation = Some(a.trim().to_string());
        } else if t.contains('(') {
            self.classes[k].methods.push(t.to_string());
        } else {
            self.classes[k].attrs.push(t.to_string());
        }
    }
}

const NAME: &str = r"[\w.\-]+(?:~[^~\s]*(?:~[^~\s]*~)?[^~\s]*~)?";

static RELATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r#"^({NAME})\s*(?:"([^"]*)"\s*)?(<\||\*|o|<|\(\))?(--|\.\.)(\|>|\*|o\s|>|\(\))?\s*(?:"([^"]*)"\s*)?({NAME})\s*(?::\s*(.*))?$"#
    ))
    .unwrap()
});
static MEMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"^({NAME})\s*:\s*(.*)$")).unwrap());
static CLASS: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"^class\s+({NAME})(.*)$")).unwrap());
static NAMESPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^namespace\s+([\w.\-]+)\s*\{?\s*$").unwrap());
static NOTE_FOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r#"^note\s+for\s+({NAME})\s+"(.*)"\s*$"#)).unwrap());
static NOTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^note\s+"(.*)"\s*$"#).unwrap());
static ANNOTATION: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"^<<(.+)>>\s*({NAME})\s*$")).unwrap());
static LABEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\[\s*"?([^"\]]*)"?\s*\]"#).unwrap());

fn marker(s: Option<&str>) -> Head {
    match s.map(str::trim) {
        Some("<|" | "|>") => Head::Open,
        Some("*") => Head::Diamond,
        Some("o") => Head::Hollow,
        Some("<" | ">") => Head::Arrow,
        Some("()") => Head::Circle,
        _ => Head::None,
    }
}

/// `~` pairs as `<` and `>`: a `~` between two word characters opens, any other closes.
fn generics(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let word = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric() || *c == '_');
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c != '~' {
            out.push(c);
        } else if i > 0 && word(chars.get(i - 1)) && word(chars.get(i + 1)) {
            out.push('<');
        } else {
            out.push('>');
        }
    }
    out
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    s.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(s).to_string()
}

fn parse(src: &str) -> Result<Model, String> {
    let mut m = Model::default();
    let mut in_class: Option<usize> = None;
    let mut spaces: Vec<usize> = Vec::new();
    for line in src.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Some(k) = in_class {
            let (body, closes) = match t.strip_suffix('}') {
                Some(b) => (b, true),
                None => (t, false),
            };
            m.member(k, body);
            if closes {
                in_class = None;
            }
            continue;
        }
        let space = spaces.last().copied();
        let first = t.split_whitespace().next().unwrap_or("");
        match first {
            "classDiagram" | "classDiagram-v2" => continue,
            "direction" => {
                if let Some(d) = t.split_whitespace().nth(1).and_then(Dir::parse) {
                    m.dir = d;
                }
                continue;
            }
            "classDef" | "cssClass" | "style" | "click" | "callback" | "link" | "hide" | "show" | "accTitle" | "accDescr" | "title" => continue,
            "}" => {
                spaces.pop();
                continue;
            }
            _ => {}
        }
        if let Some(c) = NAMESPACE.captures(t) {
            m.spaces.push((c[1].to_string(), space));
            spaces.push(m.spaces.len() - 1);
            continue;
        }
        if let Some(c) = NOTE_FOR.captures(t) {
            let k = m.touch(&c[1], space);
            m.notes.push((c[2].to_string(), Some(k)));
            continue;
        }
        if let Some(c) = NOTE.captures(t) {
            m.notes.push((c[1].to_string(), None));
            continue;
        }
        if let Some(c) = CLASS.captures(t) {
            let k = m.touch(&c[1], space);
            let rest = c[2].trim();
            if let Some(l) = LABEL.captures(rest) {
                m.classes[k].name = l[1].trim().to_string();
            }
            if let Some(a) = rest.find("<<").and_then(|i| rest[i + 2..].find(">>").map(|j| rest[i + 2..i + 2 + j].trim().to_string())) {
                m.classes[k].annotation = Some(a);
            }
            if let Some(b) = rest.find('{') {
                let body = rest[b + 1..].trim();
                match body.strip_suffix('}') {
                    Some(inner) => inner.split(';').for_each(|p| m.member(k, p)),
                    None => {
                        m.member(k, body);
                        in_class = Some(k);
                    }
                }
            }
            continue;
        }
        if let Some(c) = ANNOTATION.captures(t) {
            let k = m.touch(&c[2], space);
            m.classes[k].annotation = Some(c[1].trim().to_string());
            continue;
        }
        if let Some(c) = RELATION.captures(t) {
            let a = m.touch(&c[1], space);
            let b = m.touch(&c[7], space);
            let (left, right) = (marker(c.get(3).map(|x| x.as_str())), marker(c.get(5).map(|x| x.as_str())));
            let label = c.get(8).map(|x| generics(&unquote(x.as_str()))).unwrap_or_default();
            let card = |i: usize| c.get(i).map(|x| x.as_str().trim().to_string()).unwrap_or_default();
            let dashed = &c[4] == "..";
            // The side that owns a triangle or a diamond goes first, so it sits above.
            let owner = |h: Head| matches!(h, Head::Open | Head::Diamond | Head::Hollow);
            let r = if left == Head::None && owner(right) {
                Relation { from: b, to: a, tail: right, head: left, dashed, label, from_label: card(6), to_label: card(2) }
            } else {
                Relation { from: a, to: b, tail: left, head: right, dashed, label, from_label: card(2), to_label: card(6) }
            };
            m.relations.push(r);
            continue;
        }
        if let Some(c) = MEMBER.captures(t) {
            let k = m.touch(&c[1], space);
            m.member(k, &c[2]);
            continue;
        }
    }
    if m.classes.is_empty() && m.notes.is_empty() {
        return Err("no classes".into());
    }
    Ok(m)
}

/// A member as shown: generics as `<>`, a method's return type after ` : `, and the
/// classifier (`$` static, `*` abstract) taken off and turned into its style.
fn member(raw: &str, method: bool) -> Span<'static> {
    let mut t = generics(raw.trim());
    let mut classifier = None;
    if method && let Some(close) = t.rfind(')') {
        let mut after = t[close + 1..].trim().to_string();
        if after.starts_with(['$', '*']) {
            classifier = after.chars().next();
            after.remove(0);
        }
        let after = after.trim().trim_start_matches(':').trim().to_string();
        t.truncate(close + 1);
        if !after.is_empty() {
            t = format!("{t} : {after}");
        }
    } else if t.ends_with(['$', '*']) {
        classifier = t.pop();
    }
    let style = match classifier {
        Some('$') => Style::default().add_modifier(Modifier::UNDERLINED),
        Some('*') => Style::default().add_modifier(Modifier::ITALIC),
        _ => Style::default(),
    };
    Span::styled(t.trim().to_string(), style)
}

/// A row centered in `inner` columns by spaces in front (the box draws its rows from the left).
fn centered(spans: Vec<Span<'static>>, inner: usize) -> Vec<Span<'static>> {
    let w: usize = spans.iter().map(|s| text_width(&s.content)).sum();
    let mut out = vec![Span::raw(" ".repeat(inner.saturating_sub(w) / 2))];
    out.extend(spans);
    out
}

fn class_node(c: &Class) -> Node {
    let attrs: Vec<Span<'static>> = c.attrs.iter().map(|a| member(a, false)).collect();
    let methods: Vec<Span<'static>> = c.methods.iter().map(|a| member(a, true)).collect();
    let annotation = c.annotation.as_ref().map(|a| Span::styled(format!("«{a}»"), dim().add_modifier(Modifier::ITALIC)));
    let name = Span::styled(c.name.clone(), Style::default().fg(theme().strong).add_modifier(Modifier::BOLD));
    let inner = attrs
        .iter()
        .chain(&methods)
        .chain(annotation.iter())
        .chain([&name])
        .map(|s| text_width(&s.content))
        .max()
        .unwrap_or(0);
    let mut lines = Vec::new();
    let mut rules = Vec::new();
    if let Some(a) = annotation {
        lines.push(centered(vec![a], inner));
    }
    lines.push(centered(vec![name], inner));
    if !attrs.is_empty() || !methods.is_empty() {
        rules.push(lines.len() - 1);
    }
    for a in attrs.iter() {
        lines.push(vec![a.clone()]);
    }
    if !attrs.is_empty() && !methods.is_empty() {
        rules.push(lines.len() - 1);
    }
    for m in methods {
        lines.push(vec![m]);
    }
    Node { lines, rules, left: true, ..Node::default() }
}

pub fn render(src: &str, _width: usize) -> Result<Vec<Line<'static>>, String> {
    let m = parse(src)?;
    let mut g = Graph { dir: m.dir, label_style: dim(), ..Graph::default() };
    g.clusters = m.spaces.iter().map(|(title, parent)| Cluster { title: title.clone(), parent: *parent, ..Cluster::default() }).collect();
    for c in &m.classes {
        let mut n = class_node(c);
        n.cluster = c.space;
        g.nodes.push(n);
    }
    for r in &m.relations {
        g.edges.push(Edge {
            from: r.from,
            to: r.to,
            label: r.label.clone(),
            stroke: if r.dashed { Stroke::Dashed } else { Stroke::Light },
            head: r.head,
            tail: r.tail,
            from_label: r.from_label.clone(),
            to_label: r.to_label.clone(),
        });
    }
    for (text, target) in &m.notes {
        let lines = text.replace("\\n", "\n").replace("<br>", "\n").replace("<br/>", "\n");
        let mut n = Node::text(&lines);
        n.border = Border::Dashed;
        n.left = true;
        n.style = dim();
        n.lines.iter_mut().flatten().for_each(|s| s.style = dim());
        if let Some(t) = target {
            n.cluster = m.classes[*t].space;
        }
        g.nodes.push(n);
        if let Some(t) = target {
            g.edges.push(Edge { from: g.nodes.len() - 1, to: *t, stroke: Stroke::Dashed, ..Edge::default() });
        }
    }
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

    fn plain(src: &str) -> Vec<String> {
        render(src, 100).unwrap().iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn a_class_has_its_name_attributes_and_methods() {
        let out = plain("classDiagram\n  class Duck {\n    +String beakColor\n    +swim()\n    +quack() bool\n  }");
        assert_eq!(
            out,
            [
                "┌───────────────────┐",
                "│       Duck        │",
                "├───────────────────┤",
                "│ +String beakColor │",
                "├───────────────────┤",
                "│ +swim()           │",
                "│ +quack() : bool   │",
                "└───────────────────┘",
            ]
        );
    }

    #[test]
    fn members_by_colon_generics_and_annotations() {
        let out = plain("classDiagram\n  <<interface>> Shape\n  Shape : +area() double\n  class Box~T~\n  Box : -List~List~T~~ items");
        let text = out.join("\n");
        assert!(text.contains("«interface»"), "{text}");
        assert!(text.contains("+area() : double"), "{text}");
        assert!(text.contains("Box<T>"), "{text}");
        assert!(text.contains("-List<List<T>> items"), "{text}");
    }

    #[test]
    fn static_and_abstract_are_styled_and_the_marks_dropped() {
        let static_ = member("+count$", false);
        assert_eq!(static_.content, "+count");
        assert!(static_.style.add_modifier.contains(Modifier::UNDERLINED));
        let abstract_ = member("+draw()* void", true);
        assert_eq!(abstract_.content, "+draw() : void");
        assert!(abstract_.style.add_modifier.contains(Modifier::ITALIC));
    }

    #[test]
    fn inheritance_puts_the_parent_above_with_a_triangle() {
        let out = plain("classDiagram\n  Dog --|> Animal");
        let text = out.join("\n");
        let animal = out.iter().position(|l| l.contains("Animal")).unwrap();
        let dog = out.iter().position(|l| l.contains("Dog")).unwrap();
        assert!(animal < dog, "{text}");
        assert!(text.contains('△'), "{text}");
    }

    #[test]
    fn relations_get_their_ends_strokes_and_labels() {
        let m = parse("classDiagram\n  A *-- B\n  C o-- D\n  E ..> F : uses\n  G ..|> H\n  I \"1\" --> \"*\" J\n  K -- L\n  M .. N").unwrap();
        let r = &m.relations;
        assert_eq!((r[0].tail, r[0].head, r[0].dashed), (Head::Diamond, Head::None, false));
        assert_eq!(r[1].tail, Head::Hollow);
        assert_eq!((r[2].head, r[2].dashed, r[2].label.as_str()), (Head::Arrow, true, "uses"));
        // Realization: H goes first, with the triangle at it.
        assert_eq!((m.classes[r[3].from].name.as_str(), r[3].tail, r[3].dashed), ("H", Head::Open, true));
        assert_eq!((r[4].from_label.as_str(), r[4].to_label.as_str(), r[4].head), ("1", "*", Head::Arrow));
        assert_eq!((r[5].head, r[5].tail, r[5].dashed), (Head::None, Head::None, false));
        assert!(r[6].dashed);
        let out = plain("classDiagram\n  I \"1\" --> \"*\" J : has").join("\n");
        assert!(out.contains('1') && out.contains('*') && out.contains("has") && out.contains('▼'), "{out}");
    }

    #[test]
    fn namespaces_frame_their_classes_and_notes_are_dashed() {
        let out = plain("classDiagram\n  namespace Shapes {\n    class Square\n    class Circle\n  }\n  note for Square \"four sides\"\n  note \"just a note\"").join("\n");
        assert!(out.contains("─ Shapes ─"), "{out}");
        assert!(out.contains("four sides") && out.contains("just a note") && out.contains('╌'), "{out}");
    }

    #[test]
    fn styling_lines_do_not_break_it() {
        let src = "classDiagram\n  class A:::warn\n  classDef warn fill:#f96\n  cssClass \"A\" warn\n  style A fill:#f9f\n  callback A \"cb\"\n  click A href \"https://x\"\n  link A \"https://x\"\n  A --> B";
        let out = plain(src).join("\n");
        assert!(out.contains("│ A │") && out.contains("│ B │"), "{out}");
    }

    #[test]
    fn empty_is_an_error() {
        assert!(render("classDiagram", 80).is_err());
    }
}
