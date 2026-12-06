//! Mermaid state diagrams: states as round boxes, [*] as a start dot and an end dot in each
//! scope, composite states as clusters, fork, join and choice as small marks, and notes as
//! dashed boxes joined to their state, laid out by graph.rs.

use std::collections::HashMap;

use ratatui::text::{Line, Span};

use super::super::canvas::Stroke;
use super::super::graph::{self, Border, Cluster, Dir, Edge, Graph, Head, Node};
use super::flowchart::{label_lines, label_plain};

pub fn render(src: &str, _width: usize) -> Result<Vec<Line<'static>>, String> {
    let mut p = Parser::default();
    let mut lines = src.lines().map(str::trim).filter(|l| !l.is_empty());
    lines.next();
    let mut note: Option<(usize, bool, Vec<String>)> = None;
    for line in lines {
        if let Some((target, left, text)) = note.as_mut() {
            if line == "end note" {
                let (target, left, text) = (*target, *left, text.join("<br>"));
                p.note(target, left, &text);
                note = None;
            } else {
                text.push(line.to_string());
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("note ") {
            note = p.note_start(rest.trim());
            continue;
        }
        p.statement(line);
    }
    let g = p.finish();
    if g.nodes.is_empty() {
        return Err("no states".into());
    }
    Ok(graph::draw(&g))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    State,
    Start,
    End,
    Fork,
    Choice,
    Note,
}

struct State {
    id: String,
    name: Option<String>,
    descs: Vec<String>,
    kind: Kind,
    /// The composite state it is in.
    scope: Option<usize>,
}

struct Composite {
    id: String,
    title: String,
    parent: Option<usize>,
}

struct Transition {
    from: usize,
    to: usize,
    label: String,
    note: bool,
}

#[derive(Default)]
struct Parser {
    dir: Dir,
    states: Vec<State>,
    ids: HashMap<String, usize>,
    edges: Vec<Transition>,
    composites: Vec<Composite>,
    stack: Vec<usize>,
    /// Notes: the note's state, the state it is about, and whether it is on the left.
    notes: Vec<(usize, usize, bool)>,
}

impl Parser {
    fn scope(&self) -> Option<usize> {
        self.stack.last().copied()
    }

    fn statement(&mut self, line: &str) {
        let first = line.split_whitespace().next().unwrap_or("");
        match first {
            "}" => {
                self.stack.pop();
                return;
            }
            "--" => return,
            "direction" => {
                if self.stack.is_empty()
                    && let Some(d) = line.split_whitespace().nth(1).and_then(Dir::parse)
                {
                    self.dir = d;
                }
                return;
            }
            "classDef" | "class" | "style" | "scale" | "hide" | "accTitle" | "accDescr" | "accTitle:" | "accDescr:" => return,
            "state" => return self.state(line["state".len()..].trim()),
            _ => {}
        }
        if line.starts_with("accTitle") || line.starts_with("accDescr") {
            return;
        }
        if let Some((left, rest)) = line.split_once("-->") {
            let (right, label) = match rest.split_once(':') {
                Some((r, l)) => (r, l),
                None => (rest, ""),
            };
            let from = self.reference(left.trim(), true);
            let to = self.reference(right.trim(), false);
            self.edges.push(Transition { from, to, label: label_plain(label.trim()), note: false });
            return;
        }
        if let Some((id, desc)) = line.split_once(':') {
            let k = self.reference(id.trim(), false);
            self.states[k].descs.push(desc.trim().to_string());
            return;
        }
        self.reference(line, false);
    }

    /// `S`, `"long name" as S`, `S <<fork>>`, `S : text`, each maybe ending in `{`.
    fn state(&mut self, rest: &str) {
        let (rest, opens) = match rest.strip_suffix('{') {
            Some(r) => (r.trim(), true),
            None => (rest, false),
        };
        let (id, name) = if let Some(q) = rest.strip_prefix('"')
            && let Some((name, after)) = q.split_once('"')
        {
            (after.trim().trim_start_matches("as").trim().to_string(), Some(name.to_string()))
        } else if let Some((id, name)) = rest.split_once(" as ") {
            (id.trim().to_string(), Some(name.trim().trim_matches('"').to_string()))
        } else {
            (rest.to_string(), None)
        };
        let (id, desc) = match id.split_once(':') {
            Some((i, d)) => (i.trim().to_string(), Some(d.trim().to_string())),
            None => (id, None),
        };
        let (id, kind) = match id.split_once("<<") {
            Some((i, mark)) => {
                let kind = match mark.trim_end_matches(">>").trim() {
                    "fork" | "join" => Kind::Fork,
                    "choice" => Kind::Choice,
                    _ => Kind::State,
                };
                (i.trim().to_string(), kind)
            }
            None => (id, Kind::State),
        };
        if opens {
            let title = name.clone().map_or_else(|| id.clone(), |n| label_plain(&n));
            self.composites.push(Composite { id: strip_class(&id).to_string(), title, parent: self.scope() });
        }
        let k = self.reference(&id, false);
        let s = &mut self.states[k];
        if name.is_some() {
            s.name = name;
        }
        if let Some(d) = desc {
            s.descs.push(d);
        }
        if kind != Kind::State {
            s.kind = kind;
        }
        if opens {
            self.stack.push(self.composites.len() - 1);
        }
    }

    /// A state by its id in this scope: [*] is the scope's start when it comes first in a
    /// transition, else its end.
    fn reference(&mut self, id: &str, source: bool) -> usize {
        let id = strip_class(id);
        let scope = self.scope();
        let (key, kind) = if id == "[*]" {
            let s = scope.map_or(String::new(), |s| s.to_string());
            if source { (format!("[*]start{s}"), Kind::Start) } else { (format!("[*]end{s}"), Kind::End) }
        } else {
            (id.to_string(), Kind::State)
        };
        if let Some(&k) = self.ids.get(&key) {
            if self.states[k].scope.is_none() && kind == Kind::State {
                self.states[k].scope = scope;
            }
            return k;
        }
        self.states.push(State { id: id.to_string(), name: None, descs: Vec::new(), kind, scope });
        self.ids.insert(key, self.states.len() - 1);
        self.states.len() - 1
    }

    /// `left of S : text` on one line, or `right of S` with the text on the lines after.
    fn note_start(&mut self, rest: &str) -> Option<(usize, bool, Vec<String>)> {
        let (head, text) = match rest.split_once(':') {
            Some((h, t)) => (h.trim(), Some(t.trim())),
            None => (rest, None),
        };
        let left = head.starts_with("left");
        let target = head.strip_prefix("left of").or_else(|| head.strip_prefix("right of"));
        let Some(target) = target else {
            // A floating note: `note "text" as N`.
            if let Some((text, id)) = head.rsplit_once(" as ") {
                let k = self.reference(id.trim(), false);
                self.states[k].kind = Kind::Note;
                self.states[k].name = Some(text.trim().to_string());
            }
            return None;
        };
        let target = self.reference(target.trim(), false);
        match text {
            Some(t) => {
                self.note(target, left, t);
                None
            }
            None => Some((target, left, Vec::new())),
        }
    }

    fn note(&mut self, target: usize, left: bool, text: &str) {
        let scope = self.states[target].scope;
        self.states.push(State { id: String::new(), name: Some(text.to_string()), descs: Vec::new(), kind: Kind::Note, scope });
        let k = self.states.len() - 1;
        self.notes.push((k, target, left));
    }

    fn finish(self) -> Graph {
        let mut g = Graph { dir: self.dir, ..Graph::default() };
        g.clusters = self.composites.iter().map(|c| Cluster { title: c.title.clone(), parent: c.parent, ..Cluster::default() }).collect();
        let composite = |id: &str| self.composites.iter().position(|c| c.id == id);
        let mut index: Vec<Option<usize>> = vec![None; self.states.len()];
        for (k, s) in self.states.iter().enumerate() {
            if s.kind == Kind::State && composite(&s.id).is_some() {
                continue;
            }
            g.nodes.push(node(s));
            index[k] = Some(g.nodes.len() - 1);
        }
        // A transition to a composite state meets its frame: the layout ranks it by the first
        // state inside (into it) or the last (out of it). An empty one is a box of its own.
        let mut empty: HashMap<usize, usize> = HashMap::new();
        let comps = &self.composites;
        let states = &self.states;
        let mut end = |k: usize, source: bool, g: &mut Graph| -> Option<(usize, Option<usize>)> {
            if let Some(n) = index[k] {
                return Some((n, None));
            }
            let c = comps.iter().position(|c| c.id == states[k].id)?;
            let inside: Vec<usize> = (0..g.nodes.len()).filter(|&n| within(comps, g.nodes[n].cluster, c)).collect();
            let found = if source { inside.last() } else { inside.first() };
            if let Some(&n) = found {
                return Some((n, Some(c)));
            }
            Some((
                *empty.entry(c).or_insert_with(|| {
                    g.nodes.push(Node { lines: label_lines(&comps[c].title), border: Border::Round, cluster: comps[c].parent, ..Node::default() });
                    g.nodes.len() - 1
                }),
                None,
            ))
        };
        for t in &self.edges {
            if let (Some((from, from_frame)), Some((to, to_frame))) = (end(t.from, true, &mut g), end(t.to, false, &mut g)) {
                let (stroke, head) = if t.note { (Stroke::Dashed, Head::None) } else { (Stroke::Light, Head::Arrow) };
                g.edges.push(Edge { from, to, label: t.label.clone(), stroke, head, from_frame, to_frame, ..Edge::default() });
            }
        }
        // A note sits beside its state. A note on a composite state joins its frame with a
        // dashed line: from above for one on the left, below for one on the right.
        for &(k, target, left) in &self.notes {
            let Some(n) = index[k] else { continue };
            if let Some(t) = index[target] {
                g.nodes[n].beside = Some((t, !left));
            } else if let Some((t, frame)) = end(target, !left, &mut g) {
                let edge = if left { Edge { from: n, to: t, to_frame: frame, ..Edge::default() } } else { Edge { from: t, to: n, from_frame: frame, ..Edge::default() } };
                g.edges.push(Edge { stroke: Stroke::Dashed, ..edge });
            }
        }
        g
    }
}

fn node(s: &State) -> Node {
    let mark = |m: &str| Node { lines: vec![vec![Span::raw(m.to_string())]], border: Border::None, cluster: s.scope, ..Node::default() };
    match s.kind {
        Kind::Start => mark("●"),
        Kind::End => mark("◉"),
        Kind::Fork => mark("━━━━━"),
        Kind::Choice => mark("◇"),
        Kind::Note => Node { lines: label_lines(s.name.as_deref().unwrap_or("")), border: Border::Dashed, left: true, cluster: s.scope, ..Node::default() },
        Kind::State => {
            let title = label_lines(s.name.as_deref().unwrap_or(&s.id));
            let (lines, rules) = match (&s.name, s.descs.as_slice()) {
                (_, []) => (title, Vec::new()),
                // One description and no name: the description is the label.
                (None, [d]) => (label_lines(d), Vec::new()),
                (_, descs) => {
                    let rule = title.len() - 1;
                    let mut lines = title;
                    for d in descs {
                        lines.extend(label_lines(d));
                    }
                    (lines, vec![rule])
                }
            };
            Node { lines, rules, border: Border::Round, cluster: s.scope, ..Node::default() }
        }
    }
}

/// An id without its `:::class`.
fn strip_class(id: &str) -> &str {
    id.split(":::").next().unwrap_or(id).trim()
}

/// Whether composite `c` is `s` or inside it.
fn within(comps: &[Composite], mut c: Option<usize>, s: usize) -> bool {
    for _ in 0..=comps.len() {
        match c {
            Some(k) if k == s => return true,
            Some(k) => c = comps.get(k).and_then(|x| x.parent),
            None => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(src: &str) -> Vec<String> {
        render(src, 80).unwrap().iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn start_and_end_are_dots() {
        let out = plain("stateDiagram-v2\n  [*] --> Idle\n  Idle --> [*]");
        assert_eq!(out.first().unwrap().trim(), "●");
        assert_eq!(out.last().unwrap().trim(), "◉");
        assert!(out.iter().any(|l| l.contains("│ Idle │")), "{out:#?}");
    }

    #[test]
    fn a_transition_keeps_its_label() {
        let out = plain("stateDiagram-v2\n  direction LR\n  pending --> published: moderator approves");
        assert_eq!(out.len(), 3, "{out:#?}");
        assert!(out[0].contains("moderator approves") && out[1].contains("│ pending ├") && out[1].contains("▶│ published │"), "{out:#?}");
    }

    #[test]
    fn a_composite_is_a_frame_with_its_own_start() {
        let src = "stateDiagram-v2\n  [*] --> Active\n  state Active {\n    [*] --> Running\n    Running --> Paused\n  }\n  Active --> [*]";
        let out = plain(src);
        let text = out.join("\n");
        assert!(text.contains("─ Active ─"), "{text}");
        assert_eq!(text.matches('●').count(), 2, "{text}");
        assert!(!text.contains("│ Active │"), "{text}");
    }

    #[test]
    fn fork_join_and_choice_are_marks() {
        let src = "stateDiagram-v2\n  state fork_state <<fork>>\n  state join_state <<join>>\n  state check <<choice>>\n  [*] --> fork_state\n  fork_state --> A\n  fork_state --> B\n  A --> join_state\n  B --> join_state\n  join_state --> check\n  check --> [*]: done";
        let text = plain(src).join("\n");
        assert_eq!(text.matches("━━━━━").count(), 2, "{text}");
        assert!(text.contains('◇') && text.contains("done"), "{text}");
        assert!(!text.contains("fork_state"), "{text}");
    }

    #[test]
    fn a_note_is_a_dashed_box() {
        let src = "stateDiagram-v2\n  [*] --> Draft\n  note right of Draft\n    Only the author\n    sees it\n  end note\n  note left of Draft : first";
        let out = plain(src);
        let text = out.join("\n");
        assert!(text.contains("╭╌") && text.contains(" Only the author ┆") && text.contains("┆ sees it"), "{text}");
        // Both notes on the state's row, the left one before it, joined by dashed lines.
        let row = out.iter().find(|l| l.contains("Draft")).unwrap();
        assert!(row.find("first") < row.find("Draft") && row.find("Draft") < row.find("Only the author"), "{text}");
        assert!(row.contains('╌'), "{text}");
    }

    #[test]
    fn names_and_descriptions() {
        let text = plain("stateDiagram-v2\n  state \"Waiting for review\" as W\n  S : just this\n  W --> S\n  W : two").join("\n");
        assert!(text.contains("Waiting for review") && text.contains("two") && text.contains("just this"), "{text}");
        assert!(!text.contains("│ S │"), "{text}");
    }
}
