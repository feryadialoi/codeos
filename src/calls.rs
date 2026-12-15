//! Call hierarchy: who calls a function (incoming calls) and what it calls (outgoing
//! calls), from the language server's textDocument/prepareCallHierarchy,
//! callHierarchy/incomingCalls and callHierarchy/outgoingCalls.
//!
//! In the editor, Show Call Hierarchy (Space I in vim mode) opens a picker with a tree
//! rooted at the function under the cursor: Right or l expands a row (its calls are asked
//! for on the first expand), Left or h collapses it or goes to its parent, Tab switches
//! between incoming and outgoing calls, and Enter or o jumps to the call site.
//!
//! For agents, `codeos calls <file>:<line>:<column> [--outgoing] [--depth N] [--json]`
//! prints the same tree, one `path:line:column  name` per row, indented by depth.

use std::collections::HashSet;
use std::path::PathBuf;

use serde_json::{Value, json};

use crate::app::App;
use crate::cli::{Session, Sessions, char_at, full_path, parse_target};
use crate::keymap::{ALT, CMD, CTRL, Chord};
use crate::lsp::{self, Pending};
use crate::palette::{Item, Mode, Palette, Target};
use crate::query::{Output, Texts};

use ratatui::crossterm::event::{KeyCode, KeyEvent};

/// How deep `codeos calls --depth` may go.
pub const MAX_DEPTH: usize = 3;

/// What a call hierarchy request was for.
#[derive(Clone, Debug)]
pub enum Ask {
    /// prepareCallHierarchy at the cursor, to show calls in this direction.
    Prepare { outgoing: bool },
    /// The calls of a node of the tree on screen, for the tree of this generation.
    Children { node: usize, generation: u64 },
}

// ---- the server's answers ----------------------------------------------------------------

/// The items of a prepareCallHierarchy answer.
pub fn prepared(result: &Value) -> Vec<Value> {
    match result {
        Value::Array(a) => a.iter().filter(|i| i["uri"].is_string()).cloned().collect(),
        Value::Object(_) if result["uri"].is_string() => vec![result.clone()],
        _ => Vec::new(),
    }
}

/// One call of an incomingCalls or outgoingCalls answer: the other function, and where
/// the calls are.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    /// The CallHierarchyItem of the caller (incoming) or the callee (outgoing).
    pub item: Value,
    pub name: String,
    /// The file the calls are in: the caller's.
    pub path: PathBuf,
    /// Each call's start, as LSP positions; the first is where a row jumps.
    pub sites: Vec<Value>,
}

/// The file and start of an item's name.
pub fn item_place(item: &Value) -> Option<(PathBuf, Value)> {
    let path = lsp::uri_to_path(item["uri"].as_str()?)?;
    let range = if item["selectionRange"].is_object() { &item["selectionRange"] } else { &item["range"] };
    Some((path, range["start"].clone()))
}

/// The calls of an incomingCalls (`from`) or outgoingCalls (`to`) answer about `parent`.
/// Incoming calls are in the caller's file, outgoing ones in the parent's. Sorted by place.
pub fn calls(result: &Value, outgoing: bool, parent: &Value) -> Vec<Call> {
    let mut out: Vec<Call> = result
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let item = &c[if outgoing { "to" } else { "from" }];
            let (own_path, own_start) = item_place(item)?;
            let path = if outgoing { item_place(parent).map(|p| p.0)? } else { own_path };
            let mut sites: Vec<Value> = c["fromRanges"].as_array().into_iter().flatten().map(|r| r["start"].clone()).filter(|s| s.is_object()).collect();
            sites.sort_by_key(|s| (s["line"].as_u64(), s["character"].as_u64()));
            if sites.is_empty() {
                // No call sites: the function itself.
                if outgoing {
                    return Some(Call { item: item.clone(), name: name_of(item), path: item_place(item)?.0, sites: vec![own_start] });
                }
                sites.push(own_start);
            }
            Some(Call { item: item.clone(), name: name_of(item), path, sites })
        })
        .collect();
    out.sort_by(|a, b| {
        let key = |c: &Call| (c.path.clone(), c.sites[0]["line"].as_u64(), c.sites[0]["character"].as_u64());
        key(a).cmp(&key(b))
    });
    out
}

fn name_of(item: &Value) -> String {
    item["name"].as_str().unwrap_or("?").to_string()
}

/// What identifies an item across answers: its file and the start of its name.
fn identity(item: &Value) -> Option<(PathBuf, u64, u64)> {
    let (path, at) = item_place(item)?;
    Some((path, at["line"].as_u64()?, at["character"].as_u64()?))
}

// ---- the tree, for the editor -------------------------------------------------------------

/// A row of the tree: a function and where it is called (the root: where it is).
#[derive(Clone, Debug)]
pub struct Node {
    pub item: Value,
    pub name: String,
    pub path: PathBuf,
    pub at: Value,
    /// How many calls the row stands for.
    pub sites: usize,
    pub depth: usize,
    /// None until its calls are asked for and answered.
    pub children: Option<Vec<usize>>,
    pub open: bool,
}

/// The call hierarchy shown in the picker.
#[derive(Clone, Debug)]
pub struct Hierarchy {
    pub outgoing: bool,
    pub nodes: Vec<Node>,
    pub roots: Vec<usize>,
    /// The server asked, and whether its positions count UTF-8 bytes.
    pub server: &'static str,
    pub utf8: bool,
    /// Bumped when the direction changes, so answers for the old tree are dropped.
    pub generation: u64,
    /// The node of each picker item, in order.
    pub shown: Vec<usize>,
}

impl Hierarchy {
    pub fn new(items: Vec<Value>, outgoing: bool, server: &'static str, utf8: bool) -> Hierarchy {
        let mut h = Hierarchy { outgoing, nodes: Vec::new(), roots: Vec::new(), server, utf8, generation: 0, shown: Vec::new() };
        for item in items {
            let Some((path, at)) = item_place(&item) else { continue };
            h.roots.push(h.nodes.len());
            h.nodes.push(Node { name: name_of(&item), item, path, at, sites: 1, depth: 0, children: None, open: true });
        }
        h
    }

    /// Switches direction: the roots stay, their calls are asked for again.
    pub fn toggle(&mut self) {
        let roots: Vec<Node> = self.roots.iter().map(|&r| Node { children: None, open: true, ..self.nodes[r].clone() }).collect();
        self.roots = (0..roots.len()).collect();
        self.nodes = roots;
        self.outgoing = !self.outgoing;
        self.generation += 1;
    }

    /// Puts an answer's calls under `node`. False when the node already has them.
    pub fn fill(&mut self, node: usize, found: Vec<Call>) -> bool {
        let Some(parent) = self.nodes.get(node) else { return false };
        if parent.children.is_some() {
            return false;
        }
        let depth = parent.depth + 1;
        let mut kids = Vec::new();
        for c in found {
            kids.push(self.nodes.len());
            self.nodes.push(Node { name: c.name, item: c.item, path: c.path, at: c.sites[0].clone(), sites: c.sites.len(), depth, children: None, open: false });
        }
        self.nodes[node].children = Some(kids);
        true
    }

    /// The parent of a node.
    pub fn parent(&self, node: usize) -> Option<usize> {
        self.nodes.iter().position(|n| n.children.as_ref().is_some_and(|c| c.contains(&node)))
    }

    /// The visible nodes, in tree order.
    pub fn rows(&self) -> Vec<usize> {
        fn walk(h: &Hierarchy, node: usize, out: &mut Vec<usize>) {
            out.push(node);
            let n = &h.nodes[node];
            if n.open {
                for &c in n.children.iter().flatten() {
                    walk(h, c, out);
                }
            }
        }
        let mut out = Vec::new();
        for &r in &self.roots {
            walk(self, r, &mut out);
        }
        out
    }

    /// A row's label: indent, an arrow (open, closed or no calls) and the name.
    pub fn label(&self, node: usize) -> String {
        let n = &self.nodes[node];
        let arrow = match (&n.children, n.open) {
            (Some(c), _) if c.is_empty() => "·",
            (_, true) => "▾",
            _ => "▸",
        };
        let mut label = format!("{}{arrow} {}", "  ".repeat(n.depth), n.name);
        if n.sites > 1 {
            label.push_str(&format!("  ×{}", n.sites));
        }
        if n.open && n.children.is_none() {
            label.push_str("  …");
        }
        label
    }
}

// ---- the editor ---------------------------------------------------------------------------

impl App {
    /// Show Call Hierarchy: the incoming calls of the function under the cursor.
    pub fn show_call_hierarchy(&mut self) {
        let Some(spec) = self.current().and_then(|e| e.file.language).and_then(lsp::spec_for) else {
            self.message = Some("No language server for this file type".into());
            return;
        };
        let name = spec.name;
        if let Some((server, params)) = self.lsp_here() {
            if server.ready && server.capabilities["callHierarchyProvider"].is_null() {
                self.message = Some(format!("The {name} language server has no call hierarchy"));
                return;
            }
            server.request("textDocument/prepareCallHierarchy", params, Pending::CallHierarchy(Ask::Prepare { outgoing: false }));
            self.message = Some("Finding calls...".into());
        }
    }

    /// Handles a call hierarchy answer from `server`.
    pub fn on_call_hierarchy(&mut self, server: &'static str, ask: Ask, result: &Value, utf8: bool) {
        match ask {
            Ask::Prepare { outgoing } => {
                let items = prepared(result);
                if items.is_empty() {
                    self.message = Some("No function here to show the calls of".into());
                    return;
                }
                self.message = None;
                let h = Hierarchy::new(items, outgoing, server, utf8);
                let roots = h.roots.clone();
                self.calls = Some(h);
                for r in roots {
                    self.ask_calls(r);
                }
                self.show_call_rows(true);
            }
            Ask::Children { node, generation } => {
                let Some(h) = self.calls.as_mut() else { return };
                if h.generation != generation || h.server != server {
                    return;
                }
                let Some(parent) = h.nodes.get(node).map(|n| n.item.clone()) else { return };
                if h.fill(node, calls(result, h.outgoing, &parent)) {
                    self.show_call_rows(false);
                }
            }
        }
    }

    /// Asks for a node's calls, in the tree's direction.
    fn ask_calls(&mut self, node: usize) {
        let Some(h) = self.calls.as_ref() else { return };
        let method = if h.outgoing { "callHierarchy/outgoingCalls" } else { "callHierarchy/incomingCalls" };
        let (item, generation, name) = (h.nodes[node].item.clone(), h.generation, h.server);
        if let Some(server) = self.lsp.servers.get_mut(name) {
            server.request(method, json!({ "item": item }), Pending::CallHierarchy(Ask::Children { node, generation }));
        }
    }

    /// Puts the tree's rows in the picker, opening it when `open`, and keeps the selected node.
    fn show_call_rows(&mut self, open: bool) {
        let Some(h) = self.calls.as_mut() else { return };
        let root = &self.root;
        let rows = h.rows();
        // Each row: the function, and its file:line relative to the project.
        let items: Vec<Item> = rows
            .iter()
            .map(|&n| {
                let node = &h.nodes[n];
                let line = node.at["line"].as_u64().unwrap_or(0) + 1;
                let detail = format!("{}:{line}", node.path.strip_prefix(root).unwrap_or(&node.path).display());
                Item { label: h.label(n), detail, target: Target::Location(node.path.clone(), node.at.clone(), h.utf8) }
            })
            .collect();
        let mode = Mode::CallHierarchy { outgoing: h.outgoing };
        let selected_node = self
            .palette
            .as_ref()
            .filter(|p| matches!(p.mode, Mode::CallHierarchy { .. }))
            .and_then(|p| p.matches.get(p.selected))
            .and_then(|m| h.shown.get(m.item).copied());
        h.shown = rows;
        match self.palette.as_mut() {
            Some(p) if matches!(p.mode, Mode::CallHierarchy { .. }) => {
                p.mode = mode;
                p.items = items;
                p.filter();
                if let Some(at) = selected_node.and_then(|s| p.matches.iter().position(|m| h.shown.get(m.item) == Some(&s))) {
                    p.selected = at;
                }
            }
            _ if open => {
                let mut p = Palette::new(mode, items, String::new());
                // Starts in the picker's Normal mode, so j/k, h/l and o work at once.
                p.normal = true;
                self.palette = Some(p);
            }
            _ => {}
        }
    }

    /// The node of the selected row.
    fn selected_call(&self) -> Option<usize> {
        let p = self.palette.as_ref()?;
        let m = p.matches.get(p.selected)?;
        self.calls.as_ref()?.shown.get(m.item).copied()
    }

    /// The call hierarchy picker's own keys; true when the key was one.
    pub fn call_hierarchy_key(&mut self, chord: Chord, ev: &KeyEvent) -> bool {
        let Some(p) = self.palette.as_ref() else { return false };
        if !matches!(p.mode, Mode::CallHierarchy { .. }) || self.calls.is_none() || chord.mods & (CMD | CTRL | ALT) != 0 {
            return false;
        }
        let normal = p.normal;
        let key = match ev.code {
            KeyCode::Char(c) if normal => KeyCode::Char(c),
            KeyCode::Char(_) => return false,
            other => other,
        };
        match key {
            KeyCode::Tab => {
                if let Some(h) = self.calls.as_mut() {
                    h.toggle();
                    let roots = h.roots.clone();
                    for r in roots {
                        self.ask_calls(r);
                    }
                }
                self.show_call_rows(false);
                if let Some(p) = self.palette.as_mut() {
                    p.top();
                }
            }
            KeyCode::Right | KeyCode::Char('l') => {
                let Some(n) = self.selected_call() else { return true };
                let Some(h) = self.calls.as_mut() else { return true };
                let node = &mut h.nodes[n];
                match &node.children {
                    // Open with calls: down to the first.
                    Some(c) if node.open && !c.is_empty() => {
                        if let Some(p) = self.palette.as_mut() {
                            p.down();
                        }
                        return true;
                    }
                    Some(_) => node.open = true,
                    None => {
                        node.open = true;
                        self.ask_calls(n);
                    }
                }
                self.show_call_rows(false);
            }
            KeyCode::Left | KeyCode::Char('h') => {
                let Some(n) = self.selected_call() else { return true };
                let Some(h) = self.calls.as_mut() else { return true };
                if h.nodes[n].open && h.nodes[n].children.as_ref().is_none_or(|c| !c.is_empty()) {
                    h.nodes[n].open = false;
                    self.show_call_rows(false);
                } else if let Some(parent) = h.parent(n)
                    && let Some(p) = self.palette.as_mut()
                    && let Some(at) = p.matches.iter().position(|m| h.shown.get(m.item) == Some(&parent))
                {
                    p.selected = at;
                }
            }
            KeyCode::Char('o') => {
                let Some(n) = self.selected_call() else { return true };
                let Some(h) = self.calls.as_ref() else { return true };
                let (path, at, utf8) = (h.nodes[n].path.clone(), h.nodes[n].at.clone(), h.utf8);
                self.palette = None;
                self.open_at(&path, &at, utf8);
            }
            _ => return false,
        }
        true
    }
}

// ---- the command line ---------------------------------------------------------------------

/// One printed row: a function, where it is called, and the rows under it.
#[derive(Debug, PartialEq)]
pub struct Row {
    pub name: String,
    pub path: String,
    pub line: usize,
    pub column: usize,
    /// Every call site, as (line, column), 1-based.
    pub sites: Vec<(usize, usize)>,
    pub depth: usize,
    /// The function is already on the way up to the root: its calls are not followed.
    pub recursive: bool,
    /// The function's own place (path, line, column of its name), and its kind.
    pub home: (String, usize, usize),
    pub kind: &'static str,
}

/// The rows as grep-like lines: `path:line:column  name`, the name indented by depth.
pub fn rows_text(rows: &[Row]) -> String {
    rows.iter()
        .map(|r| {
            let mut line = format!("{}:{}:{}  {}{}", r.path, r.line, r.column, "  ".repeat(r.depth), r.name);
            if r.sites.len() > 1 {
                line.push_str(&format!("  ({} calls)", r.sites.len()));
            }
            if r.recursive {
                line.push_str("  (recursive)");
            }
            line.push('\n');
            line
        })
        .collect()
}

/// The rows as nested JSON: each root with its `calls`, each call with its own.
pub fn rows_json(rows: &[Row]) -> Value {
    fn take(rows: &[Row], i: &mut usize, depth: usize) -> Vec<Value> {
        let mut out = Vec::new();
        while *i < rows.len() && rows[*i].depth == depth {
            let r = &rows[*i];
            *i += 1;
            let mut v = json!({
                "name": r.name, "path": r.path, "line": r.line, "column": r.column,
                "sites": r.sites.iter().map(|(l, c)| json!({ "line": l, "column": c })).collect::<Vec<_>>(),
            });
            if r.recursive {
                v["recursive"] = json!(true);
            }
            let under = take(rows, i, depth + 1);
            if depth > 0 || !under.is_empty() {
                v["calls"] = json!(under);
            }
            out.push(v);
        }
        out
    }
    let mut i = 0;
    json!(take(rows, &mut i, 0))
}

/// `codeos calls`: the tree under the function at `target`, `depth` levels deep.
pub fn query(sessions: &mut Sessions, target: &str, outgoing: bool, depth: usize) -> Result<Output, String> {
    let (file, line, col) = parse_target(target)?;
    let path = full_path(&file)?;
    let session = sessions.for_path(&path)?;
    let text = session.doc(&path)?;
    let pos = char_at(&text, line, col)?;
    let rows = tree(session, &path, &text, pos, outgoing, depth)?;
    let direction = if outgoing { "outgoing" } else { "incoming" };
    Ok(Output { text: rows_text(&rows), json: json!({ "server": session.program, "direction": direction, "depth": depth, "roots": rows_json(&rows) }) })
}

/// The rows of the call tree under the function at char offset `pos` of `path`, whose text is `text`.
pub fn tree(session: &mut Session, path: &std::path::Path, text: &ropey::Rope, pos: usize, outgoing: bool, depth: usize) -> Result<Vec<Row>, String> {
    let uri = lsp::path_to_uri(path);
    let result = session.ask(
        "textDocument/prepareCallHierarchy",
        |utf8| json!({ "textDocument": { "uri": uri }, "position": lsp::to_position(text, pos, utf8) }),
        || Pending::CallHierarchy(Ask::Prepare { outgoing }),
    )?;
    let mut rows = Vec::new();
    for item in prepared(&result) {
        let Some((p, at)) = item_place(&item) else { continue };
        let place = Texts::new(session).place(session, &p, &at);
        let home = (place.path.clone(), place.line, place.column);
        rows.push(Row { name: name_of(&item), path: place.path, line: place.line, column: place.column, sites: vec![(place.line, place.column)], depth: 0, recursive: false, home, kind: crate::query::kind_name(&item["kind"]) });
        let mut above = HashSet::new();
        above.extend(identity(&item));
        walk(session, &item, outgoing, 1, depth, &mut above, &mut rows)?;
    }
    Ok(rows)
}

/// Adds the calls of `item` at `depth` and, down to `max`, theirs.
fn walk(
    session: &mut Session,
    item: &Value,
    outgoing: bool,
    depth: usize,
    max: usize,
    above: &mut HashSet<(PathBuf, u64, u64)>,
    rows: &mut Vec<Row>,
) -> Result<(), String> {
    let method = if outgoing { "callHierarchy/outgoingCalls" } else { "callHierarchy/incomingCalls" };
    let result = session.ask(method, |_| json!({ "item": item }), || Pending::CallHierarchy(Ask::Children { node: 0, generation: 0 }))?;
    for call in calls(&result, outgoing, item) {
        let mut texts = Texts::new(session);
        let places: Vec<_> = call.sites.iter().map(|s| texts.place(session, &call.path, s)).collect();
        let id = identity(&call.item);
        let recursive = id.as_ref().is_some_and(|i| above.contains(i));
        let home = match item_place(&call.item) {
            Some((p, at)) => {
                let own = texts.place(session, &p, &at);
                (own.path, own.line, own.column)
            }
            None => (places[0].path.clone(), places[0].line, places[0].column),
        };
        rows.push(Row {
            home,
            kind: crate::query::kind_name(&call.item["kind"]),
            name: call.name.clone(),
            path: places[0].path.clone(),
            line: places[0].line,
            column: places[0].column,
            sites: places.iter().map(|p| (p.line, p.column)).collect(),
            depth,
            recursive,
        });
        if depth < max && !recursive {
            if let Some(i) = id.clone() {
                above.insert(i);
            }
            walk(session, &call.item, outgoing, depth + 1, max, above, rows)?;
            if let Some(i) = id {
                above.remove(&i);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, file: &str, line: u64) -> Value {
        let at = json!({ "line": line, "character": 3 });
        json!({
            "name": name, "kind": 12, "uri": format!("file:///p/{file}"),
            "range": { "start": { "line": line, "character": 0 }, "end": { "line": line + 5, "character": 1 } },
            "selectionRange": { "start": at, "end": { "line": line, "character": 3 + name.len() } },
        })
    }

    fn range(line: u64, character: u64) -> Value {
        json!({ "start": { "line": line, "character": character }, "end": { "line": line, "character": character + 3 } })
    }

    #[test]
    fn prepare_answers_are_lists_or_one_item() {
        let a = item("run", "a.rs", 4);
        assert_eq!(prepared(&json!([a.clone()])).len(), 1);
        assert_eq!(prepared(&a).len(), 1);
        assert!(prepared(&Value::Null).is_empty());
        assert!(prepared(&json!([{ "name": "no uri" }])).is_empty());
        assert_eq!(item_place(&a), Some((PathBuf::from("/p/a.rs"), json!({ "line": 4, "character": 3 }))));
    }

    #[test]
    fn incoming_calls_are_in_the_callers_file() {
        let root = item("parse", "a.rs", 10);
        let answer = json!([
            { "from": item("main", "m.rs", 1), "fromRanges": [range(7, 4), range(3, 8)] },
            { "from": item("check", "b.rs", 20), "fromRanges": [range(22, 9)] },
        ]);
        let found = calls(&answer, false, &root);
        assert_eq!(found.len(), 2);
        // Sorted by file, then line; the sites by line.
        assert_eq!(found[0].name, "check");
        assert_eq!(found[0].path, PathBuf::from("/p/b.rs"));
        assert_eq!(found[1].name, "main");
        assert_eq!(found[1].path, PathBuf::from("/p/m.rs"));
        assert_eq!(found[1].sites, vec![json!({ "line": 3, "character": 8 }), json!({ "line": 7, "character": 4 })]);
    }

    #[test]
    fn outgoing_calls_are_in_the_parents_file() {
        let root = item("parse", "a.rs", 10);
        let answer = json!([{ "to": item("split", "s.rs", 50), "fromRanges": [range(12, 6)] }]);
        let found = calls(&answer, true, &root);
        assert_eq!(found[0].name, "split");
        assert_eq!(found[0].path, PathBuf::from("/p/a.rs"));
        assert_eq!(found[0].sites, vec![json!({ "line": 12, "character": 6 })]);
        assert!(calls(&Value::Null, true, &root).is_empty());
    }

    #[test]
    fn the_tree_expands_lazily_and_toggles() {
        let mut h = Hierarchy::new(vec![item("parse", "a.rs", 10)], false, "rust", false);
        assert_eq!(h.rows(), vec![0]);
        assert_eq!(h.label(0), "▾ parse  …");
        let answer = json!([
            { "from": item("main", "m.rs", 1), "fromRanges": [range(3, 8), range(7, 4)] },
            { "from": item("check", "b.rs", 20), "fromRanges": [range(22, 9)] },
        ]);
        assert!(h.fill(0, calls(&answer, false, &h.nodes[0].item.clone())));
        // A second answer for the same node changes nothing.
        assert!(!h.fill(0, Vec::new()));
        assert_eq!(h.rows(), vec![0, 1, 2]);
        assert_eq!(h.label(1), "  ▸ check");
        assert_eq!(h.label(2), "  ▸ main  ×2");
        assert_eq!(h.parent(2), Some(0));
        // A node answered with no calls is a leaf.
        h.nodes[1].open = true;
        h.fill(1, Vec::new());
        assert_eq!(h.label(1), "  · check");
        // Collapsed, the children hide.
        h.nodes[0].open = false;
        assert_eq!(h.rows(), vec![0]);
        assert_eq!(h.label(0), "▸ parse");
        // Toggling keeps the roots and drops their calls.
        h.toggle();
        assert!(h.outgoing);
        assert_eq!(h.generation, 1);
        assert_eq!(h.nodes.len(), 1);
        assert!(h.nodes[0].open && h.nodes[0].children.is_none());
    }

    fn row(name: &str, line: usize, depth: usize) -> Row {
        Row { name: name.into(), path: "src/a.rs".into(), line, column: 5, sites: vec![(line, 5)], depth, recursive: false, home: ("src/a.rs".into(), line, 5), kind: "function" }
    }

    #[test]
    fn rows_print_like_grep_indented_by_depth() {
        let mut rows = vec![row("parse", 10, 0), row("check", 22, 1), row("main", 3, 2), row("run", 40, 1)];
        rows[2].sites.push((7, 4));
        rows[3].recursive = true;
        assert_eq!(
            rows_text(&rows),
            "src/a.rs:10:5  parse\nsrc/a.rs:22:5    check\nsrc/a.rs:3:5      main  (2 calls)\nsrc/a.rs:40:5    run  (recursive)\n"
        );
        let j = rows_json(&rows);
        assert_eq!(j[0]["name"], "parse");
        assert_eq!(j[0]["calls"][0]["name"], "check");
        assert_eq!(j[0]["calls"][0]["calls"][0]["sites"][1], json!({ "line": 7, "column": 4 }));
        assert_eq!(j[0]["calls"][1]["recursive"], true);
        assert_eq!(j[0]["calls"][1]["calls"], json!([]));
    }

    fn app() -> App {
        use crate::config::Config;
        let dir = std::env::temp_dir().join(format!("codeos-calls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.rs");
        std::fs::write(&path, "fn parse() {}\n").unwrap();
        let config = Config {
            icons: crate::icons::Icons::None,
            vim: true,
            lsp: Default::default(),
            problems: Vec::new(),
            format_on_save: false,
            theme: "dark".into(),
            wrap: false,
            inlay_hints: true,
            transparent: false,
            relative_numbers: false,
            inline_diagnostics: true,
            highlight_references: true,
            semantic_highlighting: true,
            sticky_scroll: true,
            test_lens: true,
            quality: Default::default(),
            markdown_viewer: Vec::new(),
            spell: crate::spell::Scope::Markdown,
            persistent_undo: true,
        };
        let mut a = App::new(dir, Some(path), crate::keymap::Keymap::defaults(), Vec::new(), config);
        a.lsp.enabled = false;
        a
    }

    fn press(a: &mut App, code: KeyCode) {
        use ratatui::crossterm::event::{Event, KeyEventKind, KeyModifiers};
        a.handle(Event::Key(KeyEvent::new_with_kind(code, KeyModifiers::NONE, KeyEventKind::Press)));
    }

    fn labels(a: &App) -> Vec<String> {
        let p = a.palette.as_ref().unwrap();
        p.matches.iter().map(|m| p.items[m.item].label.clone()).collect()
    }

    #[test]
    fn the_picker_expands_collapses_and_toggles() {
        let mut a = app();
        let root = item("parse", "a.rs", 0);
        a.on_call_hierarchy("rust", Ask::Prepare { outgoing: false }, &json!([root]), false);
        let answer = json!([
            { "from": item("main", "m.rs", 1), "fromRanges": [range(3, 8)] },
            { "from": item("check", "b.rs", 20), "fromRanges": [range(22, 9)] },
        ]);
        a.on_call_hierarchy("rust", Ask::Children { node: 0, generation: 0 }, &answer, false);
        let p = a.palette.as_ref().unwrap();
        assert_eq!(p.mode, Mode::CallHierarchy { outgoing: false });
        assert!(p.normal);
        assert_eq!(labels(&a), ["▾ parse", "  ▸ check", "  ▸ main"]);
        assert_eq!(p.items[2].detail, "/p/m.rs:4");
        // j down to check, l expands it (asks for its calls), h collapses it.
        press(&mut a, KeyCode::Char('j'));
        press(&mut a, KeyCode::Char('l'));
        assert_eq!(labels(&a)[1], "  ▾ check  …");
        a.on_call_hierarchy("rust", Ask::Children { node: 1, generation: 0 }, &json!([{ "from": item("deep", "d.rs", 5), "fromRanges": [range(6, 1)] }]), false);
        assert_eq!(labels(&a), ["▾ parse", "  ▾ check", "    ▸ deep", "  ▸ main"]);
        assert_eq!(a.selected_call(), Some(1));
        press(&mut a, KeyCode::Char('h'));
        assert_eq!(labels(&a), ["▾ parse", "  ▸ check", "  ▸ main"]);
        // h on a closed row goes to its parent; Left on the root closes it.
        press(&mut a, KeyCode::Char('h'));
        assert_eq!(a.selected_call(), Some(0));
        press(&mut a, KeyCode::Left);
        assert_eq!(labels(&a), ["▸ parse"]);
        // Tab: outgoing calls, asked again; an answer for the old tree is dropped.
        press(&mut a, KeyCode::Tab);
        assert_eq!(a.palette.as_ref().unwrap().mode, Mode::CallHierarchy { outgoing: true });
        assert_eq!(labels(&a), ["▾ parse  …"]);
        a.on_call_hierarchy("rust", Ask::Children { node: 0, generation: 0 }, &answer, false);
        assert_eq!(labels(&a), ["▾ parse  …"]);
        a.on_call_hierarchy("rust", Ask::Children { node: 0, generation: 1 }, &json!([{ "to": item("split", "s.rs", 50), "fromRanges": [range(2, 6)] }]), false);
        assert_eq!(labels(&a), ["▾ parse", "  ▸ split"]);
        // Esc closes it: the picker starts in its Normal mode.
        press(&mut a, KeyCode::Esc);
        assert!(a.palette.is_none());
    }
}
