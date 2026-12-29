# Annotated diagnostics

An error printed for an agent is drawn on the code, as rustc does it: the lines involved, a
mark under each place, and why each place matters, for every language with a language server.
The agent can fix it without opening the file. Asked by 兴来大人 on 2026-12-29.

The servers already send what is needed (related places, the later lines of a message, and
rustc's own drawing); CodeOS printed one line per error and dropped the rest. The code is
`src/annotate_diag.rs`; `query::diagnostics` prints it, so symbol edits, code actions and
safe delete print it too.

## Requirements

- R-001: `codeos diagnostics` prints each error and warning as the line it always printed
  (`path:line:column  severity code  message [source]`), then its drawing, then an empty line
  before the next one. Info and hints stay one line.
  - AC-001: Given a Go error whose message has the lines `have Get(int) error` and
    `want Get(string) error`, when it is printed, then the first line is unchanged, the source
    line is shown with `^` under the whole range, and both message lines follow.
- R-002: A related place in the same file is drawn on its line with `-` under it and its
  message beside it; one in another file is drawn under that file's `path:line:column`; one
  whose file cannot be read is a note with its place and message. An empty message gives a
  mark without text.
  - AC-002: Given a TypeScript error with `'age' is declared here.` four lines above it, when
    it is drawn, then both lines are shown, each with its mark, and the message is beside the
    related one.
  - AC-003: Given a related place in another file, when it is drawn, then that file's path,
    line and column stand above its line.
  - AC-004: Given a related place in a file that does not exist, when it is drawn, then its
    path, line, column and message are in a note.
- R-003: For Rust the drawing is rustc's own, without the title and place already in the first
  line, so labels and `help:` suggestions are kept. The place line stays when it is not the
  place in the first line.
  - AC-005: Given a borrow error with rustc's drawing in `data.rendered`, when it is printed,
    then the three labels are there once and the title is not repeated.
- R-004: The secondary places rust-analyzer also sends as hints (`original diagnostic`) are
  left out when their error is listed, and kept when it is not. A second report of one error
  at the same place with the same code (rust-analyzer's own beside rustc's) stays one line.
  - AC-006: Given an error and its two hints, when they are collected, then only the error is
    listed; given a hint alone, it is kept.
- R-005: Marks stand under the right characters after tabs, in lines with Chinese text, and
  for an empty range (one word is marked). A span over many lines shows its start and end. A
  line too wide is cut around the mark. No drawing is longer than 60 lines; the lines left
  out are counted.
  - AC-007: Given a line with a tab and Chinese text before the range, when it is drawn, then
    the mark starts at the display column of the range.
  - AC-008: Given an empty range on a name, when it is drawn, then the whole name is marked.
  - AC-009: Given a range of 40 lines, when it is drawn, then its first and last line are
    shown and the middle is not.
  - AC-010: Given a line of 600 characters, when it is drawn, then no line is wider than 150.
- R-006: `codeos verify` draws errors and keeps warnings one line. `codeos problems` draws the
  first 20 errors and says so when there are more; the paths in the drawing are relative to
  the same folder as the paths in the lines.
  - AC-011: Given 30 errors, when `codeos problems` lists them, then 20 are drawn, all 30 have
    their line, and a line says the first 20 errors are drawn.
  - AC-012: Given an error and a warning, when `codeos verify` prints them, then only the
    error has a drawing.
- R-007: `--json` keeps its fields and adds `end_line`, `end_column`, `related` (a list of
  `path`, `line`, `column`, `end_line`, `end_column`, `message`, `text`) and, where the text
  output draws it, `rendered`.
  - AC-013: Given a diagnostic with a related place, when it is written as JSON, then those
    fields are there beside the old ones.
- R-008: Servers are told that related places are supported, for pushed and for pulled
  diagnostics (`tsc --lsp` sends them only then).
  - AC-014: Given the capabilities CodeOS sends, then both flags are true.
- R-009: `docs/agents.md`, the agent tutorial, `README.md` and the `codeos-code-intel` skill
  show the drawing.
  - AC-015: Given those files, when they are read, then each shows or names it.
