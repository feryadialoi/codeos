//! Layered layout of boxes and arrows on a text canvas, for the diagrams that are graphs
//! (flowchart, state, class, ER, C4, architecture). Nodes go in ranks along the direction of
//! the arrows (Sugiyama style: cycles turned around, long edges cut into one piece per rank,
//! crossings reduced by the barycenter of neighbors), clusters keep their nodes together and
//! get a frame with a title, and each edge between two ranks gets a track of its own in the
//! gap between them, where its label is written.

use std::collections::HashMap;

use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::canvas::{Canvas, Stroke, spans_width, width as text_width};

/// Which way the arrows go.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Dir {
    #[default]
    Down,
    Up,
    Right,
    Left,
}

impl Dir {
    /// TD, TB, BT, LR, RL as Mermaid writes them.
    pub fn parse(s: &str) -> Option<Dir> {
        match s.to_ascii_uppercase().as_str() {
            "TD" | "TB" => Some(Dir::Down),
            "BT" => Some(Dir::Up),
            "LR" => Some(Dir::Right),
            "RL" => Some(Dir::Left),
            _ => None,
        }
    }

    fn across(self) -> bool {
        matches!(self, Dir::Right | Dir::Left)
    }
}

/// A node's frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Border {
    #[default]
    Square,
    Round,
    Double,
    Dashed,
    /// A square box whose four corners are this character (a decision: ◇).
    Corners(char),
    /// No frame: the text alone (a start or end dot, a label).
    None,
}

/// What an end of an edge looks like.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Head {
    #[default]
    None,
    /// ▶
    Arrow,
    /// ▷ (inheritance, realization)
    Open,
    /// ◆ (composition)
    Diamond,
    /// ◇ (aggregation)
    Hollow,
    /// ○
    Circle,
    /// ✕
    Cross,
}

#[derive(Clone, Default)]
pub struct Node {
    /// The rows inside the box.
    pub lines: Vec<Vec<Span<'static>>>,
    pub border: Border,
    /// The frame's color.
    pub style: Style,
    /// Rows centered (the default) or from the left.
    pub left: bool,
    /// A rule under these rows (class compartments, an entity's name).
    pub rules: Vec<usize>,
    /// The innermost cluster the node is in.
    pub cluster: Option<usize>,
    /// A note: in the same rank as this node, right of it (true) or left, joined by a dashed
    /// line. It has no edges of its own.
    pub beside: Option<(usize, bool)>,
}

impl Node {
    /// A box of plain lines.
    pub fn text(text: &str) -> Node {
        Node { lines: text.lines().map(|l| vec![Span::raw(l.to_string())]).collect(), ..Node::default() }
    }

    /// Columns and rows the node takes, its frame included.
    fn size(&self) -> (usize, usize) {
        let inner = self.lines.iter().map(|l| spans_width(l)).max().unwrap_or(0);
        if self.border == Border::None {
            return (inner.max(1), self.lines.len().max(1));
        }
        (inner + 4, self.lines.len() + self.rules.len() + 2)
    }
}

#[derive(Clone, Default)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub label: String,
    pub stroke: Stroke,
    /// The end at `to`.
    pub head: Head,
    /// The end at `from`.
    pub tail: Head,
    /// Text by the `from` end and by the `to` end (cardinalities).
    pub from_label: String,
    pub to_label: String,
    /// The end meets this cluster's frame instead of the node (an edge to a subgraph or a
    /// composite state). The node is the one inside the frame the layout ranks the edge by:
    /// its first for `to`, its last for `from`.
    pub from_frame: Option<usize>,
    pub to_frame: Option<usize>,
}

#[derive(Clone, Default)]
pub struct Cluster {
    pub title: String,
    pub parent: Option<usize>,
    pub style: Style,
    pub stroke: Stroke,
}

#[derive(Clone, Default)]
pub struct Graph {
    pub dir: Dir,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub clusters: Vec<Cluster>,
    /// Lines and arrows.
    pub style: Style,
    /// Edge labels.
    pub label_style: Style,
}

/// What a node of the layout stands for.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Real(usize),
    /// A point that a long edge passes through, in a rank between its ends.
    Dummy,
    /// The left (or top) and right (or bottom) side of a cluster's frame in one rank.
    Side { cluster: usize, end: bool },
}

#[derive(Clone)]
struct Item {
    kind: Kind,
    rank: usize,
    /// Size along the ranks (rows going down) and along the order in a rank.
    deep: usize,
    wide: usize,
    /// The cluster it sits in: for a frame side, the one around that frame.
    cluster: Option<usize>,
    /// Position along the order in a rank (columns going down).
    at: usize,
    /// Extra room after it (a loop to itself).
    after: usize,
}

/// One piece of an edge, between two items in neighboring ranks.
#[derive(Clone, Copy)]
struct Piece {
    edge: usize,
    upper: usize,
    lower: usize,
    /// The first and last piece of the edge.
    first: bool,
    last: bool,
}

struct Layout {
    items: Vec<Item>,
    ranks: Vec<Vec<usize>>,
    pieces: Vec<Piece>,
    /// Edges drawn the other way round (they closed a cycle, or the graph goes up or left).
    flipped: Vec<bool>,
    loops: Vec<usize>,
    /// By piece: the piece that leads its bundle, for pieces that come into a node as one.
    bundle: Vec<Option<usize>>,
}

/// Three or more edges into the same node, one rank long, with the same label, line and
/// heads and no end labels or frames, come in as one: one port, one track, the label once.
/// By piece, the first piece of its bundle.
fn bundles(g: &Graph, pieces: &[Piece], flipped: &[bool]) -> Vec<Option<usize>> {
    let same = |j: usize, k: usize| {
        let (p, q) = (pieces[j], pieces[k]);
        let (e, f) = (&g.edges[p.edge], &g.edges[q.edge]);
        p.lower == q.lower && e.label == f.label && e.stroke == f.stroke && e.head == f.head && e.tail == f.tail && flipped[p.edge] == flipped[q.edge]
    };
    let can = |k: usize| {
        let (p, e) = (pieces[k], &g.edges[pieces[k].edge]);
        p.first && p.last && p.lower < g.nodes.len() && e.from_label.is_empty() && e.to_label.is_empty() && e.from_frame.is_none() && e.to_frame.is_none()
    };
    let mut out = vec![None; pieces.len()];
    for k in (0..pieces.len()).filter(|&k| can(k)) {
        if out[k].is_some() {
            continue;
        }
        let members: Vec<usize> = (k..pieces.len()).filter(|&j| can(j) && same(j, k)).collect();
        if members.len() >= 3 {
            for j in members {
                out[j] = Some(k);
            }
        }
    }
    out
}

/// The diagram drawn as lines of text.
pub fn draw(g: &Graph) -> Vec<Line<'static>> {
    if g.nodes.is_empty() {
        return Vec::new();
    }
    let mut l = layout(g);
    order(g, &mut l);
    let mut canvas = Canvas::new();
    place_and_draw(g, &mut l, &mut canvas);
    canvas.lines()
}

/// The clusters a cluster is inside, outermost first, itself last.
fn chain(g: &Graph, c: Option<usize>) -> Vec<usize> {
    let mut out = Vec::new();
    let mut at = c;
    while let Some(k) = at {
        if out.contains(&k) {
            break;
        }
        out.push(k);
        at = g.clusters.get(k).and_then(|c| c.parent);
    }
    out.reverse();
    out
}

fn common(g: &Graph, a: Option<usize>, b: Option<usize>) -> Option<usize> {
    let (x, y) = (chain(g, a), chain(g, b));
    x.iter().zip(&y).take_while(|(p, q)| p == q).last().map(|(p, _)| *p)
}

/// Ranks, the pieces of long edges, and the frame sides of clusters.
fn layout(g: &Graph) -> Layout {
    let n = g.nodes.len();
    let up = matches!(g.dir, Dir::Up | Dir::Left);
    // Edges as the layout sees them (a graph going up is laid out going down, reversed).
    let mut flipped = vec![up; g.edges.len()];
    let mut loops = Vec::new();
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (k, e) in g.edges.iter().enumerate() {
        if e.from >= n || e.to >= n {
            continue;
        }
        if e.from == e.to {
            loops.push(k);
            continue;
        }
        let (a, b) = if up { (e.to, e.from) } else { (e.from, e.to) };
        out[a].push(k);
        let _ = b;
    }
    // Cycles: an edge back to a node still on the depth-first path is turned around.
    let ends = |k: usize, flipped: &[bool]| {
        let e = &g.edges[k];
        if flipped[k] { (e.to, e.from) } else { (e.from, e.to) }
    };
    let mut state = vec![0u8; n];
    for start in 0..n {
        if state[start] != 0 {
            continue;
        }
        let mut stack = vec![(start, 0usize)];
        state[start] = 1;
        while let Some(&mut (v, ref mut i)) = stack.last_mut() {
            if *i < out[v].len() {
                let k = out[v][*i];
                *i += 1;
                let (_, b) = ends(k, &flipped);
                match state[b] {
                    0 => {
                        state[b] = 1;
                        stack.push((b, 0));
                    }
                    1 => flipped[k] = !flipped[k],
                    _ => {}
                }
            } else {
                state[v] = 2;
                stack.pop();
            }
        }
    }
    let live: Vec<usize> = (0..g.edges.len()).filter(|k| !loops.contains(k) && g.edges[*k].from < n && g.edges[*k].to < n).collect();
    // Longest path from the sources, then sources pulled down next to what they point at.
    let mut rank = vec![0usize; n];
    for _ in 0..n {
        let mut changed = false;
        for &k in &live {
            let (a, b) = ends(k, &flipped);
            if rank[b] < rank[a] + 1 {
                rank[b] = rank[a] + 1;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let has_in: Vec<bool> = (0..n).map(|v| live.iter().any(|&k| ends(k, &flipped).1 == v)).collect();
    for v in 0..n {
        if !has_in[v] {
            let below = live.iter().filter(|&&k| ends(k, &flipped).0 == v).map(|&k| rank[ends(k, &flipped).1]).min();
            if let Some(b) = below {
                rank[v] = b.saturating_sub(1).max(rank[v]);
            }
        }
    }
    // A note sits in the rank of the node it is beside.
    for v in 0..n {
        if let Some((a, _)) = g.nodes[v].beside
            && a < n
            && a != v
        {
            rank[v] = rank[a];
        }
    }
    let across = g.dir.across();
    let mut items: Vec<Item> = g
        .nodes
        .iter()
        .enumerate()
        .map(|(i, node)| {
            let (w, h) = node.size();
            let (deep, wide) = if across { (w, h) } else { (h, w) };
            Item { kind: Kind::Real(i), rank: rank[i], deep, wide, cluster: node.cluster, at: 0, after: 0 }
        })
        .collect();
    // Room for loops: beside the node going down, under it going across.
    for &k in &loops {
        let v = g.edges[k].from;
        let label = text_width(&g.edges[k].label);
        items[v].after = items[v].after.max(if across { 3 } else { 4 + label });
    }
    let max_rank = rank.iter().copied().max().unwrap_or(0);
    let mut pieces = Vec::new();
    for &k in &live {
        let (a, b) = ends(k, &flipped);
        let cluster = common(g, g.nodes[a].cluster, g.nodes[b].cluster);
        let mut prev = a;
        for r in rank[a] + 1..rank[b] {
            items.push(Item { kind: Kind::Dummy, rank: r, deep: 0, wide: 1, cluster, at: 0, after: 0 });
            let d = items.len() - 1;
            pieces.push(Piece { edge: k, upper: prev, lower: d, first: prev == a, last: false });
            prev = d;
        }
        pieces.push(Piece { edge: k, upper: prev, lower: b, first: prev == a, last: true });
    }
    let bundle = bundles(g, &pieces, &flipped);
    // A side with more lines than room gets longer, so each line has its own row (going
    // across) or column, with a space between. A bundle is one line.
    for (i, it) in items.iter_mut().enumerate().take(n) {
        let ports = |upper: bool| (0..pieces.len()).filter(|&k| if upper { pieces[k].upper == i } else { pieces[k].lower == i && bundle[k].is_none_or(|lead| lead == k) }).count();
        let most = ports(true).max(ports(false));
        it.wide = it.wide.max(2 * most + 1);
    }
    // Going down, a label may sit right of the line into the end of the edge's first piece,
    // which comes in at about the middle: room for it after that item.
    if !across {
        for p in &pieces {
            let w = label_width(&g.edges[p.edge].label);
            if p.first && w > 0 {
                let it = &mut items[p.lower];
                it.after = it.after.max((w + 3).saturating_sub(it.wide / 2));
            }
        }
    }
    // Each cluster's ranks, from its nodes and the clusters in it.
    let mut span: Vec<Option<(usize, usize)>> = vec![None; g.clusters.len()];
    for (i, node) in g.nodes.iter().enumerate() {
        for c in chain(g, node.cluster) {
            let s = span[c].get_or_insert((rank[i], rank[i]));
            *s = (s.0.min(rank[i]), s.1.max(rank[i]));
        }
    }
    for (c, s) in span.iter().enumerate() {
        let Some((lo, hi)) = *s else { continue };
        for r in lo..=hi {
            for end in [false, true] {
                items.push(Item { kind: Kind::Side { cluster: c, end }, rank: r, deep: 0, wide: 1, cluster: g.clusters[c].parent, at: 0, after: 0 });
            }
        }
    }
    let mut ranks = vec![Vec::new(); max_rank + 1];
    for (i, it) in items.iter().enumerate() {
        ranks[it.rank].push(i);
    }
    Layout { items, ranks, pieces, flipped, loops, bundle }
}

/// The order in each rank: few crossings, clusters kept together in their given order.
fn order(g: &Graph, l: &mut Layout) {
    let mut up: Vec<Vec<usize>> = vec![Vec::new(); l.items.len()];
    let mut down: Vec<Vec<usize>> = vec![Vec::new(); l.items.len()];
    for p in &l.pieces {
        down[p.upper].push(p.lower);
        up[p.lower].push(p.upper);
    }
    let mut pos = vec![0.0f64; l.items.len()];
    for rank in &l.ranks {
        for (k, &i) in rank.iter().enumerate() {
            pos[i] = k as f64;
        }
    }
    let mut ranks = l.ranks.clone();
    for rank in ranks.iter_mut() {
        *rank = arrange(g, l, rank, &pos, &|_| None);
        for (k, &i) in rank.iter().enumerate() {
            pos[i] = k as f64;
        }
    }
    let mut best = ranks.clone();
    let mut best_crossings = crossings(l, &best, &pos);
    for sweep in 0..12 {
        let downward = sweep % 2 == 0;
        let seq: Vec<usize> = if downward { (1..ranks.len()).collect() } else { (0..ranks.len().saturating_sub(1)).rev().collect() };
        for r in seq {
            let near = if downward { &up } else { &down };
            let key = |i: usize| {
                let ns = &near[i];
                (!ns.is_empty()).then(|| ns.iter().map(|&n| pos[n]).sum::<f64>() / ns.len() as f64)
            };
            ranks[r] = arrange(g, l, &ranks[r], &pos, &key);
            for (k, &i) in ranks[r].iter().enumerate() {
                pos[i] = k as f64;
            }
        }
        let c = crossings(l, &ranks, &pos);
        if c < best_crossings {
            best_crossings = c;
            best = ranks.clone();
        }
    }
    l.ranks = best;
    // Notes next to the node they are beside.
    for v in 0..g.nodes.len() {
        let Some((a, right)) = g.nodes[v].beside else { continue };
        if a >= g.nodes.len() || a == v || l.items[a].rank != l.items[v].rank {
            continue;
        }
        let rank = &mut l.ranks[l.items[v].rank];
        rank.retain(|&i| i != v);
        let Some(k) = rank.iter().position(|&i| i == a) else { continue };
        rank.insert(if right { k + 1 } else { k }, v);
    }
}

/// The items of one rank sorted by `key` (their position when it has none), nested as their
/// clusters are: a cluster's items stay between its two frame sides, and clusters with the
/// same parent keep the order they were declared in.
fn arrange(g: &Graph, l: &Layout, rank: &[usize], pos: &[f64], key: &dyn Fn(usize) -> Option<f64>) -> Vec<usize> {
    fn group(g: &Graph, l: &Layout, rank: &[usize], within: Option<usize>, pos: &[f64], key: &dyn Fn(usize) -> Option<f64>) -> (Vec<usize>, f64) {
        // Members: items directly in `within`, and the clusters directly in it.
        let mut entries: Vec<(f64, Vec<usize>, Option<usize>)> = Vec::new();
        let mut seen = Vec::new();
        for &i in rank {
            let it = &l.items[i];
            if matches!(it.kind, Kind::Side { .. }) {
                if let Kind::Side { cluster, end: false } = it.kind
                    && g.clusters[cluster].parent == within
                    && !seen.contains(&cluster)
                {
                    seen.push(cluster);
                    let (inner, k) = group(g, l, rank, Some(cluster), pos, key);
                    let left = rank.iter().copied().find(|&j| l.items[j].kind == Kind::Side { cluster, end: false });
                    let right = rank.iter().copied().find(|&j| l.items[j].kind == Kind::Side { cluster, end: true });
                    let mut all: Vec<usize> = left.into_iter().collect();
                    all.extend(inner);
                    all.extend(right);
                    let k = if k.is_nan() { pos[left.unwrap_or(i)] } else { k };
                    entries.push((k, all, Some(cluster)));
                }
                continue;
            }
            if it.cluster == within {
                entries.push((key(i).unwrap_or(pos[i]), vec![i], None));
            }
        }
        entries.sort_by(|a, b| a.0.total_cmp(&b.0));
        // Clusters keep their declared order among the places clusters took.
        let slots: Vec<usize> = entries.iter().enumerate().filter(|(_, e)| e.2.is_some()).map(|(k, _)| k).collect();
        let mut clusters: Vec<(f64, Vec<usize>, Option<usize>)> = slots.iter().map(|&k| entries[k].clone()).collect();
        clusters.sort_by_key(|e| e.2);
        for (slot, c) in slots.into_iter().zip(clusters) {
            entries[slot] = c;
        }
        let keyed: Vec<f64> = entries.iter().map(|e| e.0).collect();
        let mean = if keyed.is_empty() { f64::NAN } else { keyed.iter().sum::<f64>() / keyed.len() as f64 };
        (entries.into_iter().flat_map(|e| e.1).collect(), mean)
    }
    group(g, l, rank, None, pos, key).0
}

fn crossings(l: &Layout, ranks: &[Vec<usize>], _pos: &[f64]) -> usize {
    let mut at = vec![0usize; l.items.len()];
    for rank in ranks {
        for (k, &i) in rank.iter().enumerate() {
            at[i] = k;
        }
    }
    let mut total = 0;
    for r in 0..ranks.len().saturating_sub(1) {
        let ps: Vec<(usize, usize)> = l.pieces.iter().filter(|p| l.items[p.upper].rank == r).map(|p| (at[p.upper], at[p.lower])).collect();
        for a in 0..ps.len() {
            for b in a + 1..ps.len() {
                if (ps[a].0 < ps[b].0 && ps[a].1 > ps[b].1) || (ps[a].0 > ps[b].0 && ps[a].1 < ps[b].1) {
                    total += 1;
                }
            }
        }
    }
    total
}

/// The gap between two neighbors in a rank.
fn sep(g: &Graph, a: &Item, b: &Item) -> usize {
    let base = if g.dir.across() { 1 } else { 3 };
    let gap = match (a.kind, b.kind) {
        // Inside a frame: one space from its side.
        (Kind::Side { end: false, .. }, _) | (_, Kind::Side { end: true, .. }) => 1,
        (Kind::Dummy, Kind::Dummy) => 1,
        _ => base,
    };
    gap + a.after
}

fn place_and_draw(g: &Graph, l: &mut Layout, canvas: &mut Canvas) {
    let n_ranks = l.ranks.len();
    // Pieces by the items they join.
    let mut up: Vec<Vec<usize>> = vec![Vec::new(); l.items.len()];
    let mut down: Vec<Vec<usize>> = vec![Vec::new(); l.items.len()];
    for p in &l.pieces {
        down[p.upper].push(p.lower);
        up[p.lower].push(p.upper);
    }
    // Positions along the order: packed, then moved toward their neighbors' centers a few
    // times, then frames made straight and wide enough for their titles.
    for rank in &l.ranks {
        let mut at = 0;
        for (k, &i) in rank.iter().enumerate() {
            if k > 0 {
                at += sep(g, &l.items[rank[k - 1]], &l.items[i]);
            }
            l.items[i].at = at;
            at += l.items[i].wide;
        }
    }
    // Whole columns, as the ports use, so a box under a box of the same width lines up.
    let center = |it: &Item| (it.at + it.wide / 2) as f64;
    for sweep in 0..8 {
        let seq: Vec<usize> = if sweep % 2 == 0 { (0..n_ranks).collect() } else { (0..n_ranks).rev().collect() };
        for r in seq {
            let rank = l.ranks[r].clone();
            let want: Vec<Option<f64>> = rank
                .iter()
                .map(|&i| {
                    let ns: Vec<usize> = up[i].iter().chain(&down[i]).copied().collect();
                    (!ns.is_empty()).then(|| ns.iter().map(|&n| center(&l.items[n])).sum::<f64>() / ns.len() as f64)
                })
                .collect();
            // Wanted starts, then the least move that keeps the order and the gaps: left to
            // right pushing right, right to left pulling back toward what was wanted.
            let mut start: Vec<f64> = rank
                .iter()
                .zip(&want)
                .map(|(&i, w)| w.map_or(l.items[i].at as f64, |c| c.round() - (l.items[i].wide / 2) as f64))
                .collect();
            for k in 1..rank.len() {
                let min = start[k - 1] + (l.items[rank[k - 1]].wide + sep(g, &l.items[rank[k - 1]], &l.items[rank[k]])) as f64;
                if start[k] < min {
                    start[k] = min;
                }
            }
            for k in (0..rank.len().saturating_sub(1)).rev() {
                let max = start[k + 1] - (l.items[rank[k]].wide + sep(g, &l.items[rank[k]], &l.items[rank[k + 1]])) as f64;
                if start[k] > max {
                    start[k] = max;
                }
            }
            // A start before column 0 moves the whole rank right.
            let shift = -start.iter().copied().fold(0.0, f64::min);
            for (k, &i) in rank.iter().enumerate() {
                l.items[i].at = (start[k] + shift).round() as usize;
            }
            enforce(g, l, &rank);
            hug(g, l, &rank);
        }
    }
    straighten_frames(g, l);
    // The whole drawing starts at column (or row) 0.
    let low = l.items.iter().map(|it| it.at).min().unwrap_or(0);
    for it in l.items.iter_mut() {
        it.at -= low;
    }
    route_and_draw(g, l, canvas);
}

/// Gaps kept in one rank, pushing right.
fn enforce(g: &Graph, l: &mut Layout, rank: &[usize]) {
    for k in 1..rank.len() {
        let (a, b) = (rank[k - 1], rank[k]);
        let min = l.items[a].at + l.items[a].wide + sep(g, &l.items[a], &l.items[b]);
        if l.items[b].at < min {
            l.items[b].at = min;
        }
    }
}

/// Where a frame side would sit next to what it holds in one rank: the left side just
/// before the first item inside, the right side just after the last. None when the frame
/// holds nothing in this rank. Also the least place its outside neighbor allows.
fn hug_at(g: &Graph, l: &Layout, rank: &[usize], k: usize) -> (Option<usize>, usize) {
    let it = &l.items[rank[k]];
    let Kind::Side { cluster, end } = it.kind else { return (None, it.at) };
    let empty = |other: usize| l.items[other].kind == Kind::Side { cluster, end: !end };
    let floor = if k > 0 {
        let p = &l.items[rank[k - 1]];
        p.at + p.wide + sep(g, p, it)
    } else {
        0
    };
    let hug = if end {
        let p = &l.items[rank[k - 1]];
        (!empty(rank[k - 1])).then(|| p.at + p.wide + sep(g, p, it))
    } else {
        rank.get(k + 1).filter(|&&n| !empty(n)).and_then(|&n| {
            let nx = &l.items[n];
            nx.at.checked_sub(sep(g, it, nx) + it.wide)
        })
    };
    (hug, floor)
}

/// Frame sides moved next to what they hold in one rank.
fn hug(g: &Graph, l: &mut Layout, rank: &[usize]) {
    for k in 0..rank.len() {
        let (hug, floor) = hug_at(g, l, rank, k);
        if let Some(h) = hug {
            l.items[rank[k]].at = h.max(floor);
        }
    }
    enforce(g, l, rank);
}

/// A frame's sides at the same place in every rank, as close to what it holds as their
/// neighbors allow, and wide enough for its title.
fn straighten_frames(g: &Graph, l: &mut Layout) {
    let ranks = l.ranks.clone();
    for _ in 0..64 {
        let mut changed = false;
        for c in 0..g.clusters.len() {
            for end in [false, true] {
                let mut hugs = Vec::new();
                let mut floors = Vec::new();
                let mut sides = Vec::new();
                for rank in &ranks {
                    if let Some(k) = rank.iter().position(|&i| l.items[i].kind == Kind::Side { cluster: c, end }) {
                        let (h, f) = hug_at(g, l, rank, k);
                        hugs.extend(h);
                        floors.push(f);
                        sides.push(rank[k]);
                    }
                }
                if sides.is_empty() {
                    continue;
                }
                let floor = floors.iter().copied().max().unwrap_or(0);
                let mut at = if end { hugs.iter().copied().max().unwrap_or(floor) } else { hugs.iter().copied().min().unwrap_or(floor) }.max(floor);
                if end && !g.dir.across() {
                    // Room for "─ title ─" in the top side (going down) of the frame.
                    // The title starts after any line that comes in through the top side
                    // where the title would be.
                    let left = (0..l.items.len()).filter(|&i| l.items[i].kind == Kind::Side { cluster: c, end: false }).map(|i| l.items[i].at).max().unwrap_or(0);
                    let title = text_width(&g.clusters[c].title);
                    let top = sides.iter().map(|&i| l.items[i].rank).min().unwrap_or(0);
                    let mut lines_in: Vec<usize> = l
                        .pieces
                        .iter()
                        .filter(|p| {
                            let (u, w) = (&l.items[p.upper], &l.items[p.lower]);
                            w.rank == top && chain(g, w.cluster).contains(&c) && !chain(g, u.cluster).contains(&c)
                        })
                        .map(|p| l.items[p.lower].at + l.items[p.lower].wide / 2)
                        .collect();
                    lines_in.sort();
                    let mut from = left + 2;
                    for x in lines_in {
                        if x + 1 >= from && x < from + title + 3 {
                            from = x + 2;
                        }
                    }
                    at = at.max(from + title + 3);
                }
                for &i in &sides {
                    if l.items[i].at != at {
                        l.items[i].at = at;
                        changed = true;
                    }
                }
            }
        }
        for rank in &ranks {
            let before: Vec<usize> = rank.iter().map(|&i| l.items[i].at).collect();
            enforce(g, l, rank);
            if rank.iter().zip(before).any(|(&i, b)| l.items[i].at != b) {
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
}

/// Where the ranks go, the tracks of each piece, and everything drawn.
fn route_and_draw(g: &Graph, l: &Layout, canvas: &mut Canvas) {
    let across = g.dir.across();
    let n_ranks = l.ranks.len();
    let line_style = g.style;
    // Each cluster's ranks.
    let mut span: Vec<Option<(usize, usize)>> = vec![None; g.clusters.len()];
    for it in &l.items {
        if let Kind::Side { cluster, .. } = it.kind {
            let s = span[cluster].get_or_insert((it.rank, it.rank));
            *s = (s.0.min(it.rank), s.1.max(it.rank));
        }
    }
    let depth = |c: usize| chain(g, Some(c)).len();
    // Frames that open before rank r (outermost first) and close after it (innermost first).
    let opening = |r: usize| {
        let mut v: Vec<usize> = (0..g.clusters.len()).filter(|&c| span[c].is_some_and(|s| s.0 == r)).collect();
        v.sort_by_key(|&c| depth(c));
        v
    };
    let closing = |r: usize| {
        let mut v: Vec<usize> = (0..g.clusters.len()).filter(|&c| span[c].is_some_and(|s| s.1 == r)).collect();
        v.sort_by_key(|&c| std::cmp::Reverse(depth(c)));
        v
    };
    // Ports: where each piece leaves its upper item and enters its lower one, spread over
    // the side, ordered by where the other end is.
    let mid = |i: usize| l.items[i].at + l.items[i].wide / 2;
    let mut leave: HashMap<usize, usize> = HashMap::new();
    let mut enter: HashMap<usize, usize> = HashMap::new();
    for (i, it) in l.items.iter().enumerate() {
        for (map, leaving) in [(&mut leave, true), (&mut enter, false)] {
            let ps: Vec<usize> = l.pieces.iter().enumerate().filter(|(_, p)| if leaving { p.upper == i } else { p.lower == i }).map(|(k, _)| k).collect();
            // One port per piece, or per bundle coming in, ordered by where the other ends
            // are (a bundle's middle one).
            let slot = |k: usize| if leaving { k } else { l.bundle[k].unwrap_or(k) };
            let other = |k: usize| mid(if leaving { l.pieces[k].lower } else { l.pieces[k].upper });
            let mut slots: Vec<(usize, usize)> = Vec::new();
            for &k in &ps {
                if !slots.iter().any(|&(s, _)| s == slot(k)) {
                    let mut ends: Vec<usize> = ps.iter().filter(|&&j| slot(j) == slot(k)).map(|&j| other(j)).collect();
                    ends.sort_unstable();
                    slots.push((slot(k), ends[ends.len() / 2]));
                }
            }
            slots.sort_by_key(|&(_, at)| at);
            let n = slots.len();
            for k in ps {
                let j = slots.iter().position(|&(s, _)| s == slot(k)).unwrap_or(0);
                let at = if it.kind == Kind::Dummy || n == 1 {
                    mid(i)
                } else {
                    // Inside the frame, never on a corner.
                    let room = it.wide.saturating_sub(2).max(1);
                    it.at + 1 + (j * 2 + 1) * room / (2 * n)
                };
                map.insert(k, at);
            }
        }
    }
    // Tracks in each gap: a piece that bends gets a row (a column going across) where it runs
    // sideways and its label sits; pieces whose spans do not overlap share one.
    // A bundle's label is its lead's.
    let label_of = |k: usize| -> &str {
        let p = l.pieces[k];
        if p.first && l.bundle[k].is_none_or(|lead| lead == k) { &g.edges[p.edge].label } else { "" }
    };
    // The pieces that share a track with `k`: its bundle, or itself.
    let members = |k: usize| -> Vec<usize> {
        match l.bundle[k] {
            Some(lead) => (0..l.pieces.len()).filter(|&j| l.bundle[j] == Some(lead)).collect(),
            None => vec![k],
        }
    };
    let mut tracks: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n_ranks];
    let mut track_of: HashMap<usize, usize> = HashMap::new();
    // Going down, a label that does not fit on its piece's track sits beside the line into
    // the lower item, in a row of labels above the arrows: right of the line, or left when
    // another line or label is in the way, and a row further up when both are. The column
    // it starts at and its row up from the arrow, by piece.
    let mut beside: HashMap<usize, (usize, usize)> = HashMap::new();
    // A track cut by frame sides: the stretch its label sits in, by piece.
    let mut on_track: HashMap<usize, (usize, usize)> = HashMap::new();
    let mut label_room = vec![0usize; n_ranks];
    for r in 0..n_ranks.saturating_sub(1) {
        let mut ps: Vec<(usize, usize, usize)> = Vec::new();
        let into: Vec<usize> = (0..l.pieces.len()).filter(|&k| l.items[l.pieces[k].upper].rank == r).collect();
        // Lines in the row of labels: the ones into the next rank, and frame sides.
        let lines_at: Vec<usize> = into
            .iter()
            .map(|k| enter[k])
            .chain(l.ranks[r + 1].iter().filter(|&&i| matches!(l.items[i].kind, Kind::Side { .. })).map(|&i| l.items[i].at))
            .collect();
        // Frame sides the tracks of this gap cross: frames in both ranks.
        let through: Vec<usize> = l.ranks[r + 1]
            .iter()
            .filter(|&&i| matches!(l.items[i].kind, Kind::Side { .. }) && l.ranks[r].iter().any(|&j| l.items[j].kind == l.items[i].kind))
            .map(|&i| l.items[i].at)
            .collect();
        let mut taken: Vec<(usize, usize, usize, usize)> = Vec::new();
        for &k in &into {
            let (a, b) = (leave[&k], enter[&k]);
            let label = label_width(label_of(k));
            let rows = label_of(k).lines().count();
            let (lo, hi) = (a.min(b), a.max(b));
            // The longest stretch of the track between frame sides, for its label.
            let mut cuts: Vec<usize> = through.iter().copied().filter(|&c| c > lo && c < hi).collect();
            cuts.push(hi);
            let mut stretch = (lo, lo);
            let mut s = lo;
            for c in cuts {
                if c - s > stretch.1 - stretch.0 {
                    stretch = (s, c);
                }
                s = c;
            }
            if label > 0 && stretch != (lo, hi) {
                on_track.insert(k, stretch);
            }
            if !across && label > 0 && (a == b || stretch.1 - stretch.0 < label + 6 || rows > 1) {
                // Rows counted up from the arrow: a label that meets another one in its rows
                // goes a row further up.
                let free = |(x0, x1): (usize, usize), row: usize, taken: &[(usize, usize, usize, usize)]| {
                    !lines_at.iter().any(|&c| c != b && c + 1 >= x0 && c <= x1)
                        && !taken.iter().any(|&(t0, t1, r0, r1)| t0 <= x1 + 1 && x0 <= t1 + 1 && r0 < row + rows && row < r1)
                };
                let right = (b + 2, b + 1 + label);
                let left = (b.saturating_sub(label + 1), b.saturating_sub(2));
                let (at, row) = (0..4)
                    .find_map(|row| {
                        if free(right, row, &taken) {
                            Some((right, row))
                        } else if b >= label + 2 && free(left, row, &taken) {
                            Some((left, row))
                        } else {
                            None
                        }
                    })
                    .unwrap_or((right, 0));
                taken.push((at.0, at.1, row, row + rows));
                beside.insert(k, (at.0, row));
                label_room[r + 1] = label_room[r + 1].max(row + rows);
                if a == b {
                    continue;
                }
            }
            if a == b {
                continue;
            }
            ps.push((lo, hi, k));
        }
        ps.sort();
        // The order of the tracks, nearest the upper rank first. A piece on a track above
        // another crosses it where the other's line from the upper rank passes its track, and
        // where its own line down to the lower rank passes the other's track; of two pieces,
        // the one that crosses less goes above.
        let span_of = |k: usize| members(k).into_iter().fold((usize::MAX, 0), |(lo, hi), j| (lo.min(leave[&j]).min(enter[&j]), hi.max(leave[&j]).max(enter[&j])));
        let inside = |x: usize, (lo, hi): (usize, usize)| x > lo && x < hi;
        let cost = |p: usize, q: usize| usize::from(inside(leave[&q], span_of(p))) + usize::from(inside(enter[&p], span_of(q)));
        let mut seq: Vec<usize> = ps.iter().map(|&(_, _, k)| k).collect();
        for _ in 0..seq.len() * seq.len() {
            let mut moved = false;
            'pairs: for i in 0..seq.len() {
                for j in i + 1..seq.len() {
                    if cost(seq[j], seq[i]) < cost(seq[i], seq[j]) {
                        let k = seq.remove(j);
                        seq.insert(i, k);
                        moved = true;
                        break 'pairs;
                    }
                }
            }
            if !moved {
                break;
            }
        }
        // Rows in that order: a piece goes below every earlier one it would touch, and shares
        // a row with the ones it does not.
        // A bundle takes one row, its whole span.
        let mut row_of: Vec<(usize, (usize, usize))> = Vec::new();
        let mut bundle_row: HashMap<usize, usize> = HashMap::new();
        for &k in &seq {
            if let Some(&t) = l.bundle[k].and_then(|lead| bundle_row.get(&lead)) {
                track_of.insert(k, t);
                continue;
            }
            let (lo, hi) = span_of(k);
            let t = row_of.iter().filter(|(_, (l0, h0))| lo <= h0 + 1 && *l0 <= hi + 1).map(|(t, _)| t + 1).max().unwrap_or(0);
            row_of.push((t, (lo, hi)));
            track_of.insert(k, t);
            if let Some(lead) = l.bundle[k] {
                bundle_row.insert(lead, t);
            }
        }
        let n_rows = row_of.iter().map(|(t, _)| t + 1).max().unwrap_or(0);
        tracks[r] = vec![(0, 0); n_rows];
    }
    // Going across, each piece's text sits on one row above its line: the label and the end
    // label of the lower end in front of the lower item, the end label of the upper end just
    // after the upper item's frames. Room for both, in columns.
    let ends_of = |k: usize| {
        let p = l.pieces[k];
        let e = &g.edges[p.edge];
        let (top, bottom) = if l.flipped[p.edge] { (&e.to_label, &e.from_label) } else { (&e.from_label, &e.to_label) };
        (if p.first { top.as_str() } else { "" }, if p.last { bottom.as_str() } else { "" })
    };
    let across_label = |k: usize| label_of(k).lines().collect::<Vec<_>>().join(" ");
    let mut end_room = vec![0usize; n_ranks];
    if across {
        for (k, p) in l.pieces.iter().enumerate() {
            let r = l.items[p.lower].rank;
            let (top, bottom) = ends_of(k);
            let (lw, bw) = (text_width(&across_label(k)), text_width(bottom));
            let front = lw + bw + if lw > 0 && bw > 0 { 2 } else { 0 };
            label_room[r] = label_room[r].max(if front > 0 { front + 2 } else { 0 });
            if !top.is_empty() {
                end_room[r] = end_room[r].max(text_width(top) + 2);
            }
        }
    }
    // Where each rank starts along the ranks, and the gap layout before it:
    // [stub][frames closing][upper end labels][tracks][frames opening][labels][arrow].
    // Going across, a frame keeps a column of space from what it holds.
    let pad = usize::from(across);
    let mut start = vec![0usize; n_ranks];
    let mut deep = vec![0usize; n_ranks];
    // Per rank: where its tracks, opening frames, stub and upper end labels are.
    let mut gap_at = vec![(0usize, 0usize, 0usize, 0usize); n_ranks];
    let mut at = opening(0).len();
    if at > 0 {
        at += pad;
    }
    for r in 0..n_ranks {
        deep[r] = l.ranks[r].iter().map(|&i| l.items[i].deep).max().unwrap_or(1).max(1);
        if r > 0 {
            let stub = at;
            let closes = closing(r - 1).len();
            let t = tracks[r - 1].len();
            let opens = opening(r).len();
            let ends_at = stub + 1 + closes;
            let tracks_at = ends_at + end_room[r];
            let opens_at = tracks_at + t;
            at = opens_at + opens + label_room[r] + 1;
            gap_at[r] = (tracks_at, opens_at, stub, ends_at);
        }
        start[r] = at;
        at += deep[r];
    }
    // (along the ranks, along the order) to (x, y).
    let xy = |rank_pos: usize, order_pos: usize| if across { (rank_pos, order_pos) } else { (order_pos, rank_pos) };
    // Frames; their titles are written last, so they keep off the lines that cross the frame.
    let mut titles: Vec<(usize, usize, usize, usize)> = Vec::new();
    // Each frame's top and bottom side along the ranks.
    let mut frame_at: Vec<Option<(usize, usize)>> = vec![None; g.clusters.len()];
    for (c, s) in span.iter().enumerate() {
        let Some((lo, hi)) = *s else { continue };
        let side = |end: bool| l.items.iter().find(|it| it.kind == Kind::Side { cluster: c, end }).map_or(0, |it| it.at);
        let (a, b) = (side(false), side(true));
        let open_at = if lo == 0 {
            opening(0).iter().position(|&x| x == c).unwrap_or(0)
        } else {
            gap_at[lo].1 + opening(lo).iter().position(|&x| x == c).unwrap_or(0)
        };
        let close_at = if hi + 1 < n_ranks {
            gap_at[hi + 1].2 + 1 + closing(hi).iter().position(|&x| x == c).unwrap_or(0)
        } else {
            start[hi] + deep[hi] + pad + closing(hi).iter().position(|&x| x == c).unwrap_or(0)
        };
        frame_at[c] = Some((open_at, close_at));
        let cl = &g.clusters[c];
        let (x0, y0) = xy(open_at, a);
        let (x1, y1) = xy(close_at, b);
        canvas.rect(x0, y0, x1 - x0 + 1, y1 - y0 + 1, cl.stroke, true, cl.style);
        titles.push((x0, x1, y0, c));
    }
    // Nodes, as long as their item: a side with many lines may have grown.
    let size = |it: &Item| if across { (it.deep, it.wide) } else { (it.wide, it.deep) };
    for it in &l.items {
        let Kind::Real(v) = it.kind else { continue };
        let (x, y) = xy(start[it.rank], it.at);
        let (w, h) = size(it);
        draw_node(canvas, &g.nodes[v], x, y, w, h);
    }
    // Notes joined to the node they are beside, by a dashed line across the gap between.
    for v in 0..g.nodes.len() {
        let Some((a, _)) = g.nodes[v].beside else { continue };
        if a >= g.nodes.len() || a == v || l.items[a].rank != l.items[v].rank {
            continue;
        }
        let (ia, iv) = (&l.items[a], &l.items[v]);
        let (first, second) = if ia.at < iv.at { (ia, iv) } else { (iv, ia) };
        let along = start[ia.rank] + ia.deep.min(iv.deep).saturating_sub(1) / 2;
        canvas.line(xy(along, first.at + first.wide - 1), xy(along, second.at), Stroke::Dashed, true, line_style);
    }
    // Pieces.
    let rank_end = |i: usize| start[l.items[i].rank] + if matches!(l.items[i].kind, Kind::Real(_)) { l.items[i].deep } else { deep[l.items[i].rank] };
    for p in &l.pieces {
        // A long edge passes straight through the ranks between its ends.
        let it = &l.items[p.lower];
        if it.kind != Kind::Dummy {
            continue;
        }
        let r = it.rank;
        let (x0, y0) = xy(start[r], it.at);
        let (x1, y1) = xy(start[r] + deep[r].saturating_sub(1), it.at);
        canvas.line((x0, y0), (x1, y1), g.edges[p.edge].stroke, true, line_style);
    }
    let mut labels: Vec<(usize, usize, String)> = Vec::new();
    for (k, p) in l.pieces.iter().enumerate() {
        let e = &g.edges[p.edge];
        let r = l.items[p.lower].rank;
        let (a, b) = (leave[&k], enter[&k]);
        // Along the ranks: from the upper item's last row (its frame, so the line joins it)
        // to just before the lower one.
        // An end at a frame: the line stops in the frame's side, and the head, if any, sits
        // in the side.
        let flipped = l.flipped[p.edge];
        let (top_frame, bottom_frame) = if flipped { (e.to_frame, e.from_frame) } else { (e.from_frame, e.to_frame) };
        let top_frame = top_frame.filter(|&c| p.first && span.get(c).copied().flatten().is_some_and(|s| s.1 == l.items[p.upper].rank)).and_then(|c| frame_at[c]);
        let bottom_frame = bottom_frame.filter(|&c| p.last && span.get(c).copied().flatten().is_some_and(|s| s.0 == r)).and_then(|c| frame_at[c]);
        let from = top_frame.map_or(rank_end(p.upper) - 1, |f| f.1);
        let to = bottom_frame.map_or(start[r] - 1, |f| f.0);
        let (tracks_at, _, _, ends_at) = gap_at[r];
        let mut pts: Vec<(usize, usize)> = Vec::new();
        match track_of.get(&k) {
            Some(&t) if a != b => {
                let tr = tracks_at + t;
                pts.extend([xy(from, a), xy(tr, a), xy(tr, b), xy(to, b)]);
            }
            _ if a != b => {
                // Going across with no track: bend in the first track column.
                let tr = tracks_at;
                pts.extend([xy(from, a), xy(tr, a), xy(tr, b), xy(to, b)]);
            }
            _ => pts.extend([xy(from, a), xy(to, b)]),
        }
        // Heads: the layout's lower end is the edge's `to` unless it was flipped.
        let (top_head, bottom_head) = if flipped { (e.head, e.tail) } else { (e.tail, e.head) };
        // The lower end of a dummy runs into its rank, and an end with no head joins the
        // lower item's frame.
        if bottom_frame.is_none() && (!matches!(l.items[p.lower].kind, Kind::Real(_)) || bottom_head == Head::None) {
            let last = pts.len() - 1;
            pts[last] = xy(start[r], b);
        }
        canvas.path(&pts, e.stroke, true, line_style);
        if p.first && top_head != Head::None {
            let (x, y) = xy(if top_frame.is_some() { from } else { from + 1 }, a);
            canvas.set(x, y, glyph(top_head, if across { 'l' } else { 'u' }), line_style);
        }
        if p.last && bottom_head != Head::None {
            let (x, y) = xy(to, b);
            canvas.set(x, y, glyph(bottom_head, if across { 'r' } else { 'd' }), line_style);
        }
        // End labels (cardinalities) beside the ends: going across on the row above the
        // line, the upper one after the frames it leaves and the lower one just before the
        // arrow; going down right of the line.
        let (top_text, bottom_text) = ends_of(k);
        if !top_text.is_empty() {
            let (x, y) = if across { (ends_at, a.saturating_sub(1)) } else { (a + 2, from + 1) };
            labels.push((x, y, top_text.to_string()));
        }
        let bw = text_width(bottom_text);
        if bw > 0 {
            let (x, y) = if across { (to.saturating_sub(bw), b.saturating_sub(1)) } else { (b + 2, to) };
            labels.push((x, y, bottom_text.to_string()));
        }
        // The edge's label: in front of the lower end going across (before its end label);
        // going down, beside the line into the lower end, or on its track with a space each
        // side.
        if !label_of(k).is_empty() {
            if across {
                let text = across_label(k);
                let w = text_width(&text) + if bw > 0 { bw + 2 } else { 0 };
                labels.push((to.saturating_sub(w), b.saturating_sub(1), text));
            } else if let Some(&(x, row)) = beside.get(&k) {
                // The lines of the label, the last `row` rows above the arrow.
                let lines: Vec<&str> = label_of(k).lines().collect();
                for (j, line) in lines.iter().enumerate() {
                    labels.push((x, (to + j).saturating_sub(lines.len() + row), line.to_string()));
                }
            } else {
                let label = label_of(k);
                let (lo, hi) = on_track.get(&k).copied().unwrap_or((a.min(b), a.max(b)));
                let w = text_width(label);
                labels.push(((lo + hi + 1).saturating_sub(w + 2) / 2, tracks_at + track_of.get(&k).copied().unwrap_or(0), format!(" {label} ")));
            }
        }
    }
    // Loops to itself.
    for &k in &l.loops {
        let e = &g.edges[k];
        let Some(it) = l.items.iter().find(|it| it.kind == Kind::Real(e.from)) else { continue };
        let (x, y) = xy(start[it.rank], it.at);
        let (w, h) = size(it);
        if across {
            let (bx, by) = (x + w / 2, y + h);
            let lw = (w / 4).max(2);
            canvas.path(&[(bx - lw, by - 1), (bx - lw, by + 1), (bx + lw, by + 1), (bx + lw, by - 1)], e.stroke, true, line_style);
            canvas.set(bx + lw, by, glyph(Head::Arrow, 'u'), line_style);
            if !e.label.is_empty() {
                labels.push((bx + lw + 2, by + 1, e.label.clone()));
            }
        } else {
            let (rx, top, bottom) = (x + w - 1, y + h.saturating_sub(1) / 2, y + h.saturating_sub(1) / 2 + 1);
            let top = if h >= 4 { y + 1 } else { top };
            let bottom = if h >= 4 { y + h - 2 } else { bottom.min(y + h - 1) };
            canvas.path(&[(rx, top), (rx + 2, top), (rx + 2, bottom), (rx + 1, bottom)], e.stroke, true, line_style);
            canvas.set(rx + 1, bottom, glyph(Head::Arrow, 'l'), line_style);
            if !e.label.is_empty() {
                labels.push((rx + 4, (top + bottom) / 2, e.label.clone()));
            }
        }
    }
    // Labels last, over the lines, moved along their row off any line that crosses them.
    for (x, y, text) in labels {
        let w = text_width(&text);
        let fits = |x: usize, canvas: &Canvas| (x..x + w).all(|c| !canvas.upright(c, y) && !canvas.fixed(c, y));
        let x = (0..12).flat_map(|d| [x + d, x.saturating_sub(d)]).find(|&c| fits(c, canvas)).unwrap_or(x);
        canvas.text(x, y, &text, g.label_style);
    }
    // Frame titles: in the top side, in the first stretch between lines that cross it where
    // the whole title fits, else the widest stretch, cut to it.
    for (x0, x1, y0, c) in titles {
        let title = &g.clusters[c].title;
        if title.is_empty() || x1 < x0 + 4 {
            continue;
        }
        let crossed = |x: usize| canvas.upright(x, y0) || canvas.fixed(x, y0);
        // Stretches (start, columns) of the top side with no line across.
        let mut stretches: Vec<(usize, usize)> = Vec::new();
        let mut x = x0 + 1;
        while x < x1 {
            let s = x;
            while x < x1 && !crossed(x) {
                x += 1;
            }
            if x > s {
                stretches.push((s, x - s));
            }
            x += 1;
        }
        let need = text_width(title) + 4;
        let Some(&(s, n)) = stretches.iter().find(|&&(_, n)| n >= need).or_else(|| stretches.iter().max_by_key(|&&(_, n)| n)) else { continue };
        let room = n.saturating_sub(4);
        if room >= 2 {
            canvas.text(s + 1, y0, &format!(" {} ", fit(title, room)), g.clusters[c].style);
        }
    }
}

/// Columns of the widest line of a label (a label may have several lines).
fn label_width(label: &str) -> usize {
    label.lines().map(text_width).max().unwrap_or(0)
}

/// Text cut to `room` columns with an ellipsis.
pub fn fit(text: &str, room: usize) -> String {
    if text_width(text) <= room {
        return text.to_string();
    }
    let mut out = String::new();
    for ch in text.chars() {
        if text_width(&out) + text_width(ch.encode_utf8(&mut [0; 4])) + 1 > room {
            break;
        }
        out.push(ch);
    }
    out.push('…');
    out
}

/// The character of an end pointing up, down, left or right (u, d, l, r).
fn glyph(head: Head, toward: char) -> char {
    let four = |u, d, l, r| match toward {
        'u' => u,
        'd' => d,
        'l' => l,
        _ => r,
    };
    match head {
        Head::None => ' ',
        Head::Arrow => four('▲', '▼', '◀', '▶'),
        Head::Open => four('△', '▽', '◁', '▷'),
        Head::Diamond => '◆',
        Head::Hollow => '◇',
        Head::Circle => '○',
        Head::Cross => '✕',
    }
}

fn draw_node(canvas: &mut Canvas, node: &Node, x: usize, y: usize, w: usize, h: usize) {
    let (stroke, round) = match node.border {
        Border::Square | Border::Corners(_) => (Stroke::Light, false),
        Border::Round => (Stroke::Light, true),
        Border::Double => (Stroke::Double, false),
        Border::Dashed => (Stroke::Dashed, true),
        Border::None => {
            canvas.clear(x, y, w, h);
            for (k, line) in node.lines.iter().enumerate() {
                let pad = if node.left { 0 } else { (w - spans_width(line)) / 2 };
                canvas.spans(x + pad, y + k, line, Style::default());
            }
            return;
        }
    };
    canvas.rect(x, y, w, h, stroke, round, node.style);
    canvas.clear(x + 1, y + 1, w - 2, h - 2);
    if let Border::Corners(c) = node.border {
        for (cx, cy) in [(x, y), (x + w - 1, y), (x, y + h - 1), (x + w - 1, y + h - 1)] {
            canvas.set(cx, cy, c, node.style);
        }
    }
    let mut row = y + 1;
    for (k, line) in node.lines.iter().enumerate() {
        let inner = w - 4;
        let pad = if node.left { 0 } else { (inner - spans_width(line)) / 2 };
        canvas.spans(x + 2 + pad, row, line, Style::default());
        row += 1;
        if node.rules.contains(&k) {
            // A rule across the box, joined to its sides.
            for c in x + 1..x + w - 1 {
                canvas.set(c, row, if stroke == Stroke::Double { '═' } else { '─' }, node.style);
            }
            let (l, r) = match stroke {
                Stroke::Double => ('╟', '╢'),
                Stroke::Heavy => ('┠', '┨'),
                _ => ('├', '┤'),
            };
            canvas.set(x, row, l, node.style);
            canvas.set(x + w - 1, row, r, node.style);
            row += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(g: &Graph) -> Vec<String> {
        draw(g).iter().map(|l| l.to_string()).collect()
    }

    fn edge(from: usize, to: usize, label: &str) -> Edge {
        Edge { from, to, label: label.into(), head: Head::Arrow, ..Edge::default() }
    }

    #[test]
    fn a_chain_goes_down_in_a_straight_line() {
        let g = Graph { nodes: vec![Node::text("Start"), Node::text("End")], edges: vec![edge(0, 1, "")], ..Graph::default() };
        assert_eq!(plain(&g), ["┌───────┐", "│ Start │", "└───┬───┘", "    │", "    ▼", " ┌─────┐", " │ End │", " └─────┘"]);
    }

    #[test]
    fn a_fork_spreads_and_labels_sit_on_the_tracks() {
        let g = Graph {
            nodes: vec![Node::text("Check"), Node::text("Yes"), Node::text("No")],
            edges: vec![edge(0, 1, "ok"), edge(0, 2, "bad")],
            ..Graph::default()
        };
        let out = plain(&g);
        let text = out.join("\n");
        assert!(text.contains("ok") && text.contains("bad"), "{text}");
        assert_eq!(out.iter().filter(|l| l.contains('▼')).count(), 1, "{text}");
        assert_eq!(out.last().unwrap().matches('┘').count(), 2, "{text}");
    }

    /// `callers` nodes each joined to one target `T` going right.
    fn fan_in(callers: usize) -> Vec<String> {
        let mut nodes: Vec<Node> = (0..callers).map(|i| Node::text(&format!("C{i}"))).collect();
        nodes.push(Node::text("T"));
        let edges = (0..callers).map(|i| edge(i, callers, "calls")).collect();
        plain(&Graph { dir: Dir::Right, nodes, edges, ..Graph::default() })
    }

    #[test]
    fn three_or_more_arrows_into_one_box_share_a_line_and_a_label() {
        // spec: preview-pipes.AC-005
        let six = fan_in(6);
        let text = six.join("\n");
        assert_eq!(text.matches("calls").count(), 1, "{text}");
        assert_eq!(text.matches('▶').count(), 1, "{text}");
        let width = |out: &[String]| out.iter().map(|l| text_width(l)).max().unwrap_or(0);
        // One lane however many come in.
        assert_eq!(width(&six), width(&fan_in(3)), "{text}");
        assert!(width(&six) < width(&fan_in(2)) + 2, "{text}");
    }

    #[test]
    fn two_arrows_into_one_box_stay_apart() {
        // spec: preview-pipes.AC-006
        let text = fan_in(2).join("\n");
        assert_eq!(text.matches("calls").count(), 2, "{text}");
    }

    #[test]
    fn going_right_puts_ranks_side_by_side() {
        let g = Graph { dir: Dir::Right, nodes: vec![Node::text("A"), Node::text("B")], edges: vec![edge(0, 1, "go")], ..Graph::default() };
        let out = plain(&g);
        assert_eq!(out.len(), 3);
        assert!(out[1].contains("│ A ├") && out[1].contains("▶│ B │") && out[0].contains("go"), "{out:#?}");
    }

    #[test]
    fn a_cycle_does_not_hang_and_points_back_up() {
        let g = Graph { nodes: vec![Node::text("A"), Node::text("B")], edges: vec![edge(0, 1, ""), edge(1, 0, "")], ..Graph::default() };
        let out = plain(&g).join("\n");
        assert!(out.contains('▲') && out.contains('▼'), "{out}");
    }

    #[test]
    fn a_cluster_gets_a_frame_with_its_title() {
        let mut a = Node::text("A");
        a.cluster = Some(0);
        let g = Graph {
            nodes: vec![a, Node::text("B")],
            edges: vec![edge(0, 1, "")],
            clusters: vec![Cluster { title: "Inside".into(), ..Cluster::default() }],
            ..Graph::default()
        };
        let out = plain(&g);
        assert!(out[0].starts_with("╭─ Inside ─"), "{out:#?}");
        assert!(out.iter().any(|l| l.starts_with("│ ┌───┐")), "{out:#?}");
    }
}

#[cfg(test)]
mod look {
    //! Sample graphs printed for a look: cargo test preview::graph::look -- --ignored --nocapture
    use super::*;

    fn e(from: usize, to: usize, label: &str) -> Edge {
        Edge { from, to, label: label.into(), head: Head::Arrow, ..Edge::default() }
    }

    #[test]
    #[ignore]
    fn look() {
        let names = ["Start", "Is the post published?", "Validate body", "Reject 404", "Store comment", "Reply 201"];
        let mut nodes: Vec<Node> = names.iter().map(|n| Node::text(n)).collect();
        nodes[1].border = Border::Corners('◇');
        nodes[0].border = Border::Round;
        let edges = vec![e(0, 1, ""), e(1, 2, "yes"), e(1, 3, "no"), e(2, 4, "valid"), e(2, 3, "invalid"), e(4, 5, ""), e(3, 5, "")];
        for dir in [Dir::Down, Dir::Right] {
            let g = Graph { dir, nodes: nodes.clone(), edges: edges.clone(), ..Graph::default() };
            for l in draw(&g) {
                println!("{l}");
            }
            println!("----");
        }
        let mut nodes: Vec<Node> = ["Reader", "Web app", "API", "Database", "Mailer"].iter().map(|n| Node::text(n)).collect();
        nodes[1].cluster = Some(0);
        nodes[2].cluster = Some(0);
        nodes[3].cluster = Some(0);
        let g = Graph {
            nodes,
            edges: vec![e(0, 1, "uses"), e(1, 2, "JSON/HTTP"), e(2, 3, "reads and writes"), e(2, 4, "sends mail")],
            clusters: vec![Cluster { title: "Newsfeed".into(), stroke: Stroke::Dashed, ..Cluster::default() }],
            ..Graph::default()
        };
        for l in draw(&g) {
            println!("{l}");
        }
        println!("----");
        let g = Graph { dir: Dir::Right, ..g };
        for l in draw(&g) {
            println!("{l}");
        }
    }
}
