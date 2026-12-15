//! `codeos graph` against real language servers (specs/symbol-graph.md). Each test needs its
//! server (rust-analyzer, gopls); where it is not installed the test says so and passes, since
//! the answer is the server's and there is nothing of ours to check without it.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// Runs `codeos graph <target> <extra>... --no-daemon` in `dir`: its output and whether it
/// succeeded; None when the server is not installed.
fn run(dir: &Path, target: &str, extra: &[&str]) -> Option<(bool, String, String)> {
    let out = Command::new(env!("CARGO_BIN_EXE_codeos")).args(["graph", target]).args(extra).arg("--no-daemon").current_dir(dir).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    if stderr.contains("is not installed") {
        eprintln!("skipped: {stderr}");
        return None;
    }
    Some((out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), stderr))
}

/// The graph of `target` as JSON: (nodes, edges).
fn graph(dir: &Path, target: &str) -> Option<(Vec<Value>, Vec<Value>)> {
    let (ok, out, err) = run(dir, target, &["--format", "json"])?;
    assert!(ok, "codeos graph {target} failed: {err}");
    let v: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    Some((v["nodes"].as_array().unwrap().clone(), v["edges"].as_array().unwrap().clone()))
}

/// `file:line:column` of the first line of `file` (under the crate) starting with `prefix`,
/// at `word` in it.
fn at(file: &str, prefix: &str, word: &str) -> String {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(file)).unwrap();
    let (i, line) = text.lines().enumerate().find(|(_, l)| l.starts_with(prefix)).unwrap_or_else(|| panic!("{prefix} not in {file}"));
    format!("{file}:{}:{}", i + 1, line.find(word).unwrap() + 1)
}

/// The id of the node whose name contains `name`.
fn id_of(nodes: &[Value], name: &str) -> String {
    nodes.iter().find(|n| n["name"].as_str().unwrap().contains(name)).unwrap_or_else(|| panic!("no node {name} in {nodes:?}"))["id"].as_str().unwrap().to_string()
}

fn has_edge(edges: &[Value], from: &str, to: &str, kind: &str) -> bool {
    edges.iter().any(|e| e["from"] == from && e["to"] == to && e["kind"] == kind)
}

/// A Go module: an interface, two structs that implement it, a function that calls it and a
/// function that calls that.
fn go_module(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("codeos-graph-{test}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("go.mod"), "module example.com/shapes\n\ngo 1.21\n").unwrap();
    std::fs::write(
        dir.join("shapes.go"),
        "package shapes\n\ntype Shape interface {\n\tArea() float64\n}\n\ntype Square struct{ side float64 }\n\nfunc (s Square) Area() float64 { return s.side * s.side }\n\ntype Circle struct{ r float64 }\n\nfunc (c Circle) Area() float64 { return 3 * c.r * c.r }\n\nfunc Total(s Shape) float64 { return s.Area() }\n\nfunc Report(s Shape) float64 { return Total(s) }\n",
    )
    .unwrap();
    dir
}

#[test]
fn a_rust_trait_has_its_impl_blocks_as_implementers() {
    // spec: symbol-graph.AC-005
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let Some((nodes, edges)) = graph(root, &at("src/pr.rs", "pub trait Source", "Source")) else { return };
    let source = id_of(&nodes, "Source");
    for name in ["impl Source for GitHub", "impl Source for Fake"] {
        let node = id_of(&nodes, name);
        assert!(has_edge(&edges, &node, &source, "implements"), "{name}: {edges:?}");
    }
}

#[test]
fn a_go_interface_has_its_structs_as_implementers() {
    // spec: symbol-graph.AC-006
    let dir = go_module("interface");
    let found = graph(&dir, "shapes.go:3:6");
    std::fs::remove_dir_all(&dir).ok();
    let Some((nodes, edges)) = found else { return };
    let shape = id_of(&nodes, "Shape");
    for name in ["Square", "Circle"] {
        let node = id_of(&nodes, name);
        assert!(has_edge(&edges, &node, &shape, "implements"), "{name}: {edges:?}");
    }
}

#[test]
fn a_go_function_has_its_caller_as_a_node() {
    // spec: symbol-graph.AC-007
    let dir = go_module("caller");
    let found = graph(&dir, "shapes.go:15:6");
    let text = run(&dir, "shapes.go:15:6", &[]);
    let mermaid = run(&dir, "shapes.go:15:6", &["--format", "mermaid"]);
    std::fs::remove_dir_all(&dir).ok();
    let Some((nodes, edges)) = found else { return };
    let (total, report) = (id_of(&nodes, "Total"), id_of(&nodes, "Report"));
    assert!(has_edge(&edges, &report, &total, "calls"), "{edges:?}");
    // The text and the mermaid name the same neighbors.
    let (_, text, _) = text.unwrap();
    assert!(text.contains("callers\n  ") && text.contains("Report"), "{text}");
    let (_, mermaid, _) = mermaid.unwrap();
    assert!(mermaid.starts_with("flowchart LR\n") && mermaid.contains("|calls|"), "{mermaid}");
}

#[test]
fn a_depth_beyond_three_is_refused() {
    // spec: symbol-graph.AC-008
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target = at("src/pr.rs", "pub trait Source", "Source");
    let (ok, _, err) = run(root, &target, &["--depth", "4"]).unwrap();
    assert!(!ok);
    assert!(err.contains("1 to 3"), "{err}");
}

#[test]
fn the_mermaid_graph_is_drawn_by_the_preview() {
    // spec: symbol-graph.AC-003
    let dir = go_module("preview");
    let target = "shapes.go:3:6";
    let mermaid = run(&dir, target, &["--format", "mermaid"]);
    let Some((ok, mermaid, err)) = mermaid else {
        std::fs::remove_dir_all(&dir).ok();
        return;
    };
    assert!(ok, "{err}");
    std::fs::write(dir.join("graph.md"), format!("# Shape\n\n```mermaid\n{mermaid}```\n")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_codeos")).args(["preview", "graph.md", "--plain", "--width", "100"]).current_dir(&dir).output().unwrap();
    std::fs::remove_dir_all(&dir).ok();
    let drawn = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(drawn.contains("Square") && drawn.contains("Circle") && drawn.contains("Shape") && drawn.contains("implements"), "{drawn}");
}

#[test]
fn the_docs_and_the_skill_list_the_command_and_the_tool() {
    // spec: symbol-graph.AC-010
    let read = |f: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(f)).unwrap();
    for f in ["docs/agents.md", "docs/tutorial/11-ai-agent-cli-and-mcp.md", "skills/codeos-code-intel/SKILL.md"] {
        let text = read(f);
        assert!(text.contains("codeos graph"), "{f} does not list codeos graph");
        assert!(text.contains("`graph`"), "{f} does not list the graph tool");
    }
    assert!(read("README.md").contains("`codeos graph "), "README.md does not list codeos graph");
}
