# Code actions

Agents list and apply the language server's quick fixes and refactors (the actions the editor
offers in Refactor / Quick Fix, `Space a`): add a missing import, extract a variable, inline
a function. Asked by 兴来大人 on 2026-12-15.

`codeos fix` lists the actions at a position or range, numbered. With `--apply` it runs one,
saves the files it changed and prints what changed and the diagnostics after. The same two
steps are the MCP tools `code_actions` and `apply_code_action`. The editor and the command
share the code that orders actions (`lsp::order_code_actions`), and `codeos fix` and
`codeos imports` share the code that asks for actions, resolves one, runs its command and
writes its edits to disk (`src/actions.rs`).

## Requirements

- R-001: `codeos fix <file>:<line>:<column> [--end <line>:<column>] [--json]` lists the code
  actions the language server offers there, numbered from 1 in the order the editor shows
  them (preferred fixes, then quick fixes, then refactors, then the rest, each in the
  server's order; disabled actions left out). Each line has the number, the kind
  (`quickfix`, `refactor.extract`, `refactor.inline`, ...), the title, and the diagnostic it
  fixes with its line and column. `--json` gives the same as `actions: [{number, kind, title,
  preferred, diagnostics: [{line, column, severity, message}]}]`. The problems that touch the
  range go to the server as the action's context, as the editor does.
  - AC-001: Given a Go file that uses `strings.ToUpper` without importing `strings`, when the
    actions are listed at the use, then one is a quickfix whose title names the `strings`
    import and the line says which diagnostic it fixes.
  - AC-002: Given a Rust function with `let n = 2 + 3 * 4;`, when the actions are listed over
    `3 * 4`, then an `refactor.extract` action titled `Extract into variable` is listed, and
    `--json` has its number, kind and title.
- R-002: `--apply <number|exact title>` runs one action: it asks the server to resolve it when
  it has no edit yet, writes its edit to disk, runs the action's command with `workspace/executeCommand` and writes the edits the
  server sends back as `workspace/applyEdit`, then prints each file with the lines changed,
  and the diagnostics of those files after, like `codeos edit`. `--json` has `files: [{path,
  first, last}]`, `errors`, `warnings` and `diagnostics`.
  - AC-003: Given the Go file of AC-001, when the import action is applied by its number, then
    the file imports `strings`, the output names the file and its changed lines and says
    `Diagnostics: none`, and `go build` succeeds.
  - AC-004: Given the Rust function of AC-002, when the extract action is applied by its exact
    title, then the file has a new `let` for `3 * 4` used in place of it, and `cargo check`
    succeeds on the crate.
- R-003: An action given by title must match one title exactly; when several actions have it
  the command stops and lists their numbers. A number outside the list, a title that matches
  nothing, and a position with no action each stop with a message that lists the actions (or
  says there are none) and write nothing. Exit code 1.
  - AC-005: Given the Go file of AC-001, when `--apply 99` and `--apply "no such action"`
    run, then neither changes the file, both exit with 1 and say how many actions there are;
    and given a position where the server offers nothing, then the listing says `No code
    actions at` it and an apply says there are none.
- R-004: The MCP tools `code_actions` {file, line, column, end_line?, end_column?} and
  `apply_code_action` {file, line, column, end_line?, end_column?, action} run the command
  above (`action` is the number or the exact title); the first is read-only, the second
  writes files.
  - AC-006: Given tool arguments, when they become a command line, then `code_actions` is
    `codeos fix file:l:c [--end l:c]` and `apply_code_action` adds `--apply <action>` (a
    number given as a JSON number or string alike); an `apply_code_action` with no action, or
    an end line without an end column, is refused. The tools answer from the MCP server's own
    language servers, which stay warm between calls.
  - AC-007: Given the MCP tool list, when it is read, then it holds `code_actions` as
    read-only and `apply_code_action` as writing.
- R-005: Docs list the command and the tools: `docs/agents.md`, `README.md`, the tutorial page
  `docs/tutorial/11-ai-agent-cli-and-mcp.md` and the `codeos-code-intel` skill.
  - AC-008: Given those four files, when they are read, then each names `codeos fix` or
    `code_actions` and `apply_code_action`.
