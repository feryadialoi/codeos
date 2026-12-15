# Project problems

Every error and warning in the project in one call, like the Problems view of an IDE.
`codeos diagnostics` needs the files named; `codeos problems` finds them. Asked by 兴来大人 on
2026-12-15.

`codeos problems [<dir>] [--severity error|warning] [--json]` and the MCP tool `problems`
(`dir`, `severity`, both optional) list the problems of the project at `<dir>` (the current
folder by default). Where a language server answers `workspace/diagnostic` it is asked once;
otherwise every source file of the project's languages is opened in its server and the
diagnostics are collected the way `codeos diagnostics` collects them (`src/problems.rs`,
`query::collect_diagnostics`). The file list is the one Go to File uses, so `.gitignore` is
honored.

## Requirements

- R-001: `codeos problems` lists the errors and warnings of every source file of the project,
  also of files nobody opened, one per line as `path:line:column  severity  message [source]`
  like `codeos diagnostics`, sorted by file then line, followed by a count line
  `N errors, M warnings in K files` (singular for 1: `1 error, 1 warning in 1 file`), K being
  the files that have a problem. Paths are relative to `<dir>`.
  - AC-001: Given a Rust crate whose `src/lib.rs` declares `mod util;` and whose `src/util.rs`
    (never opened) has a use of a moved value and an unused variable, when `codeos problems`
    runs in it, then the error and the warning are listed under `src/util.rs`, the error
    first, and the count line is `1 error, 1 warning in 1 file`.
  - AC-002: Given a Go module with an undefined name in `main.go` and, in the package `util`,
    a Printf call whose argument has the wrong type (gopls's printf warning), when
    `codeos problems` runs in it, then both are listed, sorted by file, and the count line
    says 1 error, 1 warning in 2 files.
- R-002: For Rust the problems include what `cargo check` reports (rust-analyzer's flycheck),
  not only what the server finds by itself.
  - AC-003: Given the Rust crate of AC-001, whose use of a moved value only `cargo check`
    finds, when `codeos problems` runs, then that error is listed.
- R-003: `--severity error` lists the errors only and `--severity warning` the warnings only;
  the count line counts what is listed. Any other value is an error.
  - AC-004: Given the Go module of AC-002, when it runs with `--severity error`, then only the
    error is listed and the count line is `1 error, 0 warnings in 1 file`; with
    `--severity warning` only the warning; with `--severity info` the command fails. Given the
    folder's name from the folder above, `--json` has `errors`, `warnings`, `files`, `total`
    and `problems` with paths relative to that folder.
- R-004: The files come from the file list Go to File uses: `.gitignore` is honored, `.git` is
  left out, and only files with a language server are opened.
  - AC-005: Given a folder with `.gitignore` naming `build/`, a Go file in `build/` and Go
    files elsewhere, plus a `notes.txt`, when the files to check are listed, then the Go files
    outside `build/` are listed and nothing else.
- R-005: More than 500 problems show the first 500 and say so in a line after the count:
  `Showing the first 500 of N problems`. The count line counts all of them. `--json` has
  `total`, `shown` and `truncated`.
  - AC-006: Given 600 problems, when the report is made, then 500 are listed, the count line
    counts 600 and the line saying so is there; with 500 or fewer nothing is cut.
- R-006: A server that cannot run (not installed, or it fails) does not stop the others: its
  language is named after the count line as `not checked: <language>: <why>`. When no file
  could be checked at all the command fails with that reason.
  - AC-007: Given a folder with no file that has a language server, when `codeos problems`
    runs, then it says `no file with a language server` and fails.
- R-007: A server that supports `workspace/diagnostic` is asked once for the whole project
  instead of one file at a time; its report (full items with a `uri`) is read into the same
  list.
  - AC-008: Given a server that advertises `workspaceDiagnostics`, when its report holds items
    for two files, then both files' diagnostics come out as problems, and a server that does
    not advertise it is not asked.
- R-008: The MCP tool `problems` takes `dir` and `severity` and answers as the command does.
  - AC-009: Given the tool list, when `problems` is listed and called with
    `{ "dir": "x", "severity": "error" }`, then it runs `codeos problems x --severity error`.
- R-009: The docs (`docs/agents.md`, the tutorial page 11, `README.md`) and the
  `codeos-code-intel` skill list the command and the tool.
  - AC-010: Given those files, when they are read, then each names `codeos problems` and the
    `problems` tool.
