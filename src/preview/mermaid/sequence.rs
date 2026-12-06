//! Mermaid sequence diagrams drawn as text: participant boxes at the top and the bottom,
//! lifelines between them, and messages, notes and blocks one after another down the page.

use std::collections::HashMap;

use ratatui::style::{Modifier, Style};
use ratatui::text::Line;

use super::super::canvas::{Canvas, Stroke, width as text_width};
use super::super::dim;
use crate::theme::theme;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Head {
    None,
    Arrow,
    Open,
    Cross,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    Left,
    Right,
    Over,
}

#[derive(Debug)]
enum Event {
    Message { from: usize, to: usize, text: String, dashed: bool, head: Head, both: bool, activate: bool, deactivate: bool },
    Note { place: Place, a: usize, b: usize, text: String },
    Activate(usize),
    Deactivate(usize),
    Start { kind: String, label: String },
    Section { label: String },
    End,
    Autonumber(Option<(i64, i64)>),
    Create(usize),
    Destroy(usize),
}

struct Participant {
    id: String,
    label: Vec<String>,
    actor: bool,
    group: Option<usize>,
    created: bool,
}

#[derive(Default)]
struct Model {
    title: Option<String>,
    participants: Vec<Participant>,
    groups: Vec<String>,
    events: Vec<Event>,
}

impl Model {
    /// The participant called `id`, added in order of first appearance.
    fn ensure(&mut self, id: &str) -> usize {
        if let Some(i) = self.participants.iter().position(|p| p.id == id) {
            return i;
        }
        self.participants.push(Participant { id: id.to_string(), label: vec![id.to_string()], actor: false, group: None, created: false });
        self.participants.len() - 1
    }
}

const ARROWS: [&str; 10] = ["<<-->>", "<<->>", "-->>", "->>", "-->", "->", "--x", "-x", "--)", "-)"];

const COLORS: [&str; 48] = [
    "transparent", "aqua", "aquamarine", "azure", "beige", "black", "blue", "brown", "coral", "cyan", "gold", "gray", "grey",
    "green", "indigo", "ivory", "khaki", "lavender", "lightblue", "lightgray", "lightgrey", "lightgreen", "lightyellow", "lime",
    "linen", "magenta", "maroon", "navy", "olive", "orange", "orchid", "pink", "plum", "purple", "red", "salmon", "silver",
    "skyblue", "tan", "teal", "thistle", "tomato", "turquoise", "violet", "wheat", "white", "whitesmoke", "yellow",
];

/// The first word of `s` and the rest, trimmed.
fn split_word(s: &str) -> (&str, &str) {
    let end = s.find(char::is_whitespace).unwrap_or(s.len());
    (&s[..end], s[end..].trim())
}

fn parse(src: &str) -> Model {
    let mut m = Model::default();
    // Open blocks: true for a box of participants, false for a frame.
    let mut stack: Vec<bool> = Vec::new();
    let mut group = None;
    for raw in src.lines() {
        let line = raw.trim();
        // A closing `;` is dropped, unless it ends an entity code such as `#59;`.
        let line = match line.strip_suffix(';') {
            Some(l) if !l.rsplit_once('#').is_some_and(|(_, e)| (1..=8).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric())) => l.trim(),
            _ => line,
        };
        if line.is_empty() || line.starts_with("sequenceDiagram") {
            continue;
        }
        let end = line.find(|c: char| c.is_whitespace() || c == ':').unwrap_or(line.len());
        let word = line[..end].to_ascii_lowercase();
        let rest = line[end..].trim();
        match word.as_str() {
            "title" => m.title = Some(clean(rest.strip_prefix(':').unwrap_or(rest))),
            "acctitle" | "accdescr" | "links" | "link" | "properties" | "details" => {}
            "autonumber" => {
                let parts: Vec<&str> = rest.split_whitespace().collect();
                let on = if parts.first() == Some(&"off") {
                    None
                } else {
                    let start = parts.first().and_then(|p| p.parse().ok()).unwrap_or(1);
                    let step = parts.get(1).and_then(|p| p.parse().ok()).unwrap_or(1);
                    Some((start, step))
                };
                m.events.push(Event::Autonumber(on));
            }
            "participant" | "actor" => {
                declare(&mut m, rest, word == "actor", group);
            }
            "create" => {
                let (kind, decl) = split_word(rest);
                let p = declare(&mut m, decl, kind.eq_ignore_ascii_case("actor"), group);
                m.participants[p].created = true;
                m.events.push(Event::Create(p));
            }
            "destroy" => {
                let p = m.ensure(&clean(rest));
                m.events.push(Event::Destroy(p));
            }
            "box" => {
                let (first, after) = split_word(rest);
                let first = first.to_ascii_lowercase();
                let label = if first.starts_with("rgb") || first.starts_with("hsl") {
                    rest.find(')').map_or("", |c| &rest[c + 1..])
                } else if first.starts_with('#') || COLORS.contains(&first.as_str()) {
                    after
                } else {
                    rest
                };
                m.groups.push(clean(label));
                group = Some(m.groups.len() - 1);
                stack.push(true);
            }
            "end" => match stack.pop() {
                Some(true) => group = None,
                Some(false) => m.events.push(Event::End),
                None => {}
            },
            "loop" | "alt" | "opt" | "par" | "par_over" | "critical" | "break" | "rect" => {
                stack.push(false);
                let kind = if word == "par_over" { "par".to_string() } else { word.clone() };
                let label = if word == "rect" { String::new() } else { clean(rest) };
                m.events.push(Event::Start { kind, label });
            }
            "else" | "and" | "option" => m.events.push(Event::Section { label: clean(rest) }),
            "activate" => {
                let p = m.ensure(&clean(rest));
                m.events.push(Event::Activate(p));
            }
            "deactivate" => {
                let p = m.ensure(&clean(rest));
                m.events.push(Event::Deactivate(p));
            }
            "note" => {
                if let Some(e) = note(&mut m, rest) {
                    m.events.push(e);
                }
            }
            _ => {
                if let Some(e) = message(&mut m, line) {
                    m.events.push(e);
                }
            }
        }
    }
    // Blocks left open end with the diagram.
    for open in stack {
        if !open {
            m.events.push(Event::End);
        }
    }
    m
}

/// `A`, `A as Label`, `A@{...}`: the participant, added or relabeled.
fn declare(m: &mut Model, decl: &str, actor: bool, group: Option<usize>) -> usize {
    let mut decl = decl;
    let mut actor = actor;
    if let Some(at) = decl.find("@{") {
        actor |= decl[at..].contains("actor");
        decl = &decl[..at];
    }
    let lower = decl.to_ascii_lowercase();
    let (id, label) = match lower.find(" as ") {
        Some(i) => (&decl[..i], &decl[i + 4..]),
        None => (decl, decl),
    };
    let (id, label) = (clean(id), clean(label));
    let p = m.ensure(&id);
    let part = &mut m.participants[p];
    part.label = label.split('\n').map(str::to_string).collect();
    part.actor = actor;
    if group.is_some() {
        part.group = group;
    }
    p
}

/// `right of A: text`, `over A,B: text`.
fn note(m: &mut Model, rest: &str) -> Option<Event> {
    let colon = rest.find(':')?;
    let place = rest[..colon].trim();
    let text = clean(&rest[colon + 1..]);
    let lower = place.to_ascii_lowercase();
    let (place, targets) = if lower.starts_with("left of") {
        (Place::Left, &place[7..])
    } else if lower.starts_with("right of") {
        (Place::Right, &place[8..])
    } else if lower.starts_with("over") {
        (Place::Over, &place[4..])
    } else {
        return None;
    };
    let ids: Vec<String> = targets.split(',').map(clean).filter(|s| !s.is_empty()).collect();
    let a = m.ensure(ids.first()?);
    let b = m.ensure(ids.last()?);
    Some(Event::Note { place, a, b, text })
}

/// `A->>+B: text` and the other arrows.
fn message(m: &mut Model, line: &str) -> Option<Event> {
    let colon = line.find(':').unwrap_or(line.len());
    let head_part = &line[..colon];
    let (i, arrow) = head_part
        .char_indices()
        .skip(1)
        .find_map(|(i, _)| ARROWS.iter().find(|a| head_part[i..].starts_with(**a)).map(|a| (i, *a)))?;
    let from = clean(&head_part[..i]);
    let mut rhs = head_part[i + arrow.len()..].trim();
    let (mut activate, mut deactivate) = (false, false);
    if let Some(r) = rhs.strip_prefix('+') {
        activate = true;
        rhs = r;
    } else if let Some(r) = rhs.strip_prefix('-') {
        deactivate = true;
        rhs = r;
    }
    let to = clean(rhs);
    if from.is_empty() || to.is_empty() {
        return None;
    }
    let text = if colon < line.len() { clean(&line[colon + 1..]) } else { String::new() };
    let head = if arrow.ends_with(">>") {
        Head::Arrow
    } else if arrow.ends_with('x') {
        Head::Cross
    } else if arrow.ends_with(')') {
        Head::Open
    } else {
        Head::None
    };
    let (from, to) = (m.ensure(&from), m.ensure(&to));
    Some(Event::Message { from, to, text, dashed: arrow.contains("--"), head, both: arrow.starts_with("<<"), activate, deactivate })
}

/// Text as shown: `<br>` as a line break, quotes taken off, entity codes such as `#59;` as
/// their character.
fn clean(s: &str) -> String {
    let s = s.trim();
    let lower = s.to_ascii_lowercase();
    let mut out = String::new();
    let mut i = 0;
    while i < s.len() {
        if lower[i..].starts_with("<br")
            && let Some(close) = lower[i..].find('>')
            && lower[i + 3..i + close].chars().all(|c| c == ' ' || c == '/')
        {
            out.push('\n');
            i += close + 1;
            continue;
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    let t = out.trim();
    let t = if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') { &t[1..t.len() - 1] } else { t };
    entities(t)
}

/// `#59;` and `#quot;` as the characters they stand for.
fn entities(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(at) = rest.find('#') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let code = after.find(';').filter(|&e| e > 0 && e <= 8 && after[..e].chars().all(|c| c.is_ascii_alphanumeric()));
        let ch = code.and_then(|e| {
            let name = &after[..e];
            match name.parse::<u32>() {
                Ok(n) => char::from_u32(n).filter(|c| !c.is_control()),
                Err(_) => match name {
                    "quot" => Some('"'),
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "nbsp" => Some(' '),
                    "apos" => Some('\''),
                    "semi" => Some(';'),
                    "colon" => Some(':'),
                    "num" => Some('#'),
                    _ => None,
                },
            }
        });
        match (code, ch) {
            (Some(e), Some(c)) => {
                out.push(c);
                rest = &after[e + 1..];
            }
            _ => {
                out.push('#');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Text broken into lines of at most `max` columns, at spaces when it can.
fn wrap(text: &str, max: usize) -> Vec<String> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    let max = max.max(4);
    let mut out = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split(' ').filter(|w| !w.is_empty()) {
            let mut word = word.to_string();
            loop {
                let (lw, ww) = (text_width(&line), text_width(&word));
                if line.is_empty() && ww <= max {
                    line = word;
                    break;
                } else if line.is_empty() {
                    // A word longer than a line is cut.
                    let mut cut = 0;
                    let mut used = 0;
                    for (i, c) in word.char_indices() {
                        let cw = text_width(c.encode_utf8(&mut [0; 4]));
                        if used + cw > max {
                            break;
                        }
                        used += cw;
                        cut = i + c.len_utf8();
                    }
                    out.push(word[..cut].to_string());
                    word = word[cut..].to_string();
                } else if lw + 1 + ww <= max {
                    line.push(' ');
                    line.push_str(&word);
                    break;
                } else {
                    out.push(std::mem::take(&mut line));
                }
            }
        }
        out.push(line);
    }
    out
}

/// Something to draw, at columns that may be left of zero until the whole is placed.
enum Prim {
    Line((isize, isize), (isize, isize), Stroke, Style),
    Path(Vec<(isize, isize)>, Stroke, bool, Style),
    Rect(isize, isize, isize, isize, Stroke, bool, Style),
    Clear(isize, isize, isize, isize),
    Text(isize, isize, String, Style),
}

// Layers, drawn in this order: boxes first so the lifelines join their borders, text last
// so it sits on top of the lines.
const BOXES: u8 = 0;
const LIFELINES: u8 = 1;
const FRAMES: u8 = 2;
const ARROWS_LAYER: u8 = 3;
const TEXT: u8 = 4;

#[derive(Default)]
struct Out(Vec<(u8, Prim)>);

impl Out {
    fn put(&mut self, layer: u8, p: Prim) {
        self.0.push((layer, p));
    }

    fn text(&mut self, x: isize, y: isize, s: &str, style: Style) {
        self.put(TEXT, Prim::Text(x, y, s.to_string(), style));
    }

    /// The columns from the leftmost to the rightmost drawn cell.
    fn span(&self) -> (isize, isize) {
        let mut lo = isize::MAX;
        let mut hi = isize::MIN;
        for (_, p) in &self.0 {
            let (a, b) = match p {
                Prim::Line((x0, _), (x1, _), ..) => (*x0.min(x1), *x0.max(x1)),
                Prim::Path(pts, ..) => (pts.iter().map(|p| p.0).min().unwrap_or(0), pts.iter().map(|p| p.0).max().unwrap_or(0)),
                Prim::Rect(x, _, w, ..) | Prim::Clear(x, _, w, _) => (*x, x + w - 1),
                Prim::Text(x, _, s, _) => (*x, x + text_width(s) as isize - 1),
            };
            lo = lo.min(a);
            hi = hi.max(b);
        }
        if lo > hi { (0, 0) } else { (lo, hi) }
    }

    fn width(&self) -> usize {
        let (lo, hi) = self.span();
        (hi - lo + 1) as usize
    }

    fn draw(mut self) -> Canvas {
        self.0.sort_by_key(|(layer, _)| *layer);
        let shift = -self.span().0;
        let at = |x: isize| (x + shift).max(0) as usize;
        let row = |y: isize| y.max(0) as usize;
        let mut c = Canvas::new();
        for (_, p) in self.0 {
            match p {
                Prim::Line((x0, y0), (x1, y1), stroke, style) => c.line((at(x0), row(y0)), (at(x1), row(y1)), stroke, false, style),
                Prim::Path(pts, stroke, round, style) => {
                    let pts: Vec<(usize, usize)> = pts.iter().map(|&(x, y)| (at(x), row(y))).collect();
                    c.path(&pts, stroke, round, style);
                }
                Prim::Rect(x, y, w, h, stroke, round, style) => c.rect(at(x), row(y), w as usize, h as usize, stroke, round, style),
                Prim::Clear(x, y, w, h) => {
                    if w > 0 && h > 0 {
                        c.clear(at(x), row(y), w as usize, h as usize);
                    }
                }
                Prim::Text(x, y, s, style) => {
                    c.text(at(x), row(y), &s, style);
                }
            }
        }
        c
    }
}

/// A frame's participants and how far its border sits outside their lifelines.
#[derive(Clone, Copy, Default)]
struct Frame {
    lo: usize,
    hi: usize,
    left: isize,
    right: isize,
}

/// A lifeline: where it starts and ends, rows a note covers, and activation changes.
#[derive(Default)]
struct Life {
    start: Option<isize>,
    end: Option<isize>,
    hidden: Vec<(isize, isize)>,
    changes: Vec<(isize, i32)>,
}

fn head_char(head: Head, right: bool) -> Option<&'static str> {
    match (head, right) {
        (Head::None, _) => None,
        (Head::Arrow, true) => Some("▶"),
        (Head::Arrow, false) => Some("◀"),
        (Head::Open, true) => Some("▷"),
        (Head::Open, false) => Some("◁"),
        (Head::Cross, _) => Some("✕"),
    }
}

fn widest(lines: &[String]) -> isize {
    lines.iter().map(|l| text_width(l)).max().unwrap_or(0) as isize
}

/// The diagram laid out with labels wrapped at `wrap_at` columns and `slack` spare columns
/// between neighboring participant boxes.
fn layout(m: &Model, wrap_at: usize, slack: isize) -> Out {
    let n = m.participants.len();
    let widths: Vec<isize> = m.participants.iter().map(|p| widest(&p.label) + 4).collect();
    let left: Vec<isize> = widths.iter().map(|w| (w - 1) / 2).collect();
    let right: Vec<isize> = widths.iter().zip(&left).map(|(w, l)| w - 1 - l).collect();
    let h = m.participants.iter().map(|p| p.label.len()).max().unwrap_or(1) as isize + 2;

    // Each event's text, wrapped, with its number when autonumber is on.
    let mut number: Option<(i64, i64)> = None;
    let texts: Vec<Vec<String>> = m
        .events
        .iter()
        .map(|e| match e {
            Event::Autonumber(on) => {
                number = *on;
                Vec::new()
            }
            Event::Message { text, .. } => match &mut number {
                Some((k, step)) => {
                    let t = format!("{k}. {text}");
                    *k += *step;
                    wrap(t.trim_end(), wrap_at)
                }
                None => wrap(text, wrap_at),
            },
            Event::Note { text, .. } => wrap(text, wrap_at),
            _ => Vec::new(),
        })
        .collect();

    // A created participant's box is drawn at the message that creates it; a destroyed one's
    // lifeline ends at the next message it takes part in.
    let mut creates: HashMap<usize, usize> = HashMap::new();
    let mut destroys: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut deferred: Vec<bool> = vec![false; m.events.len()];
    for (i, e) in m.events.iter().enumerate() {
        let next = m.events[i + 1..].iter().position(|e| matches!(e, Event::Message { .. })).map(|j| i + 1 + j);
        match e {
            Event::Create(p) => {
                if let Some(j) = next
                    && let Event::Message { from, to, .. } = &m.events[j]
                    && to == p
                    && from != p
                {
                    creates.insert(j, *p);
                    deferred[i] = true;
                }
            }
            Event::Destroy(p) => {
                let j = m.events[i + 1..]
                    .iter()
                    .position(|e| matches!(e, Event::Message { from, to, .. } if from == p || to == p))
                    .map(|j| i + 1 + j);
                if let Some(j) = j {
                    destroys.entry(j).or_default().push(*p);
                    deferred[i] = true;
                }
            }
            _ => {}
        }
    }

    // How far apart lifelines must be: (a, b, columns from lifeline a to lifeline b).
    let mut need: Vec<(usize, usize, isize)> = Vec::new();
    let grouped = |i: usize| isize::from(m.participants[i].group.is_some());
    // A box of participants is as wide as its label.
    let mut group_extra = vec![0; m.groups.len()];
    for (g, label) in m.groups.iter().enumerate() {
        let members: Vec<usize> = (0..n).filter(|&i| m.participants[i].group == Some(g)).collect();
        let (Some(&first), Some(&last)) = (members.first(), members.last()) else { continue };
        let lw = text_width(label) as isize + 2;
        if first < last {
            need.push((first, last, lw - 1 - left[first] - right[last]));
        } else {
            group_extra[g] = (lw - widths[first] - 1).max(0);
        }
    }
    for i in 0..n.saturating_sub(1) {
        let (g0, g1) = (m.participants[i].group, m.participants[i + 1].group);
        let mut gap = right[i] + left[i + 1] + slack;
        if g0 != g1 {
            gap += 2 * (grouped(i) + grouped(i + 1)) + g0.map_or(0, |g| group_extra[g]);
        }
        need.push((i, i + 1, gap));
    }

    // Frames: the participants their content uses and how far their borders reach.
    let mut frames: Vec<Frame> = Vec::new();
    // Open frames: index, content (participant, columns left, columns right), label width.
    type Content = Vec<(usize, isize, isize)>;
    let mut open: Vec<(usize, Content, isize)> = Vec::new();
    for (i, e) in m.events.iter().enumerate() {
        let lw = widest(&texts[i]);
        let mut items: Vec<(usize, isize, isize)> = Vec::new();
        match e {
            Event::Message { from, to, .. } if from != to => {
                items.push((*from, 0, 0));
                items.push((*to, 0, 0));
                // A created participant's box sits beside the label.
                let created = if creates.get(&i) == Some(to) {
                    items.push((*to, left[*to], right[*to]));
                    if to > from { left[*to] } else { right[*to] }
                } else {
                    0
                };
                need.push(((*from).min(*to), (*from).max(*to), lw + 3 + created));
            }
            Event::Message { from, .. } => {
                let ext = if lw > 0 { 4 + lw } else { 3 };
                items.push((*from, 0, ext));
                need.push((*from, from + 1, ext + 2));
            }
            Event::Note { place, a, b, .. } => {
                let w = lw + 4;
                match place {
                    Place::Right => {
                        items.push((*a, 0, w + 1));
                        need.push((*a, a + 1, w + 3));
                    }
                    Place::Left => {
                        items.push((*a, w + 1, 0));
                        if *a > 0 {
                            need.push((a - 1, *a, w + 3));
                        }
                    }
                    Place::Over if a == b => {
                        let (l, r) = ((w - 1) / 2, w - 1 - (w - 1) / 2);
                        items.push((*a, l, r));
                        if *a > 0 {
                            need.push((a - 1, *a, l + 2));
                        }
                        need.push((*a, a + 1, r + 2));
                    }
                    Place::Over => {
                        let (lo, hi) = ((*a).min(*b), (*a).max(*b));
                        items.push((lo, 2, 0));
                        items.push((hi, 0, 2));
                        need.push((lo, hi, w - 5));
                        if lo > 0 {
                            need.push((lo - 1, lo, 4));
                        }
                        need.push((hi, hi + 1, 4));
                    }
                }
            }
            Event::Activate(p) | Event::Deactivate(p) | Event::Destroy(p) => items.push((*p, 0, 0)),
            Event::Create(p) if !deferred[i] => items.push((*p, left[*p], right[*p])),
            Event::Start { kind, label } => {
                let tw = text_width(kind) as isize + 2 + if label.is_empty() { 0 } else { text_width(label) as isize + 3 };
                open.push((frames.len(), Vec::new(), if kind == "rect" { 0 } else { tw }));
                frames.push(Frame::default());
            }
            Event::Section { label } => {
                if let Some(top) = open.last_mut()
                    && !label.is_empty()
                {
                    top.2 = top.2.max(text_width(label) as isize + 4);
                }
            }
            Event::End => {
                let Some((k, content, tw)) = open.pop() else { continue };
                let lo = content.iter().map(|c| c.0).min().unwrap_or(0);
                let hi = content.iter().map(|c| c.0).max().unwrap_or(n - 1);
                let el = content.iter().filter(|c| c.0 == lo).map(|c| c.1).max().unwrap_or(0);
                let er = content.iter().filter(|c| c.0 == hi).map(|c| c.2).max().unwrap_or(0);
                let fl = el + 2;
                let mut fr = er + 2;
                // The label fits in the top border: ┌─ label ─┐.
                if lo == hi {
                    fr = fr.max(tw + 3 - fl);
                } else {
                    need.push((lo, hi, tw + 3 - fl - fr));
                }
                if lo > 0 {
                    need.push((lo - 1, lo, fl + 2));
                }
                need.push((hi, hi + 1, fr + 2));
                frames[k] = Frame { lo, hi, left: fl, right: fr };
                items.push((lo, fl, 0));
                items.push((hi, 0, fr));
            }
            _ => {}
        }
        if let Some(top) = open.last_mut() {
            top.1.extend(items);
        }
    }

    // Lifeline columns: the narrowest spans settle first, the extra spread evenly.
    let mut gaps: Vec<isize> = vec![0; n.saturating_sub(1)];
    need.retain(|&(a, b, _)| a < b && b < n);
    need.sort_by_key(|&(a, b, _)| b - a);
    for (a, b, v) in need {
        let have: isize = gaps[a..b].iter().sum();
        if have < v {
            let k = (b - a) as isize;
            let extra = v - have;
            for (j, g) in gaps[a..b].iter_mut().enumerate() {
                *g += extra / k + isize::from((j as isize) < extra % k);
            }
        }
    }
    let mut x = vec![0isize; n];
    for i in 1..n {
        x[i] = x[i - 1] + gaps[i - 1];
    }

    let mut out = Out::default();
    let accent = Style::default().fg(theme().accent);
    let line_style = Style::default();
    let head_box = |out: &mut Out, p: usize, y: isize| {
        let part = &m.participants[p];
        let (bx, w) = (x[p] - left[p], widths[p]);
        out.put(BOXES, Prim::Clear(bx + 1, y + 1, w - 2, h - 2));
        out.put(BOXES, Prim::Rect(bx, y, w, h, Stroke::Light, part.actor, Style::default()));
        for (k, l) in part.label.iter().enumerate() {
            let pad = (w - 2 - text_width(l) as isize) / 2;
            out.text(bx + 1 + pad, y + 1 + k as isize, l, Style::default().add_modifier(Modifier::BOLD));
        }
    };

    // With boxes of participants, the heads sit one row down inside their frame.
    let top = isize::from(!m.groups.is_empty());
    let mut life: Vec<Life> = (0..n).map(|_| Life::default()).collect();
    for p in 0..n {
        if !m.participants[p].created {
            head_box(&mut out, p, top);
            life[p].start = Some(top + h - 1);
        }
    }

    let mut y = 2 * top + h;
    // The row of the last arrow, while nothing else has been drawn after it.
    let mut last_arrow: Option<isize> = None;
    // Open frames: border columns, top row, kind, label, dividers.
    type Dividers<'a> = Vec<(isize, &'a str)>;
    let mut drawn: Vec<(isize, isize, isize, &str, &str, Dividers)> = Vec::new();
    let mut next_frame = 0;
    for (i, e) in m.events.iter().enumerate() {
        let prev_arrow = last_arrow.take();
        let t = &texts[i];
        match e {
            Event::Message { from, to, dashed, head, both, activate, deactivate, .. } if from != to => {
                let (from, to) = (*from, *to);
                let (lo, hi) = (from.min(to), from.max(to));
                let (mut a0, mut a1) = (x[lo] + 1, x[hi] - 1);
                let created = creates.get(&i) == Some(&to);
                // The arrow of a message that creates a participant points at the middle of
                // its box, the label just above the arrow and beside the box.
                let r = y + (t.len() as isize).max(if created { h / 2 } else { 0 });
                let label_x = if created && to < from { x[to] + right[to] + 2 } else { x[lo] + 2 };
                for (k, l) in t.iter().enumerate() {
                    out.text(label_x, r - t.len() as isize + k as isize, l, line_style);
                }
                y = r + 1;
                if created {
                    let bt = r - h / 2;
                    head_box(&mut out, to, bt);
                    life[to].start = Some(bt + h - 1);
                    if to > from {
                        a1 = x[to] - left[to] - 1;
                    } else {
                        a0 = x[to] + right[to] + 1;
                    }
                    y = y.max(bt + h);
                }
                let stroke = if *dashed { Stroke::Dashed } else { Stroke::Light };
                out.put(ARROWS_LAYER, Prim::Line((a0, r), (a1, r), stroke, line_style));
                let (at_to, at_from) = if to > from { (a1, a0) } else { (a0, a1) };
                if let Some(c) = head_char(*head, to > from) {
                    out.text(at_to, r, c, line_style);
                }
                if *both && let Some(c) = head_char(*head, to < from) {
                    out.text(at_from, r, c, line_style);
                }
                if *activate {
                    life[to].changes.push((r, 1));
                }
                if *deactivate {
                    life[from].changes.push((r + 1, -1));
                }
                for &p in destroys.get(&i).into_iter().flatten() {
                    out.text(x[p], r + 1, "✕", line_style);
                    life[p].end = Some(r + 1);
                    y = y.max(r + 2);
                }
                last_arrow = Some(r);
            }
            Event::Message { from, dashed, head, both, activate, deactivate, .. } => {
                let p = *from;
                let k = (t.len() as isize).max(1);
                let (r0, r1) = (y, y + k);
                let stroke = if *dashed { Stroke::Dashed } else { Stroke::Light };
                let px = x[p];
                out.put(ARROWS_LAYER, Prim::Path(vec![(px + 1, r0), (px + 3, r0), (px + 3, r1), (px + 1, r1)], stroke, true, line_style));
                if let Some(c) = head_char(*head, false) {
                    out.text(px + 1, r1, c, line_style);
                }
                if *both && let Some(c) = head_char(*head, false) {
                    out.text(px + 1, r0, c, line_style);
                }
                for (j, l) in t.iter().enumerate() {
                    out.text(px + 5, r0 + j as isize, l, line_style);
                }
                if *activate {
                    life[p].changes.push((r1, 1));
                }
                if *deactivate {
                    life[p].changes.push((r1 + 1, -1));
                }
                y = r1 + 1;
                for &q in destroys.get(&i).into_iter().flatten() {
                    out.text(x[q], r1 + 1, "✕", line_style);
                    life[q].end = Some(r1 + 1);
                    y = r1 + 2;
                }
                last_arrow = Some(r1);
            }
            Event::Note { place, a, b, .. } => {
                let w = widest(t) + 4;
                let nh = (t.len() as isize).max(1) + 2;
                let (l, r) = match place {
                    Place::Right => (x[*a] + 2, x[*a] + 1 + w),
                    Place::Left => (x[*a] - 1 - w, x[*a] - 2),
                    Place::Over if a == b => {
                        let l = x[*a] - (w - 1) / 2;
                        (l, l + w - 1)
                    }
                    Place::Over => {
                        let (l, r) = (x[(*a).min(*b)] - 2, x[(*a).max(*b)] + 2);
                        let extra = (w - (r - l + 1)).max(0);
                        (l - extra / 2, r + extra - extra / 2)
                    }
                };
                out.put(BOXES, Prim::Clear(l + 1, y + 1, r - l - 1, nh - 2));
                out.put(BOXES, Prim::Rect(l, y, r - l + 1, nh, Stroke::Light, false, dim()));
                for (j, s) in t.iter().enumerate() {
                    out.text(l + 2, y + 1 + j as isize, s, accent);
                }
                for p in 0..n {
                    if l < x[p] && x[p] < r {
                        life[p].hidden.push((y + 1, y + nh - 2));
                    }
                }
                y += nh;
            }
            Event::Activate(p) => {
                life[*p].changes.push((prev_arrow.unwrap_or(y), 1));
                last_arrow = prev_arrow;
            }
            Event::Deactivate(p) => {
                life[*p].changes.push((prev_arrow.map_or(y, |r| r + 1), -1));
                last_arrow = prev_arrow;
            }
            Event::Start { kind, label } => {
                let f = frames.get(next_frame).copied().unwrap_or_default();
                next_frame += 1;
                drawn.push((x[f.lo] - f.left, x[f.hi] + f.right, y, kind, label, Vec::new()));
                y += 1;
            }
            Event::Section { label } => {
                if let Some(f) = drawn.last_mut() {
                    f.5.push((y, label));
                    y += 1;
                }
            }
            Event::End => {
                let Some((l, r, t0, kind, label, sections)) = drawn.pop() else { continue };
                out.put(FRAMES, Prim::Rect(l, t0, r - l + 1, y - t0 + 1, Stroke::Light, kind == "rect", dim()));
                if kind != "rect" {
                    let k = format!(" {kind} ");
                    let after = out_text_end(l + 2, &k);
                    out.text(l + 2, t0, &k, accent.add_modifier(Modifier::BOLD));
                    if !label.is_empty() {
                        out.text(after, t0, &format!("[{label}] "), accent);
                    }
                }
                for (sy, sl) in sections {
                    out.put(FRAMES, Prim::Line((l, sy), (r, sy), Stroke::Dashed, dim()));
                    if !sl.is_empty() {
                        out.text(l + 2, sy, &format!(" [{sl}] "), accent);
                    }
                }
                y += 1;
            }
            Event::Create(p) if !deferred[i] => {
                head_box(&mut out, *p, y);
                life[*p].start = Some(y + h - 1);
                y += h;
            }
            Event::Destroy(p) if !deferred[i] => {
                out.text(x[*p], y, "✕", line_style);
                life[*p].end = Some(y);
                y += 1;
            }
            _ => last_arrow = prev_arrow,
        }
    }

    // Participant boxes again at the bottom, for those still there.
    let tail = y + top;
    for (p, l) in life.iter().enumerate() {
        if l.end.is_none() {
            head_box(&mut out, p, tail);
        }
    }

    // Lifelines, heavier while active: one level heavy, two or more doubled. Drawn from the
    // bottom up so each cell takes the stroke of its own row.
    for (p, l) in life.iter_mut().enumerate() {
        let Some(start) = l.start else { continue };
        let end = l.end.unwrap_or(tail);
        l.changes.sort_by_key(|c| c.0);
        let mut level = Vec::new();
        let (mut cur, mut k) = (0i32, 0);
        for row in start..=end {
            while k < l.changes.len() && l.changes[k].0 <= row {
                cur = (cur + l.changes[k].1).max(0);
                k += 1;
            }
            level.push(cur);
        }
        let hidden = |row: isize| l.hidden.iter().any(|&(a, b)| a <= row && row <= b);
        for row in (start..end).rev() {
            if hidden(row) || hidden(row + 1) {
                continue;
            }
            let stroke = match level[(row - start) as usize] {
                0 => Stroke::Light,
                1 => Stroke::Heavy,
                _ => Stroke::Double,
            };
            out.put(LIFELINES, Prim::Line((x[p], row), (x[p], row + 1), stroke, dim()));
        }
    }

    // Boxes of participants: a frame around their heads, at the top and at the bottom.
    for (g, label) in m.groups.iter().enumerate() {
        let members: Vec<usize> = (0..n).filter(|&i| m.participants[i].group == Some(g)).collect();
        let (Some(&first), Some(&last)) = (members.first(), members.last()) else { continue };
        let l = x[first] - left[first] - 2;
        let r = x[last] + right[last] + 2 + group_extra[g];
        out.put(FRAMES, Prim::Rect(l, 0, r - l + 1, h + 2, Stroke::Light, false, dim()));
        out.put(FRAMES, Prim::Rect(l, tail - 1, r - l + 1, h + 2, Stroke::Light, false, dim()));
        if !label.is_empty() {
            out.text(l + 2, 0, &format!(" {label} "), accent);
        }
    }
    out
}

fn out_text_end(x: isize, s: &str) -> isize {
    x + text_width(s) as isize
}

/// The sequence diagram in `src`, fitted to `width` columns by tightening the gaps between
/// lifelines and wrapping labels shorter; a diagram that still needs more stays wider.
pub fn render(src: &str, width: usize) -> Result<Vec<Line<'static>>, String> {
    let m = parse(src);
    if m.participants.is_empty() {
        return Err("no participants or messages".into());
    }
    let tries = [(40, 6), (40, 4), (40, 2), (30, 2), (24, 2), (16, 2)];
    let mut best: Option<Out> = None;
    for (wrap_at, slack) in tries {
        let out = layout(&m, wrap_at, slack);
        let fits = out.width() <= width;
        if fits || best.as_ref().is_none_or(|b| out.width() < b.width()) {
            best = Some(out);
        }
        if fits {
            break;
        }
    }
    let mut lines = best.map(|b| b.draw().lines()).unwrap_or_default();
    if let Some(title) = &m.title {
        lines.insert(0, Line::styled(title.clone(), Style::default().fg(theme().strong).add_modifier(Modifier::BOLD)));
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(src: &str, width: usize) -> Vec<String> {
        render(src, width).unwrap().iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn two_participants_and_a_reply() {
        assert_eq!(
            plain("sequenceDiagram\nA->>B: hi\nB-->>A: ok", 80),
            [
                "┌───┐     ┌───┐",
                "│ A │     │ B │",
                "└─┬─┘     └─┬─┘",
                "  │ hi      │",
                "  │────────▶│",
                "  │ ok      │",
                "  │◀╌╌╌╌╌╌╌╌│",
                "┌─┴─┐     ┌─┴─┐",
                "│ A │     │ B │",
                "└───┘     └───┘",
            ]
        );
    }

    #[test]
    fn a_self_message_loops_to_the_right() {
        assert_eq!(
            plain("sequenceDiagram\nparticipant A\nA->>A: think", 80),
            ["┌───┐", "│ A │", "└─┬─┘", "  │──╮ think", "  │◀─╯", "┌─┴─┐", "│ A │", "└───┘"]
        );
    }

    #[test]
    fn a_note_over_two_participants() {
        assert_eq!(
            plain("sequenceDiagram\nA->>B: hi\nNote over A,B: both", 80),
            [
                "┌───┐     ┌───┐",
                "│ A │     │ B │",
                "└─┬─┘     └─┬─┘",
                "  │ hi      │",
                "  │────────▶│",
                "┌─┴─────────┴─┐",
                "│ both        │",
                "└─┬─────────┬─┘",
                "┌─┴─┐     ┌─┴─┐",
                "│ A │     │ B │",
                "└───┘     └───┘",
            ]
        );
    }

    #[test]
    fn an_alt_block_with_else() {
        assert_eq!(
            plain("sequenceDiagram\nalt ok\nA->>B: yes\nelse fail\nA-xB: no\nend", 80),
            [
                "┌───┐     ┌───┐",
                "│ A │     │ B │",
                "└─┬─┘     └─┬─┘",
                "┌─ alt [ok] ┼─┐",
                "│ │ yes     │ │",
                "│ │────────▶│ │",
                "├╌ [fail] ╌╌┼╌┤",
                "│ │ no      │ │",
                "│ │────────✕│ │",
                "└─┼─────────┼─┘",
                "┌─┴─┐     ┌─┴─┐",
                "│ A │     │ B │",
                "└───┘     └───┘",
            ]
        );
    }

    #[test]
    fn activations_draw_a_heavier_lifeline() {
        assert_eq!(
            plain("sequenceDiagram\nA->>+B: go\nB->>+B: self\nB-->>-A: done\ndeactivate B", 80),
            [
                "┌───┐     ┌───┐",
                "│ A │     │ B │",
                "└─┬─┘     └─┬─┘",
                "  │ go      │",
                "  │────────▶┃",
                "  │         ┃──╮ self",
                "  │         ║◀─╯",
                "  │ done    ║",
                "  │◀╌╌╌╌╌╌╌╌║",
                "┌─┴─┐     ┌─┴─┐",
                "│ A │     │ B │",
                "└───┘     └───┘",
            ]
        );
    }

    #[test]
    fn autonumber_puts_numbers_before_labels() {
        assert_eq!(
            plain("sequenceDiagram\nautonumber\nA->>B: one\nB-)A: two", 80),
            [
                "┌───┐     ┌───┐",
                "│ A │     │ B │",
                "└─┬─┘     └─┬─┘",
                "  │ 1. one  │",
                "  │────────▶│",
                "  │ 2. two  │",
                "  │◁────────│",
                "┌─┴─┐     ┌─┴─┐",
                "│ A │     │ B │",
                "└───┘     └───┘",
            ]
        );
    }

    #[test]
    fn a_narrow_width_tightens_the_gaps() {
        let src = "sequenceDiagram\nparticipant R as Reader\nparticipant A as Newsfeed\nR->>A: POST /posts/{id}/comments {author, body}\nA-->>R: 201";
        assert!(plain(src, 100).iter().all(|l| text_width(l) <= 100));
        assert!(plain(src, 40).iter().all(|l| text_width(l) <= 40));
    }

    #[test]
    fn entity_codes_and_line_breaks() {
        assert_eq!(clean("a#59; b<br/>c #quot;q#quot; #x"), "a; b\nc \"q\" #x");
    }
}
