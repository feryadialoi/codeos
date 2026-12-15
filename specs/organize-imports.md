# Organize imports

After an edit, an agent removes unused imports and sorts the rest through the language
server, the way Organize Imports does in an IDE. Asked by 兴来大人 on 2026-12-15.

`codeos imports <file>... [--json]` asks each file's language server for the code action
`source.organizeImports` over the whole file, applies what it returns (resolving the action
first when the server sends it without an edit, and running its command when it has one),
saves the file and prints the lines it changed. It is the MCP tool `organize_imports`. The
code action steps (ask, resolve, run a command, apply the edit) live in `src/actions.rs`,
which `codeos fix` uses too.

## Requirements

- R-001: `codeos imports <file>...` removes the imports the server reports unused and sorts
  the rest, saves each file, and prints for each file its path, the number of lines removed
  and added, and those lines (`-` and `+`). `--json` prints one object with a `files` list.
  - AC-001: Given a Go file importing `os` and `fmt` that uses only `fmt`, when
    `codeos imports main.go` runs (gopls), then the file no longer imports `os`, the output
    names `main.go` with the removed `"os"` line, and the exit code is 0.
- R-002: A file whose imports the server leaves as they are prints `already organized` and is
  not written.
  - AC-002: Given the Go file of AC-001 after it was organized, when `codeos imports` runs
    again, then the output says `already organized` and the file's bytes and modification
    time are unchanged.
- R-003: A server that does not offer `source.organizeImports` is reported for that file only
  (`<file>: <server> does not organize imports`); the other files are still done. A file with
  no language server is reported with the reason. The command fails (exit 1) only when every
  file failed with an error.
  - AC-003: Given the capabilities of a server whose code action kinds lack
    `source.organizeImports`, when support is checked, then it is not supported; given a server
    that lists the kind, or lists no kinds, then it is. Given two files, one organized and one
    for a server without the action, then the result lists both and the first is saved.
- R-004: An action the server sends without an edit is resolved (`codeAction/resolve`) when it
  can; an action with a command runs it (`workspace/executeCommand`) and the edits the server
  sends back as `workspace/applyEdit` are applied too. The edits are saved through the same
  functions `codeos fix` uses.
  - AC-004: Given a code action with an edit, one with data and a resolve provider, and one
    with a command, when the next step is chosen, then they are applied, resolved and run, in
    that order of need.
- R-005: The MCP tool `organize_imports` takes `files` (a list) and answers like the command.
  - AC-005: Given `{"files": ["a.go", "b.ts"]}`, when the tool is called, then it runs
    `imports a.go b.ts`; the tool list names `organize_imports`.
- R-006: For TypeScript the same command works through typescript-language-server.
  - AC-006: Given a TypeScript file with an unused import, when `codeos imports` runs, then
    the import is gone. The test passes with a note where the server is not installed.
- R-007: For Rust the answer is what rust-analyzer gives: it does not offer
  `source.organizeImports` (it merges and sorts imports through its own assists, not as that
  source action), and the command says so for that file.
  - AC-007: Given a Rust file with an unused import, when `codeos imports` runs, then the file
    is reported, with `already organized` or the lines changed, or as not supported, and the
    file is a valid Rust file afterwards.
- R-008: The docs list the command and the tool: `docs/agents.md`, the tutorial page
  `docs/tutorial/11-ai-agent-cli-and-mcp.md`, `README.md` and the codeos-code-intel skill.
  - AC-008: Given those four files, when read, then each names `codeos imports`, and the
    two docs name `organize_imports`.
