# Symbol graph

`codeos graph <file>:<line>:<column>` and the MCP tool `graph` draw the neighborhood of one
symbol as a graph: the symbol, who calls it, what it calls, and what implements it or what it
implements. Asked by 兴来大人 on 2026-12-15. It is never a graph of the whole project: only
what the language server reaches from the one symbol, a few levels out.

It joins answers codeos already has: the call hierarchy (`codeos calls`, `src/calls.rs`) and
implementations (`codeos impl`, `src/query.rs`), each node named by the file's outline.
The code is in `src/graph.rs`.

## Requirements

- R-001: `codeos graph <file>:<line>:<column> [--depth N] [--format text|mermaid|json]`
  builds a graph with the symbol at the position as its root. Nodes are the symbol, its
  callers and callees (`--depth` levels of calls, 1 to 3, default 1) and the types that
  implement it or the interfaces and impl blocks of a type. Edges are `calls` (from the
  caller to the callee) and `implements` (from the implementer to the interface). A node is
  one place: nodes with the same `path:line` are one node, and an edge is listed once.
  - AC-001: Given a graph built from a root, two callers of it, one callee that is also a
    caller, and an implementer found twice, when it is built, then each `path:line` is one
    node and each edge is listed once.
- R-002: `--format text` (the default) prints the graph as an indented tree in sections: the
  symbol, `callers`, `callees`, `implemented by` and `implements`, one
  `path:line  name (kind)` per node, a section only when it has nodes.
  - AC-002: Given a built graph, when it is printed as text, then the sections and their
    indented rows are as above and an empty section is left out.
- R-003: `--format mermaid` prints a `flowchart LR` that `codeos preview` draws: one node per
  graph node with its name as the label (the root in a stadium shape), one link per edge
  labeled `calls` (solid) or `implements` (dotted). Labels with quotes or angle brackets are
  escaped so the diagram still parses.
  - AC-003: Given a built graph, when it is printed as mermaid, then the text starts with
    `flowchart LR`, holds every node and edge, and `codeos preview` renders it as a diagram.
- R-004: `--format json` prints `{"nodes": [{id, name, kind, path, line}], "edges": [{from,
  to, kind}]}`, `id` being `path:line`; `--json` wraps it as `{"ok": true, "server": ...,
  "root": id, "nodes": ..., "edges": ...}` like the other commands.
  - AC-004: Given a built graph, when it is printed as JSON, then every edge's `from` and
    `to` is a node's `id`.
- R-005: On a Rust trait the graph has `implements` edges from its impl blocks to it, and on
  a Go interface from the structs that implement it. A caller of a function is a node with a
  `calls` edge to it.
  - AC-005: Given the Rust trait `Source` in `src/pr.rs`, when `codeos graph` is run on its
    name, then `impl Source for GitHub` and `impl Source for Fake` are nodes with an
    `implements` edge to `Source`.
  - AC-006: Given a Go module with an interface, two structs that implement it and a
    function that calls a method of the interface, when `codeos graph` is run on the
    interface, then both structs are nodes with an `implements` edge to it.
  - AC-007: Given a Go function called by another function, when `codeos graph` is run on
    it, then the caller is a node with a `calls` edge to it.
- R-006: `--depth` accepts 1 to 3; anything else is an error naming the range.
  - AC-008: Given `--depth 4`, when `codeos graph` is run, then it fails and says the depth
    is from 1 to 3.
- R-007: The MCP tool `graph` takes `file`, `line`, `column`, and optionally `depth` and
  `format`, and answers as `codeos graph`. It goes through the project's daemon.
  - AC-009: Given the tool call `graph {file, line, column, depth, format}`, then the command
    is `graph <file>:<line>:<column> --depth <n> --format <f>`.
- R-008: `docs/agents.md`, the agent tutorial, `README.md` and the `codeos-code-intel` skill
  list the command and the tool.
  - AC-010: Given those four files, when they are read, then each names `codeos graph` or the
    `graph` tool.
