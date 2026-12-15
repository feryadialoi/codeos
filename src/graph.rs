//! `codeos graph <file>:<line>:<column> [--depth N] [--format text|mermaid|json]`: the
//! neighborhood of one symbol as a graph (specs/symbol-graph.md). Never the whole project.
//!
//! The nodes are the symbol, its callers and callees (the call hierarchy, `src/calls.rs`) and
//! the types that implement it or the interfaces and impl blocks of a type
//! (`textDocument/implementation`, as `codeos impl`). A node is one place: `path:line`.
//! The edges are `calls` (caller to callee) and `implements` (implementer to interface).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ropey::Rope;
use serde_json::{Value, json};

use crate::calls::{self, Row};
use crate::cli::{Session, Sessions, char_at, full_path, parse_target};
use crate::context::enclosing_in;
use crate::lsp::{self, Pending};
use crate::query::{Output, Texts, kind_name};

/// Levels of calls shown when `--depth` is not given.
pub const DEFAULT_DEPTH: usize = 1;

/// `--format` values.
pub const FORMATS: [&str; 3] = ["text", "mermaid", "json"];

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// `path:line`, which makes two answers about the same place one node.
    pub id: String,
    pub name: String,
    pub kind: String,
    pub path: String,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub from: String,
    pub to: String,
    /// `calls` or `implements`.
    pub kind: &'static str,
}

#[derive(Debug, Default)]
pub struct Graph {
    /// The id of the symbol the graph is about.
    pub root: String,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// What the text shows: each section's rows (depth, node id, already on the way down), kept
    /// apart from the edges since one node may be a caller and a callee of the root at once.
    pub sections: Vec<(&'static str, Rows)>,
}

/// The rows of a section: depth, node id, and whether it is already on the way down.
pub type Rows = Vec<(usize, String, bool)>;

impl Graph {
    fn section(&mut self, title: &'static str) -> &mut Rows {
        let i = match self.sections.iter().position(|s| s.0 == title) {
            Some(i) => i,
            None => {
                self.sections.push((title, Vec::new()));
                self.sections.len() - 1
            }
        };
        &mut self.sections[i].1
    }

    /// The node at `path:line`, added when it is new; its id.
    pub fn node(&mut self, name: &str, kind: &str, path: &str, line: usize) -> String {
        let id = format!("{path}:{line}");
        if !self.nodes.iter().any(|n| n.id == id) {
            self.nodes.push(Node { id: id.clone(), name: name.to_string(), kind: kind.to_string(), path: path.to_string(), line });
        }
        id
    }

    /// Adds an edge once. A function's call of itself is not an edge.
    pub fn edge(&mut self, from: &str, to: &str, kind: &'static str) {
        let edge = Edge { from: from.to_string(), to: to.to_string(), kind };
        if from != to && !self.edges.contains(&edge) {
            self.edges.push(edge);
        }
    }

    /// The rows of a call tree under the root: a row at depth 1 calls (outgoing) or is called by
    /// (incoming) the root, a row at depth 2 the row above it, and so on. Rows at depth 0 are the
    /// root itself.
    pub fn add_calls(&mut self, rows: &[Row], outgoing: bool) {
        let mut above: Vec<String> = vec![self.root.clone()];
        // Calls into the standard library and dependencies (paths outside the project, printed
        // in full) and enum variant constructors (`Some(x)`) are noise in a neighborhood: they and
        // what is under them are left out.
        let mut skipping: Option<usize> = None;
        for r in rows {
            if skipping.is_some_and(|d| r.depth > d) {
                continue;
            }
            skipping = None;
            if r.depth == 0 {
                above.truncate(1);
                continue;
            }
            if r.home.0.starts_with('/') || r.kind == "enum member" {
                skipping = Some(r.depth);
                continue;
            }
            let id = self.node(&r.name, r.kind, &r.home.0, r.home.1);
            let Some(parent) = above.get(r.depth - 1).cloned() else { continue };
            if outgoing {
                self.edge(&parent, &id, "calls");
            } else {
                self.edge(&id, &parent, "calls");
            }
            above.truncate(r.depth);
            above.push(id.clone());
            self.section(if outgoing { "callees" } else { "callers" }).push((r.depth - 1, id, r.recursive));
        }
    }

    /// `found` (name, kind, path, line) are the places `textDocument/implementation` named:
    /// types that implement the root when `implement_root`, else what the root implements.
    pub fn add_implementations(&mut self, found: &[(String, String, String, usize)], implement_root: bool) {
        for (name, kind, path, line) in found {
            let id = self.node(name, kind, path, *line);
            let root = self.root.clone();
            if implement_root {
                self.edge(&id, &root, "implements");
            } else {
                self.edge(&root, &id, "implements");
            }
            let rows = self.section(if implement_root { "implemented by" } else { "implements" });
            if id != root && !rows.iter().any(|r| r.1 == id) {
                rows.push((0, id, false));
            }
        }
    }

    fn get(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    fn row(&self, id: &str, depth: usize, note: &str) -> String {
        match self.get(id) {
            Some(n) => format!("{}{}  {} ({}){note}\n", "  ".repeat(depth + 1), n.id, n.name, n.kind),
            None => String::new(),
        }
    }

    /// An indented tree in sections: the symbol, then each of `callers`, `callees`,
    /// `implemented by` and `implements` that has nodes.
    pub fn text(&self) -> String {
        let mut out = String::from("symbol\n");
        out.push_str(&self.row(&self.root, 0, ""));
        for title in ["callers", "callees", "implemented by", "implements"] {
            let Some((_, rows)) = self.sections.iter().find(|s| s.0 == title).filter(|s| !s.1.is_empty()) else { continue };
            out.push_str(title);
            out.push('\n');
            for (depth, id, recursive) in rows {
                out.push_str(&self.row(id, *depth, if *recursive { "  (recursive)" } else { "" }));
            }
        }
        out
    }

    /// A `flowchart LR` that `codeos preview` draws: the root in a stadium shape, `calls` as
    /// solid links and `implements` as dotted ones.
    pub fn mermaid(&self) -> String {
        let index = |id: &str| self.nodes.iter().position(|n| n.id == id).unwrap_or(0);
        let mut out = String::from("flowchart LR\n");
        for (i, n) in self.nodes.iter().enumerate() {
            // The place under the name tells apart two functions with the same name.
            let file = n.path.rsplit('/').next().unwrap_or(&n.path);
            let label = format!("{}<br>{}:{}", label(&n.name), label(file), n.line);
            if n.id == self.root {
                out.push_str(&format!("  n{i}([\"{label}\"])\n"));
            } else {
                out.push_str(&format!("  n{i}[\"{label}\"]\n"));
            }
        }
        for e in &self.edges {
            let arrow = if e.kind == "implements" { "-.->" } else { "-->" };
            out.push_str(&format!("  n{} {arrow}|{}| n{}\n", index(&e.from), e.kind, index(&e.to)));
        }
        out
    }

    pub fn json(&self) -> Value {
        json!({
            "nodes": self.nodes.iter().map(|n| json!({ "id": n.id, "name": n.name, "kind": n.kind, "path": n.path, "line": n.line })).collect::<Vec<_>>(),
            "edges": self.edges.iter().map(|e| json!({ "from": e.from, "to": e.to, "kind": e.kind })).collect::<Vec<_>>(),
        })
    }
}

/// A node label that survives Mermaid's parser: quotes and angle brackets become entities.
fn label(name: &str) -> String {
    name.replace('"', "#quot;").replace('<', "#60;").replace('>', "#62;").replace(['\n', '\r'], " ")
}

// ---- asking the language server -----------------------------------------------------------

/// The outline of each file asked about, so a file is asked once.
#[derive(Default)]
struct Outlines {
    files: HashMap<PathBuf, Value>,
}

/// What the file's outline says about the place `at` (LSP position): the symbol there, its
/// kind, and the kind of the symbol that holds it.
struct Described {
    name: String,
    kind: String,
    path: String,
    line: usize,
    holder: Option<String>,
}

impl Outlines {
    fn describe(&mut self, session: &mut Session, path: &Path, at: &Value) -> Described {
        if !self.files.contains_key(path) {
            let outline = match session.doc(path) {
                Ok(_) => {
                    let uri = lsp::path_to_uri(path);
                    session.ask("textDocument/documentSymbol", |_| json!({ "textDocument": { "uri": uri } }), || Pending::References).unwrap_or(Value::Null)
                }
                Err(_) => Value::Null,
            };
            self.files.insert(path.to_path_buf(), outline);
        }
        let place = Texts::new(session).place(session, path, at);
        let (line, character) = (at["line"].as_u64().unwrap_or(0), at["character"].as_u64().unwrap_or(0));
        match enclosing_in(&self.files[path], line, character) {
            Some((name, kind, _, _, holder)) => Described { name, kind: kind_name(&kind).to_string(), path: place.path, line: place.line, holder: holder.map(|h| kind_name(&h).to_string()) },
            // No outline entry names this place (an impl block's keyword, a server without an
            // outline): the line says what it is.
            None => Described { name: place.text.trim_end_matches('{').trim().to_string(), kind: "symbol".into(), path: place.path, line: place.line, holder: None },
        }
    }
}

/// The graph around the symbol at char offset `pos` of `path`, whose text is `text`.
pub fn build(session: &mut Session, path: &Path, text: &Rope, pos: usize, depth: usize) -> Result<Graph, String> {
    let uri = lsp::path_to_uri(path);
    let here = |utf8: bool| json!({ "textDocument": { "uri": uri }, "position": lsp::to_position(text, pos, utf8) });
    // The symbol itself: where its definition is, so a call site names the same node.
    let definition = session.ask("textDocument/definition", here, || Pending::Definition)?;
    let (def_path, def_at) = lsp::locations(&definition).into_iter().next().unwrap_or_else(|| (path.to_path_buf(), lsp::to_position(text, pos, session.utf8())));
    let mut outlines = Outlines::default();
    let root = outlines.describe(session, &def_path, &def_at);

    let mut graph = Graph::default();
    graph.root = graph.node(&root.name, &root.kind, &root.path, root.line);

    // Callers and callees; a symbol that is not a function has none.
    let mut failed = Vec::new();
    for outgoing in [false, true] {
        match calls::tree(session, path, text, pos, outgoing, depth) {
            Ok(rows) => graph.add_calls(&rows, outgoing),
            Err(e) => failed.push(e),
        }
    }

    // What implements an interface, or what a type implements. An interface (or a method of one)
    // is implemented by what the server lists; for anything else the server lists what it
    // implements.
    match session.ask("textDocument/implementation", here, || Pending::Definition) {
        Ok(result) => {
            let mut found = Vec::new();
            for (p, at) in lsp::locations(&result) {
                let d = outlines.describe(session, &p, &at);
                found.push((d.name, d.kind, d.path, d.line));
            }
            let abstract_ = root.kind == "interface" || root.holder.as_deref() == Some("interface");
            graph.add_implementations(&found, abstract_);
        }
        Err(e) => failed.push(e),
    }
    // Both kinds of answer failed: the server cannot say anything about this symbol.
    if failed.len() == 3 {
        return Err(failed.remove(0));
    }
    Ok(graph)
}

/// `codeos graph`: the graph around the symbol at `target`, printed as `format`.
pub fn query(sessions: &mut Sessions, target: &str, depth: usize, format: &str) -> Result<Output, String> {
    let (file, line, col) = parse_target(target)?;
    let path = full_path(&file)?;
    let session = sessions.for_path(&path)?;
    let text = session.doc(&path)?;
    let pos = char_at(&text, line, col)?;
    let graph = build(session, &path, &text, pos, depth)?;
    let shown = match format {
        "text" => graph.text(),
        "mermaid" => graph.mermaid(),
        "json" => format!("{}\n", graph.json()),
        other => return Err(format!("--format is one of {}, not {other}", FORMATS.join(", "))),
    };
    let mut json = graph.json();
    json["server"] = json!(session.program);
    json["root"] = json!(graph.root);
    Ok(Output { text: shown, json })
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn row(name: &str, line: usize, depth: usize) -> Row {
        Row { name: name.into(), path: "src/a.rs".into(), line: 99, column: 1, sites: vec![(99, 1)], depth, recursive: false, home: ("src/a.rs".into(), line, 4), kind: "function" }
    }

    /// `root` with callers `main` and `check`, the callee `split`, and `check` also called by
    /// `split`; and a type `Impl` found twice.
    fn built() -> Graph {
        let mut g = Graph::default();
        g.root = g.node("parse", "function", "src/a.rs", 10);
        g.add_calls(&[row("parse", 10, 0), row("main", 3, 1), row("check", 20, 1), row("run", 40, 2)], false);
        g.add_calls(&[row("parse", 10, 0), row("split", 50, 1), row("check", 20, 2)], true);
        g.add_implementations(&[("Impl".into(), "struct".into(), "src/i.rs".into(), 7), ("Impl".into(), "struct".into(), "src/i.rs".into(), 7)], true);
        g
    }

    #[test]
    fn a_place_is_one_node_and_an_edge_is_listed_once() {
        // spec: symbol-graph.AC-001
        let g = built();
        let ids: Vec<&str> = g.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["src/a.rs:10", "src/a.rs:3", "src/a.rs:20", "src/a.rs:40", "src/a.rs:50", "src/i.rs:7"]);
        let edges: Vec<(&str, &str, &str)> = g.edges.iter().map(|e| (e.from.as_str(), e.to.as_str(), e.kind)).collect();
        assert_eq!(
            edges,
            [
                ("src/a.rs:3", "src/a.rs:10", "calls"),
                ("src/a.rs:20", "src/a.rs:10", "calls"),
                ("src/a.rs:40", "src/a.rs:20", "calls"),
                ("src/a.rs:10", "src/a.rs:50", "calls"),
                ("src/a.rs:50", "src/a.rs:20", "calls"),
                ("src/i.rs:7", "src/a.rs:10", "implements"),
            ]
        );
        // A function calling itself adds no edge.
        let mut again = built();
        again.add_calls(&[row("parse", 10, 0), row("parse", 10, 1)], false);
        assert_eq!(again.edges.len(), g.edges.len());
    }

    #[test]
    fn text_has_a_section_for_each_kind_of_neighbor() {
        // spec: symbol-graph.AC-002
        let g = built();
        assert_eq!(
            g.text(),
            "symbol\n  src/a.rs:10  parse (function)\n\
             callers\n  src/a.rs:3  main (function)\n  src/a.rs:20  check (function)\n    src/a.rs:40  run (function)\n\
             callees\n  src/a.rs:50  split (function)\n    src/a.rs:20  check (function)\n\
             implemented by\n  src/i.rs:7  Impl (struct)\n"
        );
        // A root alone has only its own section; what it implements is its own section.
        let mut lone = Graph::default();
        lone.root = lone.node("Type", "struct", "src/t.rs", 1);
        assert_eq!(lone.text(), "symbol\n  src/t.rs:1  Type (struct)\n");
        lone.add_implementations(&[("impl Show for Type".into(), "object".into(), "src/t.rs".into(), 9)], false);
        assert_eq!(lone.text(), "symbol\n  src/t.rs:1  Type (struct)\nimplements\n  src/t.rs:9  impl Show for Type (object)\n");
    }

    #[test]
    fn calls_into_dependencies_and_variants_are_left_out_with_what_is_under_them() {
        let mut g = Graph::default();
        g.root = g.node("parse", "function", "src/a.rs", 10);
        let mut outside = row("push", 5, 1);
        outside.home.0 = "/home/u/.rustup/lib/vec.rs".into();
        let mut variant = row("Some", 6, 1);
        variant.kind = "enum member";
        g.add_calls(&[row("parse", 10, 0), outside, row("grow", 7, 2), variant, row("split", 8, 1), row("trim", 9, 2)], true);
        assert_eq!(g.text(), "symbol\n  src/a.rs:10  parse (function)\ncallees\n  src/a.rs:8  split (function)\n    src/a.rs:9  trim (function)\n");
    }

    #[test]
    fn a_recursive_cycle_is_marked_not_followed() {
        let mut g = Graph::default();
        g.root = g.node("a", "function", "src/a.rs", 1);
        let mut again = row("a", 1, 2);
        again.recursive = true;
        g.add_calls(&[row("a", 1, 0), row("b", 2, 1), again], false);
        assert_eq!(g.text(), "symbol\n  src/a.rs:1  a (function)\ncallers\n  src/a.rs:2  b (function)\n    src/a.rs:1  a (function)  (recursive)\n");
        // a calls b and b calls a.
        assert_eq!(g.edges.len(), 2);
    }

    #[test]
    fn mermaid_is_a_flowchart_of_every_node_and_edge() {
        // spec: symbol-graph.AC-003
        let m = built().mermaid();
        assert!(m.starts_with("flowchart LR\n  n0([\"parse<br>a.rs:10\"])\n  n1[\"main<br>a.rs:3\"]\n"), "{m}");
        assert!(m.contains("  n5[\"Impl<br>i.rs:7\"]\n"), "{m}");
        assert!(m.contains("  n1 -->|calls| n0\n"), "{m}");
        assert!(m.contains("  n5 -.->|implements| n0\n"), "{m}");
        assert_eq!(m.lines().filter(|l| l.contains("|calls|") || l.contains("|implements|")).count(), 6);
        // The preview draws it.
        let drawn = crate::preview::mermaid::render(&m, 100).unwrap();
        let drawn = drawn.iter().map(|l| l.to_string()).collect::<Vec<_>>().join("\n");
        assert!(drawn.contains("parse") && drawn.contains("Impl") && drawn.contains("implements"), "{drawn}");
        // Quotes and angle brackets in a name do not break it.
        let mut g = Graph::default();
        g.root = g.node("Vec<\"T\">", "struct", "a.rs", 1);
        let m = g.mermaid();
        assert_eq!(m, "flowchart LR\n  n0([\"Vec#60;#quot;T#quot;#62;<br>a.rs:1\"])\n");
        assert!(crate::preview::mermaid::render(&m, 80).is_ok());
    }

    #[test]
    fn json_edges_name_node_ids() {
        // spec: symbol-graph.AC-004
        let j = built().json();
        let ids: HashSet<&str> = j["nodes"].as_array().unwrap().iter().map(|n| n["id"].as_str().unwrap()).collect();
        assert_eq!(ids.len(), 6);
        for e in j["edges"].as_array().unwrap() {
            assert!(ids.contains(e["from"].as_str().unwrap()) && ids.contains(e["to"].as_str().unwrap()), "{e}");
        }
        assert_eq!(j["nodes"][0], json!({ "id": "src/a.rs:10", "name": "parse", "kind": "function", "path": "src/a.rs", "line": 10 }));
        assert_eq!(j["edges"][5], json!({ "from": "src/i.rs:7", "to": "src/a.rs:10", "kind": "implements" }));
    }
}
