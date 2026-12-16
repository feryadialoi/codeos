# Preview from pipes and for agents

`codeos graph ... --format mermaid | codeos preview` should draw the graph. On 2026-12-16 it
printed the usage instead, `codeos graph` panicked on the closed pipe, a node with 34
callers was drawn 201 rows by 282 columns because every arrow had its own lane, and an
agent over MCP had no way to draw a diagram at all: there is no preview tool, and in
run_code `tools.graph({format: "mermaid"})` gave JSON. Asked by 兴来大人 on 2026-12-16.

## Requirements

- R-001: `codeos preview` with no file, or with `-`, reads the text from stdin.
  - AC-001: Given `flowchart LR\n  A --> B` on stdin, when `codeos preview --plain` runs with
    no file, then the output is the drawn diagram with boxes A and B, not the usage.
- R-002: Text read from stdin, or from a file whose name does not end in `.md` or
  `.markdown`, is drawn as one Mermaid diagram when its first word (after front matter and
  `%%` lines) is a diagram type the preview draws (`flowchart`, `graph`,
  `sequenceDiagram`, ...); otherwise it is read as Markdown.
  - AC-002: Given a file named without an extension that holds `flowchart LR\n  A --> B`,
    when `codeos preview --plain` runs on it, then A and B are drawn as boxes.
  - AC-003: Given `# Title` on stdin, when `codeos preview --plain` runs, then the output is
    the Markdown heading, not a diagram error.
- R-003: When the reader of stdout goes away (a closed pipe), the query commands
  (`refs`, `graph`, ...) and `codeos preview` stop quietly: no panic and no message.
  - AC-004: Given the output of a query written to a closed pipe, then writing stops with
    no panic and the command reports it as a closed pipe.
- R-004: When 3 or more arrows enter the same box with the same label, line style and
  arrowhead, they enter at one point and share one lane, and the label is written once.
  Two such arrows are drawn as before.
  - AC-005: Given `flowchart LR` with 6 nodes each joined to `T` by `-->|calls|`, then
    `calls` is written once, there is one arrowhead, and the drawing is as wide as with 3
    such nodes: one lane however many come in.
  - AC-006: Given 2 nodes joined to `T` by `-->|calls|`, then `calls` is written twice.
- R-005: The MCP tool `preview` takes `text` (Markdown, or one Mermaid diagram read as in
  R-002) and an optional `width`, and answers the drawn text with no colors.
  - AC-007: Given the tool call `preview {text: "flowchart LR\n  A --> B"}`, then the answer
    holds the boxes A and B.
- R-006: In run_code, a tool given `format` `text` or `mermaid` answers that text, not its
  JSON form.
  - AC-008: Given `tools.graph({..., format: "mermaid"})` in run_code, then the answer is a
    string that starts with `flowchart`.
- R-007: `docs/agents.md`, `README.md` and the `codeos-code-intel` skill show the pipe
  `codeos graph ... --format mermaid | codeos preview` and name the `preview` tool.
  - AC-009: Given those three files, then each holds `| codeos preview` and `preview`
    as a tool.
