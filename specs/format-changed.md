# Format changed lines

An agent formats only the lines it changed, never the whole file. Asked by 兴来大人 on
2026-12-15.

`codeos format <file>... [--changed] [--base <ref>] [--json]` formats files and saves them;
the MCP tool `format` does the same. Without `--changed` it formats the whole file the way
the editor's Format Document does (the file's external formatters, else the language server's
`textDocument/formatting`). With `--changed` it formats only the lines changed against git,
asking the language server's `textDocument/rangeFormatting` once per changed range.

## Requirements

- R-001: `codeos format <file>...` formats each whole file with the editor's own formatters
  (`src/format.rs`: rustfmt, gofmt and the rest, else the language server's
  `textDocument/formatting`), saves it, and prints `path  formatted lines A-B, C` (new line
  numbers) or `path  already formatted`. A file that cannot be formatted prints the reason and
  is left as it was.
  - AC-001: Given a Rust file with a badly formatted line, when `codeos format f.rs` runs,
    then the file is formatted on disk and the output names its changed lines.
  - AC-002: Given a file that is already formatted, when `codeos format` runs on it, then the
    output says `already formatted` and the file is byte for byte the same.
- R-002: `--changed` formats the line ranges changed against `--base` (default HEAD), the
  uncommitted changes included, and a file git does not track counts as changed whole. It
  sends one `textDocument/rangeFormatting` request per range, all against the file as it was,
  and applies the edits from the last range to the first, so earlier line numbers stay valid.
  A line outside the changed ranges is never touched. A range that is only a deletion has no
  line of its own and is skipped.
  - AC-003: Given a Rust file whose committed line is badly formatted and whose new line
    (uncommitted) is badly formatted, when `codeos format f.rs --changed` runs against a
    server that range formats, then only the new line is formatted and the committed one is
    byte for byte the same.
  - AC-004: Given two separate changed ranges in one file, when `--changed` runs, then each
    gets its own request, both are formatted, and the lines between them stay as they were.
  - AC-005: Given a file git does not track, when `--changed` runs, then the whole file is one
    range.
  - AC-006: Given a badly formatted line committed after `--base`, when `--changed --base
    <ref>` runs, then that line is formatted too; without `--base` it is not.
  - AC-007: Given a file with no change against git, when `--changed` runs, then the output
    says `no changed lines` and no request is sent.
- R-003: A language server that does not offer range formatting is said so and nothing is
  changed: `--changed` never falls back to the whole file. gopls and rust-analyzer do not offer
  it (rust-analyzer only with a nightly rustfmt and `rustfmt.rangeFormatting.enable`).
  - AC-008: Given a Go file with changed lines and gopls, when `codeos format f.go --changed`
    runs, then the output says the server does not format ranges, the exit code is 1 and the
    file is byte for byte the same.
  - AC-009: Given a Rust file with changed lines and rust-analyzer, when `--changed` runs,
    then the same holds.
- R-004: The output lists each file with the lines it changed; `--json` prints `ok`, and per
  file `path`, `formatted` (changed line ranges, new numbering) and `error`. The exit code is 1
  when any file failed.
  - AC-010: Given two files, one formatted and one failing, when `--json` runs, then both are
    listed and the exit code is 1.
- R-005: The MCP tool `format` takes `files`, `changed` and `base`, and runs the same command.
  - AC-011: Given the arguments `files`, `changed` and `base`, when the tool is called, then
    the command line is `format <files> --changed --base <ref>`.
- R-006: The docs list the command and the tool.
  - AC-012: Given docs/agents.md, the 11th tutorial, README.md and the code-intel skill, when
    they are read, then each names `codeos format` and the `format` tool.
