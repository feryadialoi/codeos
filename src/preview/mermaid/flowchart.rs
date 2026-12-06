//! Mermaid flowcharts: nodes with their shapes, links of every kind, chains and `&` groups,
//! and subgraphs as clusters, laid out by graph.rs. Styling statements are read for the
//! frame colors and otherwise skipped.

use std::collections::{HashMap, HashSet};

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::super::canvas::{Stroke, width as text_width};
use super::super::graph::{self, Border, Cluster, Dir, Edge, Graph, Head, Node};

/// Labels wider than this wrap at a space.
const WRAP: usize = 30;

pub fn render(src: &str, _width: usize) -> Result<Vec<Line<'static>>, String> {
    let mut p = Parser::default();
    let mut statements = statements(src).into_iter();
    let header = statements.next().unwrap_or_default();
    let mut words = header.split_whitespace();
    words.next();
    if let Some(d) = words.next() {
        p.dir = Dir::parse(d).ok_or_else(|| format!("unknown direction {d}"))?;
    }
    for s in statements {
        p.statement(&s);
    }
    let g = p.finish();
    if g.nodes.is_empty() {
        return Err("no nodes".into());
    }
    Ok(graph::draw(&g))
}

#[derive(Default)]
struct NodeDef {
    id: String,
    /// The raw label (None: the id).
    label: Option<String>,
    border: Border,
    /// A mark written before the label (a database's ⛁).
    mark: &'static str,
    sub: Option<usize>,
    classes: Vec<String>,
}

struct EdgeDef {
    from: usize,
    to: usize,
    label: String,
    stroke: Stroke,
    head: Head,
    tail: Head,
}

struct Sub {
    id: String,
    title: String,
    parent: Option<usize>,
}

#[derive(Default)]
struct Parser {
    dir: Dir,
    nodes: Vec<NodeDef>,
    ids: HashMap<String, usize>,
    edges: Vec<EdgeDef>,
    subs: Vec<Sub>,
    stack: Vec<usize>,
    class_defs: HashMap<String, Style>,
    /// `class` and `style` statements, applied at the end: (id, class or None, style).
    assigned: Vec<(String, Option<String>, Style)>,
    edge_ids: HashSet<String>,
}

/// A link between two groups of nodes.
struct Link {
    label: String,
    stroke: Stroke,
    head: Head,
    tail: Head,
    /// `~~~`: kept for the nodes it names, not drawn.
    hidden: bool,
}

impl Parser {
    fn statement(&mut self, s: &str) {
        let s = s.trim();
        let first = s.split_whitespace().next().unwrap_or("");
        let rest = s[first.len()..].trim();
        match first {
            "" => {}
            "subgraph" => self.subgraph(rest),
            "end" => {
                self.stack.pop();
            }
            "direction" => {
                if self.stack.is_empty()
                    && let Some(d) = Dir::parse(rest)
                {
                    self.dir = d;
                }
            }
            "classDef" => {
                let mut w = rest.splitn(2, char::is_whitespace);
                let names = w.next().unwrap_or("");
                let style = frame_style(w.next().unwrap_or(""));
                for n in names.split(',') {
                    self.class_defs.insert(n.trim().to_string(), style);
                }
            }
            "class" => {
                let mut w = rest.rsplitn(2, char::is_whitespace);
                let class = w.next().unwrap_or("").to_string();
                for id in w.next().unwrap_or("").split(',') {
                    self.assigned.push((id.trim().to_string(), Some(class.clone()), Style::default()));
                }
            }
            "style" => {
                let mut w = rest.splitn(2, char::is_whitespace);
                let id = w.next().unwrap_or("").to_string();
                self.assigned.push((id, None, frame_style(w.next().unwrap_or(""))));
            }
            "linkStyle" | "click" | "accTitle" | "accTitle:" | "accDescr" | "accDescr:" | "accDescr{" => {}
            _ if s.starts_with("accTitle") || s.starts_with("accDescr") => {}
            _ => self.chain(s),
        }
    }

    /// `subgraph id [title]`, `subgraph id["title"]`, `subgraph "title"`, `subgraph title`.
    fn subgraph(&mut self, rest: &str) {
        let (id, title) = match rest.find('[') {
            Some(k) if rest.ends_with(']') => (rest[..k].trim().to_string(), rest[k + 1..rest.len() - 1].to_string()),
            _ => (rest.trim_matches('"').to_string(), rest.to_string()),
        };
        let title = label_plain(&title);
        let id = if id.is_empty() { format!("subgraph{}", self.subs.len()) } else { id };
        self.subs.push(Sub { id, title, parent: self.stack.last().copied() });
        self.stack.push(self.subs.len() - 1);
    }

    /// `A --> B & C -- text --> D`: each link joins every node before it to every node after.
    fn chain(&mut self, s: &str) {
        let cs: Vec<char> = s.chars().collect();
        let mut i = 0;
        // An edge's own settings: `e1@{ animate: true }`.
        let id: String = cs.iter().take_while(|c| id_char(**c)).collect();
        if self.edge_ids.contains(&id) && cs.get(id.chars().count()) == Some(&'@') {
            return;
        }
        let Some(mut prev) = self.group(&cs, &mut i) else { return };
        loop {
            skip_ws(&cs, &mut i);
            if i >= cs.len() {
                break;
            }
            let Some(link) = self.link(&cs, &mut i) else { break };
            skip_ws(&cs, &mut i);
            let Some(next) = self.group(&cs, &mut i) else { break };
            if !link.hidden {
                for &a in &prev {
                    for &b in &next {
                        self.edges.push(EdgeDef { from: a, to: b, label: link.label.clone(), stroke: link.stroke, head: link.head, tail: link.tail });
                    }
                }
            }
            prev = next;
        }
    }

    /// Nodes joined by `&`.
    fn group(&mut self, cs: &[char], i: &mut usize) -> Option<Vec<usize>> {
        let mut out = vec![self.node(cs, i)?];
        loop {
            let save = *i;
            skip_ws(cs, i);
            if cs.get(*i) == Some(&'&') {
                *i += 1;
                skip_ws(cs, i);
                if let Some(n) = self.node(cs, i) {
                    out.push(n);
                    continue;
                }
            }
            *i = save;
            return Some(out);
        }
    }

    /// An id with its shape and class, if any.
    fn node(&mut self, cs: &[char], i: &mut usize) -> Option<usize> {
        let start = *i;
        while *i < cs.len() && (id_char(cs[*i]) || (cs[*i] == '-' && *i > start && cs.get(*i + 1).is_some_and(|c| c.is_alphanumeric()))) {
            *i += 1;
        }
        if *i == start {
            return None;
        }
        let id: String = cs[start..*i].iter().collect();
        let k = self.intern(&id);
        if let Some(sub) = self.stack.last().copied()
            && self.nodes[k].sub.is_none()
        {
            self.nodes[k].sub = Some(sub);
        }
        if let Some((label, border, mark)) = shape(cs, i) {
            let n = &mut self.nodes[k];
            n.label = Some(label);
            n.border = border;
            n.mark = mark;
        }
        if cs[*i..].starts_with(&[':', ':', ':']) {
            *i += 3;
            let from = *i;
            while *i < cs.len() && (id_char(cs[*i]) || cs[*i] == '-') {
                *i += 1;
            }
            let class: String = cs[from..*i].iter().collect();
            self.nodes[k].classes.push(class);
        }
        Some(k)
    }

    fn intern(&mut self, id: &str) -> usize {
        if let Some(&k) = self.ids.get(id) {
            return k;
        }
        self.nodes.push(NodeDef { id: id.to_string(), ..NodeDef::default() });
        self.ids.insert(id.to_string(), self.nodes.len() - 1);
        self.nodes.len() - 1
    }

    /// A link: `-->`, `-.->`, `==>`, `--o`, `<-->`, `x--x`, `---->`, with `|text|` after it or
    /// `-- text -->` around its text, and an `id@` before it.
    fn link(&mut self, cs: &[char], i: &mut usize) -> Option<Link> {
        let start = *i;
        let at = |k: usize| cs.get(k).copied().unwrap_or('\0');
        let is_body = |c: char| matches!(c, '-' | '=' | '.');
        // An edge id.
        let mut k = *i;
        while k < cs.len() && id_char(cs[k]) {
            k += 1;
        }
        if k > *i && at(k) == '@' && matches!(at(k + 1), '-' | '=' | '.' | '<' | 'o' | 'x' | '~') {
            self.edge_ids.insert(cs[*i..k].iter().collect());
            *i = k + 1;
        }
        if at(*i) == '~' {
            while at(*i) == '~' {
                *i += 1;
            }
            return Some(Link { label: String::new(), stroke: Stroke::Light, head: Head::None, tail: Head::None, hidden: true });
        }
        let tail = match at(*i) {
            '<' => Head::Arrow,
            'o' if is_body(at(*i + 1)) => Head::Circle,
            'x' if is_body(at(*i + 1)) => Head::Cross,
            _ => Head::None,
        };
        if tail != Head::None {
            *i += 1;
        }
        let body_start = *i;
        while is_body(at(*i)) {
            *i += 1;
        }
        let body: String = cs[body_start..*i].iter().collect();
        if body.len() < 2 {
            *i = start;
            return None;
        }
        let mut stroke = stroke_of(&body);
        let mut head = end_head(at(*i));
        if head != Head::None {
            *i += 1;
        }
        let mut label = String::new();
        if head == Head::None && matches!(body.as_str(), "--" | "==" | "-.") && at(*i).is_whitespace() {
            // `-- text -->`: the text runs to the closing part of the link.
            let (text, close, end) = closing(cs, *i, body.chars().next().unwrap_or('-'))?;
            label = label_plain(text.trim());
            stroke = if body == "-." { Stroke::Dashed } else { stroke_of(&close) };
            head = end_head(close.chars().last().unwrap_or(' '));
            *i = end;
        }
        let save = *i;
        skip_ws(cs, i);
        if at(*i) == '|' {
            let from = *i + 1;
            match cs[from..].iter().position(|&c| c == '|') {
                Some(len) => {
                    label = label_plain(cs[from..from + len].iter().collect::<String>().trim());
                    *i = from + len + 1;
                }
                None => *i = save,
            }
        } else {
            *i = save;
        }
        Some(Link { label, stroke, head, tail, hidden: false })
    }

    fn finish(self) -> Graph {
        let is_sub: HashSet<&str> = self.subs.iter().map(|s| s.id.as_str()).collect();
        // Styles: classDef default, then classes, then style statements.
        let mut styles: HashMap<String, Style> = HashMap::new();
        let default = self.class_defs.get("default").copied().unwrap_or_default();
        for n in &self.nodes {
            let mut st = default;
            for c in &n.classes {
                st = st.patch(self.class_defs.get(c).copied().unwrap_or_default());
            }
            styles.insert(n.id.clone(), st);
        }
        for (id, class, style) in &self.assigned {
            let add = match class {
                Some(c) => self.class_defs.get(c).copied().unwrap_or_default(),
                None => *style,
            };
            let st = styles.entry(id.clone()).or_default();
            *st = st.patch(add);
        }
        let mut g = Graph { dir: self.dir, ..Graph::default() };
        g.clusters = self
            .subs
            .iter()
            .map(|s| Cluster { title: s.title.clone(), parent: s.parent, style: styles.get(&s.id).copied().unwrap_or_default(), ..Cluster::default() })
            .collect();
        let mut index: Vec<Option<usize>> = vec![None; self.nodes.len()];
        for (k, n) in self.nodes.iter().enumerate() {
            if is_sub.contains(n.id.as_str()) {
                continue;
            }
            let raw = n.label.clone().unwrap_or_else(|| n.id.clone());
            let mut lines = label_lines(&raw);
            if !n.mark.is_empty() {
                match lines.first_mut() {
                    Some(l) if !l.is_empty() => l.insert(0, Span::raw(format!("{} ", n.mark))),
                    Some(l) => l.push(Span::raw(n.mark)),
                    None => lines.push(vec![Span::raw(n.mark)]),
                }
            }
            let style = styles.get(&n.id).copied().unwrap_or_default();
            g.nodes.push(Node { lines, border: n.border, style, cluster: n.sub, ..Node::default() });
            index[k] = Some(g.nodes.len() - 1);
        }
        // An edge to a subgraph meets its frame: the layout ranks it by the subgraph's first
        // node (into it) or last node (out of it). An empty subgraph is a box of its title.
        let mut empty: HashMap<usize, usize> = HashMap::new();
        let subs = &self.subs;
        let nodes = &self.nodes;
        let mut end = |k: usize, source: bool, g: &mut Graph| -> Option<(usize, Option<usize>)> {
            if let Some(n) = index[k] {
                return Some((n, None));
            }
            let s = subs.iter().position(|s| s.id == nodes[k].id)?;
            let inside: Vec<usize> = (0..g.nodes.len()).filter(|&n| within(subs, g.nodes[n].cluster, s)).collect();
            if let Some(&n) = if source { inside.last() } else { inside.first() } {
                return Some((n, Some(s)));
            }
            Some((
                *empty.entry(s).or_insert_with(|| {
                    g.nodes.push(Node { lines: label_lines(&subs[s].title), cluster: subs[s].parent, ..Node::default() });
                    g.nodes.len() - 1
                }),
                None,
            ))
        };
        for e in &self.edges {
            if let (Some((from, from_frame)), Some((to, to_frame))) = (end(e.from, true, &mut g), end(e.to, false, &mut g)) {
                g.edges.push(Edge { from, to, label: e.label.clone(), stroke: e.stroke, head: e.head, tail: e.tail, from_frame, to_frame, ..Edge::default() });
            }
        }
        g
    }
}

/// Whether cluster `c` is `s` or inside it.
fn within(subs: &[Sub], mut c: Option<usize>, s: usize) -> bool {
    let mut guard = 0;
    while let Some(k) = c {
        if k == s {
            return true;
        }
        c = subs.get(k).and_then(|x| x.parent);
        guard += 1;
        if guard > subs.len() {
            break;
        }
    }
    false
}

fn id_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn skip_ws(cs: &[char], i: &mut usize) {
    while *i < cs.len() && cs[*i].is_whitespace() {
        *i += 1;
    }
}

fn stroke_of(body: &str) -> Stroke {
    if body.contains('=') {
        Stroke::Heavy
    } else if body.contains('.') {
        Stroke::Dashed
    } else {
        Stroke::Light
    }
}

fn end_head(c: char) -> Head {
    match c {
        '>' => Head::Arrow,
        'o' => Head::Circle,
        'x' => Head::Cross,
        _ => Head::None,
    }
}

/// The text of `-- text -->` from `from`, the closing part, and where it ends. `kind` is the
/// link's first character: `-` closes with `-->`, `---`, `--o` or `--x` (or `.->`, `.-` for a
/// dotted one), `=` with `==>` or `===`.
fn closing(cs: &[char], from: usize, kind: char) -> Option<(String, String, usize)> {
    let mut k = from;
    while k < cs.len() {
        let c = cs[k];
        let starts = k == from || cs[k - 1].is_whitespace();
        if starts && (c == kind || (kind == '-' && c == '.')) {
            let mut e = k;
            while e < cs.len() && matches!(cs[e], '-' | '=' | '.') {
                e += 1;
            }
            let run: String = cs[k..e].iter().collect();
            let head = cs.get(e).copied().filter(|h| matches!(h, '>' | 'o' | 'x'));
            let ok = match kind {
                '=' => run.len() >= 2 && run.chars().all(|c| c == '='),
                _ if c == '.' => run.starts_with('.') && run.ends_with('-') && run.len() >= 2,
                _ => run.len() >= 2 && run.chars().all(|c| c == '-'),
            };
            let closes = ok && (head.is_some() || run.len() >= 3 || c == '.') && cs.get(e + head.map_or(0, |_| 1)).is_none_or(|n| !id_char(*n) || head.is_none());
            if closes {
                let text: String = cs[from..k].iter().collect();
                let end = e + head.map_or(0, |_| 1);
                return Some((text, format!("{run}{}", head.map(String::from).unwrap_or_default()), end));
            }
        }
        k += 1;
    }
    None
}

/// A shape after an id: its raw label, frame and mark.
fn shape(cs: &[char], i: &mut usize) -> Option<(String, Border, &'static str)> {
    let rest: String = cs[*i..].iter().collect();
    if rest.starts_with("@{") {
        let close = close_brace(&rest)?;
        *i += rest[..close + 1].chars().count();
        return Some(new_shape(&rest[2..close]));
    }
    // Opening, closings and the shape, longest openings first.
    const SHAPES: &[(&str, &[&str], Border, &str)] = &[
        ("(((", &[")))"], Border::Double, ""),
        ("([", &["])"], Border::Round, ""),
        ("[[", &["]]"], Border::Double, ""),
        ("[(", &[")]"], Border::Round, "⛁"),
        ("((", &["))"], Border::Round, ""),
        ("{{", &["}}"], Border::Corners('⬡'), ""),
        ("[/", &["/]", "\\]"], Border::Corners('/'), ""),
        ("[\\", &["\\]", "/]"], Border::Corners('\\'), ""),
        ("(", &[")"], Border::Round, ""),
        ("[", &["]"], Border::Square, ""),
        ("{", &["}"], Border::Corners('◇'), ""),
        (">", &["]"], Border::Square, "▷"),
    ];
    for &(open, closes, border, mark) in SHAPES {
        let Some(body) = rest.strip_prefix(open) else { continue };
        let Some((text, close, used)) = delimited(body, closes) else { continue };
        // A trapezoid (`[/ \]`, `[\ /]`) gets a plain frame.
        let border = if matches!(open, "[/" | "[\\") && !close.starts_with(&open[1..]) { Border::Square } else { border };
        *i += open.chars().count() + used;
        return Some((text, border, mark));
    }
    None
}

/// The text up to the first of `closes` (a quoted text may hold them), the closing found, and
/// the characters used, the closing included.
fn delimited<'a>(body: &str, closes: &[&'a str]) -> Option<(String, &'a str, usize)> {
    let trimmed = body.trim_start();
    if let Some(q) = trimmed.strip_prefix('"')
        && let Some(end) = q.find('"')
    {
        let after = q[end + 1..].trim_start();
        if let Some(close) = closes.iter().find(|c| after.starts_with(**c)) {
            let used = body.len() - after.len() + close.len();
            return Some((format!("\"{}\"", &q[..end]), close, body[..used].chars().count()));
        }
    }
    let (at, close) = closes.iter().filter_map(|c| body.find(c).map(|k| (k, *c))).min_by_key(|(k, _)| *k)?;
    Some((body[..at].to_string(), close, body[..at + close.len()].chars().count()))
}

/// The byte of the `}` closing an `@{`, quotes skipped.
fn close_brace(s: &str) -> Option<usize> {
    let mut quoted = false;
    for (k, c) in s.char_indices().skip(2) {
        match c {
            '"' => quoted = !quoted,
            '}' if !quoted => return Some(k),
            _ => {}
        }
    }
    None
}

/// `shape: db, label: "Orders"` of the `A@{ ... }` form.
fn new_shape(body: &str) -> (String, Border, &'static str) {
    let mut shape = String::new();
    let mut label = None;
    let mut part = String::new();
    let mut quoted = false;
    let mut parts = Vec::new();
    for c in body.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                part.push(c);
            }
            ',' if !quoted => parts.push(std::mem::take(&mut part)),
            _ => part.push(c),
        }
    }
    parts.push(part);
    for p in parts {
        let Some((k, v)) = p.split_once(':') else { continue };
        let v = v.trim();
        match k.trim() {
            "shape" => shape = v.trim_matches('"').to_ascii_lowercase(),
            "label" => label = Some(v.to_string()),
            _ => {}
        }
    }
    let (border, mark) = match shape.as_str() {
        "rounded" | "event" | "stadium" | "pill" | "terminal" | "circle" | "circ" | "delay" | "half-rounded-rectangle" => (Border::Round, ""),
        "fr-rect" | "subprocess" | "subproc" | "framed-rectangle" | "dbl-circ" | "double-circle" | "docs" | "documents" | "st-doc" | "stacked-document" | "processes" | "procs" | "st-rect" | "stacked-rectangle" => {
            (Border::Double, "")
        }
        "cyl" | "db" | "database" | "cylinder" | "das" | "h-cyl" | "horizontal-cylinder" | "disk" | "lin-cyl" | "lined-cylinder" => (Border::Round, "⛁"),
        "diam" | "decision" | "diamond" | "question" => (Border::Corners('◇'), ""),
        "hex" | "hexagon" | "prepare" => (Border::Corners('⬡'), ""),
        "lean-r" | "lean-right" | "in-out" => (Border::Corners('/'), ""),
        "lean-l" | "lean-left" | "out-in" => (Border::Corners('\\'), ""),
        "tri" | "triangle" | "extract" => (Border::Corners('△'), ""),
        "flip-tri" | "flipped-triangle" | "manual-file" => (Border::Corners('▽'), ""),
        "brace" | "brace-l" | "brace-r" | "braces" | "comment" => (Border::Dashed, ""),
        "text" => (Border::None, ""),
        "sm-circ" | "small-circle" | "start" | "f-circ" | "filled-circle" | "junction" => (Border::None, "●"),
        "fr-circ" | "framed-circle" | "stop" => (Border::None, "◉"),
        "cross-circ" | "crossed-circle" | "summary" => (Border::Round, "⊗"),
        "bolt" | "com-link" | "lightning-bolt" => (Border::None, "↯"),
        "flag" | "paper-tape" => (Border::Square, "▷"),
        _ => (Border::Square, ""),
    };
    // A dot or a bolt without a label is the mark alone.
    let label = match (label, border, mark) {
        (None, Border::None, m) if !m.is_empty() => String::new(),
        (l, _, _) => l.unwrap_or_default(),
    };
    (label, border, mark)
}

/// The source cut into statements: at line ends and at `;`, but not inside quotes, brackets
/// or `|text|`, nor at the `;` that ends an entity code (`#quot;`).
fn statements(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    let mut quoted = false;
    let mut piped = false;
    for c in src.chars() {
        match c {
            '"' => quoted = !quoted,
            '(' | '[' | '{' if !quoted => depth += 1,
            ')' | ']' | '}' if !quoted => depth = (depth - 1).max(0),
            '|' if !quoted && depth == 0 => piped = !piped,
            _ => {}
        }
        let free = !quoted && depth == 0 && !piped;
        let entity = c == ';' && {
            let word: String = cur.chars().rev().take_while(|c| c.is_alphanumeric()).collect();
            !word.is_empty() && cur[..cur.len() - word.len()].ends_with('#')
        };
        if (c == '\n' && (free || !quoted)) || (c == ';' && free && !entity) {
            if c == '\n' && !free {
                // A bracket left open at the line end: the line stands alone.
                depth = 0;
                piped = false;
            }
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

/// A frame style from `fill:#f9f,stroke:#333`: the stroke color, else the fill.
fn frame_style(spec: &str) -> Style {
    let mut fill = None;
    let mut stroke = None;
    for part in spec.trim_end_matches(';').split(',') {
        let Some((k, v)) = part.split_once(':') else { continue };
        match k.trim() {
            "stroke" => stroke = hex(v.trim()),
            "fill" => fill = hex(v.trim()),
            _ => {}
        }
    }
    stroke.or(fill).map_or_else(Style::default, |c| Style::default().fg(c))
}

fn hex(s: &str) -> Option<Color> {
    let h = s.strip_prefix('#')?;
    let digit = |k: usize, n: usize| u8::from_str_radix(h.get(k..k + n)?, 16).ok();
    match h.len() {
        3 | 4 => Some(Color::Rgb(digit(0, 1)? * 17, digit(1, 1)? * 17, digit(2, 1)? * 17)),
        6 | 8 => Some(Color::Rgb(digit(0, 2)?, digit(2, 2)?, digit(4, 2)?)),
        _ => None,
    }
}

/// A label as text: quotes and backticks taken off, entity codes and `<br>` read, other tags
/// dropped. Lines are kept apart with `\n`.
fn clean(raw: &str) -> (String, bool) {
    let mut s = raw.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        s = &s[1..s.len() - 1];
    }
    let markdown = s.len() >= 2 && s.starts_with('`') && s.ends_with('`');
    if markdown {
        s = &s[1..s.len() - 1];
    }
    let mut out = String::new();
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        if (c == '#' || c == '&')
            && let Some(end) = rest[1..].find(';').filter(|&e| e > 0 && e <= 8)
            && let Some(ch) = entity(&rest[1..=end])
        {
            out.push(ch);
            rest = &rest[end + 2..];
            continue;
        }
        if c == '<'
            && let Some(end) = rest.find('>')
        {
            let tag = rest[1..end].trim().trim_end_matches('/').trim().to_ascii_lowercase();
            if tag == "br" {
                out.push('\n');
                rest = &rest[end + 1..];
                continue;
            }
            if tag.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/') {
                rest = &rest[end + 1..];
                continue;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    (out, markdown)
}

fn entity(name: &str) -> Option<char> {
    let name = name.strip_prefix('#').unwrap_or(name);
    if let Ok(n) = name.parse::<u32>() {
        return char::from_u32(n);
    }
    if let Some(h) = name.strip_prefix('x').or_else(|| name.strip_prefix('X')) {
        return u32::from_str_radix(h, 16).ok().and_then(char::from_u32);
    }
    Some(match name {
        "quot" => '"',
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "nbsp" => ' ',
        "apos" => '\'',
        "semi" => ';',
        "colon" => ':',
        "num" => '#',
        _ => return None,
    })
}

/// A label on one line: for edges, and for the titles of subgraphs and composite states.
pub(super) fn label_plain(raw: &str) -> String {
    let (text, markdown) = clean(raw);
    let text = if markdown { text.replace("**", "").replace(['*', '_'], "") } else { text };
    text.split('\n').map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ")
}

/// A label as the rows of a box: `<br>` and the line ends of a markdown string break it, a
/// long row wraps at a space, and a markdown string's `**bold**` and `*italic*` are styled.
pub(super) fn label_lines(raw: &str) -> Vec<Vec<Span<'static>>> {
    let (text, markdown) = clean(raw);
    let mut out = Vec::new();
    for line in text.split('\n') {
        let line = line.trim();
        if line.is_empty() && !out.is_empty() {
            continue;
        }
        // Words with their style.
        let mut words: Vec<(String, Style)> = Vec::new();
        let mut bold = false;
        let mut italic = false;
        let mut word = String::new();
        let mut cs = line.chars().peekable();
        let style = |b: bool, it: bool| {
            let mut s = Style::default();
            if b {
                s = s.add_modifier(Modifier::BOLD);
            }
            if it {
                s = s.add_modifier(Modifier::ITALIC);
            }
            s
        };
        while let Some(c) = cs.next() {
            if markdown && c == '*' && cs.peek() == Some(&'*') {
                cs.next();
                if !word.is_empty() {
                    words.push((std::mem::take(&mut word), style(bold, italic)));
                }
                bold = !bold;
            } else if markdown && (c == '*' || (c == '_' && (word.is_empty() || italic))) {
                if !word.is_empty() {
                    words.push((std::mem::take(&mut word), style(bold, italic)));
                }
                italic = !italic;
            } else if c == ' ' {
                if !word.is_empty() {
                    words.push((std::mem::take(&mut word), style(bold, italic)));
                }
                words.push((" ".into(), Style::default()));
            } else {
                word.push(c);
            }
        }
        if !word.is_empty() {
            words.push((word, style(bold, italic)));
        }
        // Rows no wider than WRAP, broken at spaces.
        let mut row: Vec<Span<'static>> = Vec::new();
        let mut used = 0;
        for (w, st) in words {
            let n = text_width(&w);
            if w == " " {
                if used > 0 {
                    row.push(Span::raw(" "));
                    used += 1;
                }
                continue;
            }
            if used > 0 && used + n > WRAP {
                trim_end(&mut row);
                out.push(std::mem::take(&mut row));
                used = 0;
            }
            match row.last_mut() {
                Some(last) if last.style == st => last.content = format!("{}{w}", last.content).into(),
                _ => row.push(Span::styled(w, st)),
            }
            used += n;
        }
        trim_end(&mut row);
        out.push(row);
    }
    if out.is_empty() {
        out.push(Vec::new());
    }
    out
}

fn trim_end(row: &mut Vec<Span<'static>>) {
    while row.last().is_some_and(|s| s.content.trim().is_empty()) {
        row.pop();
    }
    // A space left at the end of a span that was merged.
    if let Some(last) = row.last_mut()
        && last.content.ends_with(' ')
    {
        last.content = last.content.trim_end().to_string().into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(src: &str) -> Vec<String> {
        render(src, 80).unwrap().iter().map(|l| l.to_string()).collect()
    }

    fn text(src: &str) -> String {
        plain(src).join("\n")
    }

    #[test]
    fn a_chain_goes_down() {
        assert_eq!(plain("flowchart TD\n  A[Start] --> B(End)"), ["┌───────┐", "│ Start │", "└───┬───┘", "    │", "    ▼", " ╭─────╮", " │ End │", " ╰─────╯"]);
    }

    #[test]
    fn shapes_get_their_frames_and_marks() {
        let out = text("flowchart LR\n  A{Ok?} --> B[(Orders)] --> C[[Sub]] --> D>Flag] --> E{{Hex}} --> F[/In/]");
        assert!(out.contains("◇─────◇"), "{out}");
        assert!(out.contains("│ ⛁ Orders ├"), "{out}");
        assert!(out.contains("╔═════╗"), "{out}");
        assert!(out.contains("│ ▷ Flag ├"), "{out}");
        assert!(out.contains("⬡─────⬡"), "{out}");
        assert!(out.contains("/────/"), "{out}");
    }

    #[test]
    fn the_new_shape_form_and_entities_are_read() {
        let out = text("flowchart TD\n  A@{ shape: cyl, label: \"Users #quot;db#quot;\" } --> B[\"I #9829; it<br>a lot\"]");
        assert!(out.contains("⛁ Users \"db\""), "{out}");
        assert!(out.contains("│ I ♥ it │") && out.contains("│ a lot  │"), "{out}");
    }

    #[test]
    fn edge_kinds_and_labels() {
        let out = text("graph LR\n  A -- yes --> B\n  B -.-> C\n  C ==>|go| D\n  D --o E\n  E --x F\n  F <--> G\n  G --- H");
        assert!(out.contains("yes") && out.contains("go"), "{out}");
        assert!(out.contains('╌'), "dotted: {out}");
        assert!(out.contains('━'), "thick: {out}");
        assert!(out.contains('○') && out.contains('✕') && out.contains('◀'), "{out}");
    }

    #[test]
    fn text_labels_of_every_kind_close() {
        let out = text("flowchart TD\n  A -. maybe .-> B\n  B == sure ==> C\n  C -- no --- D\n  e1@--> E\n  D e2@-->|id| E");
        for w in ["maybe", "sure", "no", "id"] {
            assert!(out.contains(w), "{w}: {out}");
        }
        assert!(!out.contains("e2"), "{out}");
    }

    #[test]
    fn chains_and_groups_join_every_pair() {
        let out = plain("flowchart TD\n  A & B --> C & D");
        assert_eq!(out.iter().filter(|l| l.contains('▼')).map(|l| l.matches('▼').count()).sum::<usize>(), 4, "{out:#?}");
        let out = text("flowchart LR; A --> B --> C");
        assert_eq!(out.matches('▶').count(), 2, "{out}");
    }

    #[test]
    fn a_subgraph_is_a_frame_and_stands_for_its_first_node() {
        let out = plain("flowchart TD\n  subgraph one [Build stage]\n    a1 --> a2\n  end\n  start --> one");
        assert!(out.iter().any(|l| l.contains("─ Build stage ─╮")), "{out:#?}");
        assert!(!out.iter().any(|l| l.contains("│ one │")), "{out:#?}");
        assert!(out.iter().position(|l| l.contains("start")) < out.iter().position(|l| l.contains("a1")), "{out:#?}");
    }

    #[test]
    fn bottom_to_top_puts_the_first_node_last() {
        let out = plain("flowchart BT\n  A --> B");
        assert!(out.first().unwrap().contains('┌') && out[1].contains('B') && out.last().unwrap().contains('┘'), "{out:#?}");
        assert!(out.iter().position(|l| l.contains("│ A │")) > out.iter().position(|l| l.contains("│ B │")), "{out:#?}");
    }

    #[test]
    fn styling_statements_do_not_break_the_diagram() {
        let src = "flowchart LR\n  classDef hot fill:#f96,stroke:#333\n  A:::hot --> B\n  class B hot\n  style A stroke:#f00\n  linkStyle 0 stroke:red\n  click A callback \"Tip\"\n  e1@{ animate: true }";
        let lines = render(src, 80).unwrap();
        let out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        assert!(out.iter().any(|l| l.contains("│ A ├")), "{out:#?}");
        assert!(lines.iter().flat_map(|l| &l.spans).any(|s| s.style.fg == Some(Color::Rgb(255, 0, 0))), "{out:#?}");
    }

    #[test]
    fn markdown_strings_wrap_and_bold() {
        let rows = label_lines("\"`A **long** label that has to wrap somewhere in the middle`\"");
        assert!(rows.len() == 2, "{rows:?}");
        assert!(rows[0].iter().any(|s| s.content == "long" && s.style.add_modifier.contains(Modifier::BOLD)), "{rows:?}");
    }
}
