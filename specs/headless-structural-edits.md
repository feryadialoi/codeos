# Headless structural edits

The editor's structural edits (specs/structural-edits.md, `src/structural.rs`) for agents on
the command line and over MCP: put arguments on one line or on separate lines, move an
argument or a statement, surround lines with `if`, `for` and the like, and remove what
surrounds them, for Rust, Go and Java. They use the tree-sitter syntax tree, so no language
server is needed. Asked by 兴来大人 on 2026-12-15.

The CLI and the MCP tool call the same functions as the editor (`structural::edit`,
`structural::surround`, `structural::available`); nothing is copied. A position is
`<file>:<line>:<column>`, from 1, the column in characters, as in `codeos refs`.

## Requirements

- R-001: `codeos edit structural <action> <file>:<line>:<column>` makes the edit at that
  position, saves the file and prints the lines changed. The actions are `split-args`,
  `join-args`, `arg-left`, `arg-right`, `statement-up`, `statement-down` and
  `remove-surrounding`, for Rust, Go and Java files. The result is the same text the editor
  makes at that cursor. `--json` gives `ok`, `action`, `path`, `first`, `last`, `cursor`
  (`line`, `column`) and `lines`.
  - AC-001: Given a temp Rust, Go and Java file each, when every action runs on a position
    where it applies, then the file on disk holds the edited text, the output names the lines
    changed, and the exit code is 0.
- R-002: `codeos edit structural surround <file>:<line>:<column> --with <template>` wraps the
  line (or, with `--to-line N`, the lines from that line to line N) in a Surround With
  template of the language: Rust `if`, `if let`, `for`, `while`, `loop`, `block`; Go `if`,
  `if err != nil`, `for`, `for range`, `block`; Java `if`, `for`, `while`, `try`, `block`.
  The lines are indented one unit and the placeholders hold their default words
  (`condition`, `item`, `items`).
  - AC-002: Given two Rust lines, a Go line and a Java line, when they are surrounded with
    `if`, `for range` and `try`, then they sit indented in the template, and
    `remove-surrounding` on the new body gives the original lines back.
- R-003: `codeos edit structural list <file>:<line>:<column>` lists the actions that apply at
  that position, each with the name to pass and the title the editor shows in Refactor /
  Quick Fix; `surround` is listed with its templates when the language has any. `--json`
  gives `actions` (`name`, `title`).
  - AC-003: Given a Rust call with two arguments inside a function with two statements, when
    the position is on the first argument, then the list holds `split-args`, `arg-right`,
    `statement-down` and `surround`, not `join-args` or `arg-left`.
- R-004: When an action does not apply at the position the command exits 1, prints why on
  stderr (the reason the editor shows) and leaves the file as it was. The same for an unknown
  action, a missing or unknown `--with`, a position outside the file, a file of a language
  with no structural edits and an edit that would leave the file with a syntax error it did
  not have.
  - AC-004: Given a Rust call already on separate lines, a Go file, a text file and a
    position past the last line, when `join-args` is not possible, `surround` has no `--with`
    or an unknown one, then each exits 1 with its reason and no file changes.
- R-005: The editor's Refactor / Quick Fix and `codeos edit structural list` take the actions
  from one function, `structural::available`.
  - AC-005: Given a position in a Rust file, when the editor lists its structural edits and
    the CLI lists the actions, then both name the same ones.
- R-006: The MCP tool `structural_edit` takes `file`, `line`, `column`, `action` (the names
  above, `surround`, or `list`) and optionally `with` and `end_line`, does what the command
  does and answers with the same text; a failure is a tool error.
  - AC-006: Given `codeos mcp tools`, when the tools are listed, then `structural_edit` is
    there with `file`, `line`, `column` and `action` required.
  - AC-007: Given a Rust file, when `structural_edit` is called with `split-args` and then
    with `join-args`, then the file is edited and restored, and a call that does not apply is
    a tool error.
- R-007: The docs list it: docs/agents.md, the tutorial page for agents, README.md, the
  codeos-code-intel skill and `codeos --help`.
  - AC-008: Given the docs, when they are read, then each of them names `edit structural`,
    and the first four also `structural_edit`.
