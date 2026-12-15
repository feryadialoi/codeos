# Type definition for agents

`codeos typedef <file>:<line>:<column>` and the MCP tool `type_definition` give agents the
answer the editor's Go to Type Definition already shows: from a variable, parameter or
expression to the definition of its type. Asked by 兴来大人 on 2026-12-15. `def` on a
variable only reaches the line that declares the variable; the type needs a second step.

It is one request, `textDocument/typeDefinition`, answered the way `codeos def` is.

## Requirements

- R-001: `codeos typedef <file>:<line>:<column>` prints each type definition as
  `path:line:column  text`, with no repeats; `--json` prints
  `{"ok": true, "server": ..., "type_definitions": [{path, line, column, text}]}`.
  - AC-001: Given the Rust variable `x` in `let x = Foo::new();`, when `codeos typedef` is
    run on it, then the line `struct Foo` is listed.
  - AC-002: Given a Go variable of a struct type, when `codeos typedef` is run on it, then
    the `type ... struct` line is listed.
- R-002: The MCP tool `type_definition` takes `file`, `line` and `column` and answers as
  `codeos typedef`. It goes through the project's daemon like the other queries.
  - AC-003: Given the tool call `type_definition {file, line, column}`, then the command is
    `typedef <file>:<line>:<column>`.
- R-003: `docs/agents.md`, the agent tutorial, `README.md` and the `codeos-code-intel` skill
  list the command and the tool.
  - AC-004: Given those four files, then each names `codeos typedef` (the README `typedef`)
    and the `type_definition` tool.
