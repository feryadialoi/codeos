# Safe delete

Delete a symbol only when nothing uses it. Asked by 兴来大人 on 2026-12-15.

`codeos edit safe-delete <file> <symbol> [--force] [--json]` and the MCP tool `safe_delete`
(`file`, `symbol`, `force`) find the uses of a symbol through the language server
(`textDocument/references`) and delete it only when there are none. The code is in
`src/safedelete.rs`; the symbol is a name path as in `codeos edit replace`.

## Requirements

- R-001: A symbol with no uses is deleted with its doc comments and attributes (the lines
  `codeos edit replace` would replace), the file is saved, and the command prints the lines it
  removed and the file's diagnostics after the edit. Its own declaration and uses inside its own
  body (recursion) are not uses.
  - AC-001: Given a Rust function that nothing calls, when it is safe-deleted, then it is gone
    from the file with its doc comment, and the output lists the lines removed.
  - AC-002: Given a Rust function that only calls itself, when it is safe-deleted, then it is
    deleted.
  - AC-003: Given an unused Go function with a doc comment, when it is safe-deleted, then it is
    gone from the file with its doc comment.
- R-002: The deletion leaves no double blank line and no blank line right after an opening
  brace or right before a closing one.
  - AC-004: Given an unused function between two others, and one that is the last in its
    `impl` block, when each is safe-deleted, then one blank line separates the neighbors and the
    block has no blank line before its closing brace.
- R-003: A symbol with uses is not deleted. Each use is listed as `path:line:column  text`, the
  file is not changed, and the exit code is 1 (`ok: false` and the list under `uses` with
  `--json`).
  - AC-005: Given a Rust function called from another function, when it is safe-deleted, then
    the file is unchanged, the call is listed with its path, line, column and text, and the exit
    code is 1.
  - AC-006: Given a Go function called from another function, when it is safe-deleted, then the
    file is unchanged and the call is listed.
- R-004: `--force` deletes the symbol anyway and lists the uses that now break, then the
  diagnostics after the edit.
  - AC-007: Given a used Rust function, when it is safe-deleted with `--force`, then it is gone,
    the use is listed under the heading of uses that now break, and the exit code is 0.
- R-005: A trait or interface, and a method declared in one, is not deleted while types
  implement it: they are found with `textDocument/implementation`, listed like uses, and
  `--force` deletes anyway. A test function is deleted like any function without uses: nothing
  calls it.
  - AC-008: Given a Rust trait with one implementation and no other use, when it is
    safe-deleted, then it is refused and the `impl` is listed.
  - AC-009: Given a Rust `#[test]` function, when it is safe-deleted, then it is deleted with its
    attribute.
- R-006: The command and the tool are documented: `docs/agents.md`, the MCP tutorial page, the
  `codeos-code-intel` skill and the README name `safe-delete` and `safe_delete`, and the tool
  is in the MCP tool list.
  - AC-010: Given the docs, the skill and the README, when they are read, then each names the
    command or the tool.
  - AC-011: Given the MCP tool `safe_delete` with a file, a symbol and `force`, when it is
    turned into a command, then it is `codeos edit safe-delete <file> <symbol> --force`.
