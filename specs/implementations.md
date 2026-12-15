# Implementations for agents

`codeos impl <file>:<line>:<column>` and the MCP tool `implementations` give agents the
answer the editor's Go to Implementation (`gi`, `Cmd+F12`) already shows: which types
implement an interface or trait. Asked by 兴来大人 on 2026-12-15, after finding that agents
had no way to ask it: `refs` on a Go interface never reaches the types that implement it,
since Go types do not name the interfaces they satisfy.

It is one request, `textDocument/implementation`, answered the way `codeos def` is.

## Requirements

- R-001: `codeos impl <file>:<line>:<column>` prints each implementation as
  `path:line:column  text`, sorted by place, with no repeats; `--json` prints
  `{"ok": true, "server": ..., "implementations": [{path, line, column, text}]}`.
  - AC-001: Given the Rust trait `Source` in `src/pr.rs`, when `codeos impl` is run on its
    name, then `impl Source for GitHub` and `impl Source for Fake` are listed.
- R-002: On a concrete type the answer is the server's: gopls lists the interfaces the type
  implements, rust-analyzer lists its impl blocks. No other request is made.
  - AC-002: Given the Rust struct `GitHub`, when `codeos impl` is run on its name, then
    `impl Source for GitHub` is listed.
  - AC-003: Given a Go interface, when `codeos impl` is run on its name, then the structs
    that implement it are listed.
- R-003: The MCP tool `implementations` takes `file`, `line` and `column` and answers as
  `codeos impl`. It goes through the project's daemon like the other queries.
  - AC-004: Given the tool call `implementations {file, line, column}`, then the command is
    `impl <file>:<line>:<column>`.
- R-004: `docs/agents.md`, the agent tutorial, `README.md` and the `codeos-code-intel` skill
  list the command and the tool.
