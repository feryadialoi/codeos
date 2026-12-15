# Structural find

Search code by its syntax tree instead of its text, with the tree-sitter grammars CodeOS
already ships (`src/syntax.rs`) and no language server: `codeos find` for patterns and
queries, `codeos syntax` for the nodes around a position, and the MCP tools `find` and
`syntax`. Asked by 兴来大人 on 2026-12-15.

A pattern is code with metavariables, as in ast-grep: `$A.unwrap()`,
`if err != nil { return $ERR }`. A tree-sitter query (a pattern that starts with `(`) is the
exact form. The code is in `src/structfind.rs`.

## Requirements

- R-001: `codeos find <path>... <pattern> [--lang <lang>] [--json]` finds every place the code
  pattern matches. The pattern is parsed with the target language's grammar and compared with
  the syntax tree of each file, so whitespace, line breaks and comments never matter.
  `$X` (letters, digits and `_`, from a capital or `_`) matches one node; `$$$` (or `$$$X`)
  matches any run of nodes, also none; `$_` matches one node and is not kept. With one
  argument after the options, the folder `.` is searched.
  - AC-001: Given Rust code with `a.unwrap()`, `b.c().unwrap()`, `d.unwrap_or(1)` and
    `e.unwrap();`, when `$A.unwrap()` is searched, then the first, second and fourth are found
    (with `$A` = `a`, `b.c()` and `e`) and `unwrap_or` is not.
  - AC-002: Given `x == x`, `x == y` and `f(1) == f(1)`, when `$A == $A` is searched, then the
    first and third are found: the same metavariable twice must match equal text.
  - AC-003: Given `foo()`, `foo(1)` and `foo(1, bar(2), 3)`, when `foo($$$)` is searched, then
    all three are found; `foo($A, $$$)` finds the last two, `foo($$$, $B)` the last two with
    `$B` the last argument.
  - AC-004: Given Go code with `if err != nil { return err }` written on one line, over
    several lines and with a comment inside, when `if err != nil { return $ERR }` is
    searched, then all three are found with `$ERR` = `err`.
- R-002: A pattern that starts with `(` is a tree-sitter query; each match is reported at its
  earliest capture. A query with no `@capture` is refused, since it names no place.
  - AC-005: Given Rust code with `a.unwrap()` and `b.expect("x")`, when the query
    `(call_expression function: (field_expression field: (field_identifier) @m) (#eq? @m "unwrap"))`
    is searched, then only the `unwrap` is found, and a query with no capture is refused.
- R-003: Without `--json` each match is one line `path:line:column  <line text>` (lines and
  columns from 1, columns in characters, the line trimmed), then one indented line per
  captured metavariable or query capture when there is something to show beyond the place; a
  last line counts the matches and files. With `--json` the output is one object with the
  `matches` (path, line, column, end_line, end_column, text, matched, captures) and the counts.
  The exit code is 0 when something matched, 1 when nothing did, 2 for a bad call.
  - AC-006: Given a match of `$A.unwrap()`, when it is printed, then the first line is
    `path:line:column  text`, the next is `    $A = <text>`, and the exit code is 0; with
    no match it is 1.
  - AC-007: Given the same match with `--json`, then `matches[0]` has the path, line, column,
    `captures.A` and the counts are in `matches_found` and `files_searched`.
- R-004: Directories are walked the way Go to File does, honoring `.gitignore`; the grammar of
  each file comes from its extension and files of other languages are skipped. The pattern's
  language is `--lang` (`rust`, `go`, `ts`, `tsx`, `js`, `python`, `java`, an extension, ...),
  else the language of the files named, else the only language with a grammar in the folder;
  when that is unclear the command stops and asks for `--lang`.
  - AC-008: Given a folder with Rust, Go and TypeScript files and a `.gitignore` naming
    `skip/`, when `$A.unwrap()` is searched with `--lang rust`, then only `.rs` files outside
    `skip/` are searched and matched, and with `--lang ts`, `console.log($$$)` finds the
    TypeScript calls only.
  - AC-009: Given the same folder, when a pattern is searched without `--lang`, then the
    command exits with 2 and names the languages found; naming one `.go` file instead needs
    no `--lang`.
- R-005: A pattern that does not parse in the language is refused with a message that says
  so, as is a pattern that is only a metavariable or holds more than one node.
  - AC-010: Given the patterns `$X`, `foo(`, and `a(); b();`, when each is searched in Rust,
    then each is refused with a message and nothing is searched.
- R-006: `codeos syntax <file>:<line>:<column> [--json]` prints the syntax nodes around that
  position, innermost first: kind, line range and the first line of the node's text (` ...`
  after it when the node has more lines).
  - AC-011: Given `fn main() { total(1, 2); }` over several lines and a position on `total`,
    when `codeos syntax` runs, then the first row is `identifier`, and the rows after it are
    `call_expression`, `expression_statement`, `block`, `function_item`, `source_file`, each
    with its line range and first line; `--json` gives the same as a list.
- R-007: The MCP tools `find` (`paths`, `pattern`, `lang` optional) and `syntax` (`file`,
  `line`, `column`) answer like the two commands.
  - AC-012: Given the tool list, then `find` and `syntax` are in it, and a `find` call and a
    `syntax` call return the text of the commands.
- R-008: The docs name the commands and tools: README, `docs/agents.md`, the tutorial page on
  agents (`docs/tutorial/11-ai-agent-cli-and-mcp.md`), the `codeos-code-intel` skill and the
  usage text of `codeos`.
  - AC-013: Given those files, when they are read, then each names `codeos find` and
    `codeos syntax`.
- SC-001: `codeos find src '$A.unwrap()' --lang rust` on this repository's `src/` takes under
  one second.
