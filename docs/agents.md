# CodeOS for AI agents

CodeOS has two halves for working with coding agents (Claude Code, Codex, agy, opencode, pi,
ComOS workers):

1. **For the agent:** answers from the language server (`codeos refs`, `def`, `hover`,
   `calls`, `impact`, `context`, `symbols`, `diagnostics`, `verify`, `rename`, `edit`), as commands or as MCP tools (`codeos mcp`). The
   agent gets what the compiler knows instead of what grep finds.
2. **For the person:** Review Agent Work (`Space A` in the editor). Each agent works in
   its own git worktree or branch; the person reviews the work hunk by hunk and accepts or
   rejects each into their own checkout.

Agent skills teach agents both halves, and how to make CodeOS color themes; see
[Skills](#skills).

- [Language server queries](#language-server-queries)
  - [Positions and output](#positions-and-output)
  - [refs](#codeos-refs) · [calls](#codeos-calls) · [impact](#codeos-impact) · [graph](#codeos-graph) · [context](#codeos-context) · [def](#codeos-def) · [hover](#codeos-hover) ·
    [symbols](#codeos-symbols) · [diagnostics](#codeos-diagnostics) · [problems](#codeos-problems) · [imports](#codeos-imports) · [rename](#codeos-rename) ·
    [fix](#codeos-fix) · [edit](#codeos-edit)
  - [The background daemon](#the-background-daemon)
- [Verify your change](#codeos-verify)
- [Merge without reading](#codeos-gate)
- [Debug snapshots](#debug-snapshots)
- [MCP server](#mcp-server)
- [Review Agent Work](#review-agent-work)
- [Skills](#skills)
- [Recipes](#recipes)
- [Troubleshooting](#troubleshooting)

## Language server queries

Each command starts (or reuses) the language server CodeOS uses for the file's language,
waits until it has loaded the project, and asks it one question. The server is the one
`codeos lsp status` shows; `codeos lsp install <name>` installs a missing one.

| Language | Server |
|---|---|
| Rust | rust-analyzer |
| Go | gopls |
| Python | basedpyright |
| JavaScript, TypeScript | typescript-language-server or tsc --lsp |
| HTML | vscode-html-language-server |
| Java | jdtls |
| Swift | sourcekit-lsp |
| TOML, JSON | taplo, vscode-json-language-server |
| Markdown | marksman (links, headings, broken-link warnings) |
| SQL | postgres-language-server (syntax errors; with a database in postgres-language-server.jsonc, completion and hover of tables and columns) |

Any other server can be added in config.toml with `[lsp.<name>]`, `command` and `files`
(see the README); `codeos lsp status` lists it with the built-in ones.

### Positions and output

- A position is `<file>:<line>:<column>`. **Lines and columns count from 1**, and a column
  counts characters (not bytes, not UTF-16 units). Point at any character of the name.
- The file may be relative to the current folder. The project is the nearest folder above
  the file with `Cargo.toml`, `go.mod`, `package.json`, `pyproject.toml`, `setup.py`,
  `pom.xml`, `build.gradle`, `Package.swift` or `.git`.
- **Text output** is one result per line, `path:line:column  rest`, with `path` relative
  to the project, so it reads like `grep -n` and editors can jump to it.
- **`--json`** prints one JSON object. It always has `"ok"`; on failure it is
  `{"ok": false, "error": "..."}`.
- **Exit codes:** 0 answered (also when nothing was found: then text output prints
  `nothing found` on stderr and nothing on stdout), 1 failed (no server, bad position,
  server error), 2 bad usage.
- `--no-daemon` answers in the command's own process; see [the daemon](#the-background-daemon).

### codeos refs

Every reference to the symbol at a position, its declaration included, sorted by file and
line.

```
$ codeos refs src/review.rs:175:8
src/review.rs:175:8  pub fn hunk_key(rel: &str, hunk: &[String]) -> u64 {
src/review.rs:184:5  hunk_key(&f.rel, &f.header)
src/review.rs:204:101  let hunks: Vec<&Vec<String>> = ...
```

```json
{"ok": true, "server": "rust-analyzer",
 "references": [{"path": "src/review.rs", "line": 175, "column": 8, "text": "pub fn hunk_key(..."}]}
```

`text` is the whole line, trimmed.

### codeos calls

The call hierarchy of the function at a position: who calls it, or with `--outgoing` what
it calls. The first row is the function itself; under it each caller (or callee) with the
place of the call, the name indented two spaces per level. `--depth N` follows the calls N
levels deep (default 1, at most 3). Unlike `refs` it lists only calls, each under the
function the call is in, and skips imports, type positions and the declaration.

```
$ codeos calls src/testrun.rs:55:4
src/testrun.rs:55:4  declared
src/testrun.rs:70:26    rust_test
src/testrun.rs:85:26    go_test
src/testrun.rs:177:74    command

$ codeos calls src/testrun.rs:68:8 --depth 2
src/testrun.rs:68:8  rust_test
src/debug.rs:65:28    plan
src/debug.rs:213:26      start_debugging
src/debug.rs:509:17      plans_a_test_or_the_program  (4 calls)
src/testrun.rs:158:32    command
src/testcli.rs:272:37      run
```

A row that calls more than once says `(N calls)` and points at the first; a function
already on the way up to the root says `(recursive)` and is not followed again. With
`--outgoing` the place is the call inside the parent function.

```json
{"ok": true, "server": "rust-analyzer", "direction": "incoming", "depth": 1,
 "roots": [{"name": "declared", "path": "src/testrun.rs", "line": 55, "column": 4, "sites": [...],
   "calls": [{"name": "rust_test", "path": "src/testrun.rs", "line": 70, "column": 26,
     "sites": [{"line": 70, "column": 26}], "calls": []}]}]}
```

`sites` lists every call of that row; `calls` nests the next level.

### codeos impact

Before changing a function: what depends on the symbol at a position, in one call.
`codeos impact <file>:<line>:<column> [--depth N]` prints three headings.

- **Callers**: the incoming call hierarchy, the same tree as `codeos calls`, `--depth N`
  levels deep (default 2, at most 3).
- **Tests**: every reference or caller, at any depth, that sits inside a test function
  (Rust, Go, Python, JavaScript and TypeScript), once per test, with the exact command that
  runs it (the one `codeos test` and Run Test use).
- **Files**: the files with references to the symbol and how many each has, most first.

```
$ codeos impact src/csv.rs:42:8
Callers
  src/csv.rs:42:8  parse
  src/ui.rs:310:21    draw_csv
  src/ui.rs:318:17      draw_editor
Tests
  src/csv.rs:210  splits_quoted_fields  cargo test 'splits_quoted_fields'
Files
  src/csv.rs  6 refs
  src/ui.rs  2 refs
```

```json
{"ok": true, "server": "rust-analyzer", "depth": 2, "symbol": "parse",
 "callers": [{"name": "parse", "path": "src/csv.rs", "line": 42, "column": 8, "sites": [...], "calls": [...]}],
 "tests": [{"path": "src/csv.rs", "line": 210, "name": "splits_quoted_fields", "command": "cargo test 'splits_quoted_fields'"}],
 "files": [{"path": "src/csv.rs", "refs": 6}]}
```

`files` counts references (the declaration is not one); a test is found when a call site or
reference lies in a test function, so a test that only reaches the symbol through helpers
shows when `--depth` is deep enough to include the helper's callers.

### codeos context

Before editing an unfamiliar function: everything about the symbol at a position in one call,
instead of `def`, `hover`, `refs` and `calls` one by one.
`codeos context <file>:<line>:<column> [--budget <tokens>]` prints six sections, in this
priority order:

1. **Symbol**: name, kind and where it is defined (`path:line`).
2. **Signature and docs**: the server's hover, as Markdown.
3. **Source**: the whole definition (the enclosing document symbol), with line numbers.
4. **Types**: where the symbol's type is declared (typeDefinition), each with its declaration line.
5. **Callers**: incoming calls, one level, each with `path:line` and the calling line.
6. **Tests**: tests that reference or call it, with the command that runs each (as `impact`).

The answer is fitted to `--budget` tokens (default 4000, estimated as characters / 4).
Sections are filled in the order above; the first that does not fit is cut (source keeps its
head, lists keep their first items) and a final **Cut** list says what is missing, so you
know to ask for it (`codeos refs`, `codeos calls`, a larger `--budget`).

```
$ codeos context src/csv.rs:82:8 --budget 500
Symbol
  parse  function  src/csv.rs:82
...
Source
   82  pub fn parse(text: &str, sep: u8) -> Table {
  ...
  129      }
Types
  (none)
Callers
  (cut)
Tests
  (none)

Cut to fit the budget (ask for these, or raise --budget)
  source: 9 more lines, src/csv.rs:130-138
  callers: and 3 more
  tests: and 2 more
```

```json
{"ok": true, "server": "rust-analyzer", "budget": 4000, "tokens": 1210,
 "symbol": {"name": "parse", "kind": "function", "path": "src/csv.rs", "line": 82},
 "docs": "...", "source": {"path": "src/csv.rs", "start_line": 82, "total_lines": 57, "shown_lines": 57, "text": "..."},
 "types": [{"path": "src/csv.rs", "line": 3, "header": "pub struct Table {"}],
 "callers": [{"name": "draw_table", "path": "src/ui.rs", "line": 512, "calls": 1, "text": "..."}],
 "tests": [{"path": "src/csv.rs", "line": 259, "name": "...", "command": "cargo test '...'"}],
 "cut": [{"section": "callers", "omitted": 3, "at": null}]}
```

Types come from the type of the symbol at the position, not from parsing the signature, so a
function that returns a type lists it only when the server answers typeDefinition for it.
Sections the server cannot answer (no call hierarchy, say) come back empty.

### codeos def

Where the symbol at a position is defined; several places for a trait method or an
overloaded name.

```
$ codeos def src/review.rs:248:32
src/review.rs:82:8  pub fn sources(top: &Path) -> Vec<Source> {
```

JSON: `{"ok": true, "server": "...", "definitions": [{path, line, column, text}]}`. Into a
dependency the path is outside the project and printed in full.

### codeos impl

On an interface, trait or abstract method: the types and methods that implement it. On a
concrete type it depends on the server: gopls lists the interfaces the type implements,
rust-analyzer lists its impl blocks (`impl Trait for Type` and inherent ones). Use it instead
of `refs` to find implementations: a Go type implements an interface without naming it, so
`refs` on the interface never reaches it.

```
$ codeos impl src/pr.rs:106:11
src/pr.rs:234:17  impl Source for GitHub {
src/pr.rs:682:21  impl Source for Fake {
```

JSON: `{"ok": true, "server": "...", "implementations": [{path, line, column, text}]}`.

### codeos graph

The neighborhood of one symbol as a graph, never the whole project: the symbol, its callers
and callees (`--depth N` levels of calls, default 1, at most 3), and the types that implement
it or, on a type, the interfaces or impl blocks it implements. Nodes are places (`path:line`);
edges are `calls` (caller to callee) and `implements` (implementer to interface).
`--format text` (default) prints a tree in sections, `--format mermaid` a `flowchart LR` that
`codeos preview` draws, `--format json` the nodes and edges.

```
$ codeos graph src/pr.rs:106:11
symbol
  src/pr.rs:106  Source (interface)
implemented by
  src/pr.rs:234  impl Source for GitHub (object)
  src/pr.rs:682  impl Source for Fake (object)
```

```
$ codeos graph src/pr.rs:106:11 --format mermaid
flowchart LR
  n0(["Source"])
  n1["impl Source for GitHub"]
  n2["impl Source for Fake"]
  n1 -.->|implements| n0
  n2 -.->|implements| n0
```

JSON: `{"nodes": [{id, name, kind, path, line}], "edges": [{from, to, kind}]}`, `id` being
`path:line`; with `--json` it is wrapped as `{"ok": true, "server": "...", "root": id, ...}`.
A function that calls itself has no edge to itself.

To see it drawn, pipe the Mermaid into `codeos preview`, which reads standard input when it
is given no file (or `-`). Three or more arrows into one box with the same label share one
line, so a function with many callers stays readable:

```
$ codeos graph src/file.rs:241:12 --format mermaid | codeos preview
```

Over MCP the `preview` tool draws the same: give it the text in `text`. In run_code,
`tools.graph({..., format: "mermaid"})` answers the Mermaid text (a tool given `format`
`text` or `mermaid` answers that text, not its JSON), so a program can hand it to
`tools.preview({text})`.

### codeos typedef

From a variable, parameter or expression to where its type is defined. `def` on a variable
stops at the line that declares the variable; `typedef` goes on to the type.

```
$ codeos typedef src/main.rs:12:9
src/foo.rs:3:12  pub struct Foo {
```

JSON: `{"ok": true, "server": "...", "type_definitions": [{path, line, column, text}]}`.

### codeos hover

The symbol's type, signature and documentation, as the server's Markdown.

```
$ codeos hover src/review.rs:175:8
```rust
codeos::review
```

```rust
pub fn hunk_key(rel: &str, hunk: &[String]) -> u64
```
```

JSON: `{"ok": true, "server": "...", "hover": "<markdown>"}`.

### codeos symbols

A file's symbols (functions, types, fields, ...), or, with `--query`, symbols matching a
text anywhere in the project.

```
$ codeos symbols src/review.rs
src/review.rs:23:1  struct Source
src/review.rs:26:5  field label  (in Source)
...
$ codeos symbols src/review.rs --query open_review
src/review.rs:275:12  function open_review  (in App)
```

The file in the query form only chooses the language server and project. Servers that send
a tree indent children by two spaces; servers that send a flat list name the holder as
`(in X)`.

JSON: `{"ok": true, "server": "...", "symbols": [{name, kind, container, path, line, column}]}`.
`kind` is one of: file, module, namespace, package, class, method, property, field,
constructor, enum, interface, function, variable, constant, string, number, boolean, array,
object, key, null, enum member, struct, event, operator, type parameter.

### codeos diagnostics

Errors, warnings, information and hints for one or more files, once the server has
checked them (for Rust that includes `cargo check`, for TypeScript `tsc`).

```
$ codeos diagnostics src/main.rs web/app.ts
src/main.rs:3:18  error E0308  mismatched types [rustc]
web/app.ts:2:41  error 2551  Property 'lenght' does not exist on type 'string'. Did you mean 'length'? [ts]
```

Each line is `path:line:column  severity code  first line of the message [source]`.
Files of different languages are asked of their own servers in one call.

```json
{"ok": true, "servers": ["rust-analyzer"], "errors": 1, "warnings": 0,
 "diagnostics": [{"path": "src/main.rs", "line": 3, "column": 18, "severity": "error",
   "code": "E0308", "source": "rustc", "message": "mismatched types\n...", "text": "let n: i32 = \"x\";"}]}
```

`severity` is `error`, `warning`, `info` or `hint`; `message` is the full message; `text` is
the line. The command exits 0 whatever it finds: read `errors` to decide.

### codeos find

Search code by its syntax tree with the tree-sitter grammars CodeOS ships. No language server,
so it answers at once and works on files that do not compile. Whitespace, line breaks and
comments never matter, and it never matches inside a string or comment.

```
$ codeos find src '$A.unwrap()' --lang rust
src/ai.rs:361:13  self.asked.lock().unwrap().push(request.clone());
    $A = self.asked.lock()
src/ai.rs:383:20  let user = body["messages"][0]["content"].as_str().unwrap();
    $A = body["messages"][0]["content"].as_str()
...
648 matches in 82 of 114 Rust files (171 ms)
```

A pattern is code with metavariables, as in ast-grep:

| In the pattern | Matches |
|---|---|
| `$X` | one node; the same `$X` twice must match equal code |
| `$$$`, `$$$ARGS` | any run of nodes, also none (`foo($A, $$$)` finds `foo(1)`) |
| `$_` | one node, not kept |

A pattern that starts with `(` is a tree-sitter query; each match is reported at its earliest
`@capture`, and a query with no capture is refused. Run `codeos syntax` to see the node kinds.

The paths are files or folders (folders honor `.gitignore`; default `.`). Files are chosen by
extension and those of other languages skipped. `--lang` (`rust`, `go`, `ts`, `tsx`, `js`,
`python`, `java`, an extension ...) names the pattern's language; without it the language of the
files named is used, or the only language in the folder, else the command asks for it. A pattern
must be one syntax node, valid in the language (a statement, an expression, an item) once each
metavariable is read as a name; so `$$$` goes where a name or an expression can (`foo($$$)`,
`{ $$$ }`), not among `match` arms.

`--json` gives `{"matches": [{path, line, column, end_line, end_column, text, matched,
captures}], "matches_found", "files_matched", "files_searched", "elapsed_ms"}`. Exit code 0 when
something matched, 1 when nothing did, 2 for a bad call.

### codeos syntax

The syntax nodes around a position, innermost first: kind, lines, first line of the node.

```
$ codeos syntax src/main.rs:170:20
string_content        170        rename
string_literal        170        "rename"
tuple_struct_pattern  170        Some("rename")
match_pattern         170        Some("rename")
match_arm             170        Some("rename") => std::process::exit(cli::rename(&args[1..])),
match_block           167-190    { ...
match_expression      167-190    match args.first().map(String::as_str) { ...
expression_statement  167-190    match args.first().map(String::as_str) { ...
block                 164-333    { ...
function_item         164-333    fn main() -> io::Result<()> { ...
source_file           1-372      //! CodeOS: a code editor for the terminal. ...
```

`--json` gives the list with `kind`, `named`, `line`, `column`, `end_line`, `end_column`, `text`.

### codeos imports

After an edit, removes the unused imports of one or more files and sorts the rest, through
the language server's Organize Imports (the code action `source.organizeImports` over the
whole file). It saves each file and prints the lines it removed (`-`, old line number) and
added (`+`, new line number), or `already organized`, and then does not write the file.

```
$ codeos imports src/server.go web/app.ts src/lib.rs
server.go: organized, 2 lines removed, 0 lines added
  -4  	"os"
  -7  	"strings"
web/app.ts: already organized
src/lib.rs: rust-analyzer does not organize imports
```

A server without the action (rust-analyzer lists none) is reported for that file only, and
the other files are still done. The command fails (exit 1) only when every file failed with
an error, such as a file with no language server. gopls and typescript-language-server
answer it. An action that arrives without its edit is resolved, and one that is a
command is run, with the edits it makes applied too.

```json
{"ok": true, "files": [{"path": "server.go", "status": "organized",
  "removed": [{"line": 4, "text": "\t\"os\""}], "added": []},
 {"path": "src/lib.rs", "status": "unsupported", "reason": "rust-analyzer does not organize imports"}]}
```

`status` is `organized`, `already organized`, `unsupported` or `error` (with `error`).

### codeos problems

Every error and warning in the project, like an IDE's Problems view: `codeos diagnostics`
for the files you did not name. `codeos problems [<dir>] [--severity error|warning]` checks
the source files under `<dir>` (the current folder by default; the files Go to File lists, so
`.gitignore` is honored). A server that answers `workspace/diagnostic` is asked once; for the
others every file is opened in its server and its diagnostics collected as `diagnostics`
does, so for Rust the `cargo check` results are in. `--severity` lists only errors or only
warnings. Paths are relative to `<dir>`.

```
$ codeos problems
src/util.rs:4:13  error E0382  borrow of moved value: `s` [rustc]
src/util.rs:5:9  warning unused_variables  unused variable: `unused` [rustc]
1 error, 1 warning in 1 file
```

After the count line: `Showing the first 500 of N problems` when there are more than 500
(the count line counts all), then `not checked: <language>: <why>` for a server that did not
run. The first call in a project waits for each server to load and check (a minute for a
cold Rust crate); a later one answers from the warm servers in the daemon.

```json
{"ok": true, "servers": ["rust-analyzer"], "errors": 1, "warnings": 1, "files": 1,
 "total": 2, "shown": 2, "truncated": false, "notes": [],
 "problems": [{"path": "src/util.rs", "line": 4, "column": 13, "severity": "error",
   "code": "E0382", "source": "rustc", "message": "borrow of moved value: `s`\n...", "text": "let n = s.len() + t.len();"}]}
```

### codeos rename

Renames the symbol at a position through the language server, in every file that refers
to it, then lists the mentions of the old name the server did not change (comments, docs,
strings, macros), so nothing is left behind silently.

```
$ codeos rename src/editor.rs:200:12 word_around
Renamed word_at → word_around with rust-analyzer: 4 edits in 2 files
  src/editor.rs    3
  src/language.rs  1
Not renamed: 1 mentions the language server does not track
  README.md:12  `word_at`
```

`--dry-run` changes nothing and lists what would change. `--json`:
`{"ok", "dry_run", "old_name", "new_name", "server", "edits", "files": [{path, edits}],
"leftovers": [{path, line, text}]}`. `rename` always runs in its own process (no daemon).

### codeos fix

Lists the quick fixes and refactors the language server offers at a position or over a
range (the actions of Refactor / Quick Fix, `Space a`, in the editor), and applies one.
MCP tools: `code_actions` (read only) and `apply_code_action`.

```
$ codeos fix src/main.rs:2:17 --end 2:22
4 code actions at src/main.rs:2:17-2:22
  1  refactor.extract  Extract into variable
  2  refactor.extract  Extract into constant
  3  refactor.extract  Extract into static
  4  refactor.extract  Extract into function

$ codeos fix up.go:4:9
8 code actions at up.go:4:9
  1  quickfix  Add import:  "strings"  [fixes 4:9 undefined: strings]
  ...

$ codeos fix src/main.rs:2:17 --end 2:22 --apply "Extract into variable"
Applied: Extract into variable (rust-analyzer)
  src/main.rs  lines 2-3 (+2 -1)
Diagnostics: none
```

The list is numbered in the order the editor shows it: preferred fixes, then quick fixes, then
refactors and the rest, each in the server's order. `--apply` takes that number or the exact
title (a title two actions share is refused; use the number). Refactors that work on a
selection, such as extract, need `--end <line>:<column>` (MCP `end_line`, `end_column`). The
problems at the position go to the server, so it can offer their fixes; the listing says
which diagnostic each action fixes.

An apply resolves the action with the server when it has no edit yet, writes the edit
runs the action's command and writes the edits the server sends for it, then prints each file with the lines changed and the
diagnostics after, as `codeos edit` does. An action that changes no file (gopls's "Browse
documentation" opens a page in an editor) is reported as an error. `--json`: `{"ok", "server",
"target", "actions": [{number, kind, title, preferred, diagnostics: [{line, column, severity,
message}]}]}` for a list, and `{"ok", "action", "kind", "server", "files": [{path,
first, last, added, removed}], "errors", "warnings", "diagnostics"}` for an apply.
`fix` answers in its own process (no daemon); the MCP tools use the MCP server's own
language servers, which stay warm.

### codeos edit

Edits aimed at a symbol instead of matching text, so an edit cannot fail on whitespace or a
duplicated line. The symbol is a name path resolved against the file's symbols
(`codeos symbols`): `parse`, `Table::row_of`, `impl Table/row_of`, `tests::parse_works`. The
last segment names it, the earlier ones narrow it by the symbols that hold it.

```
codeos edit replace <file> <symbol> [--text-file F]        text on stdin when no --text-file
codeos edit insert-after <file> <symbol> [--text-file F]
codeos edit insert-before <file> <symbol> [--text-file F]
codeos edit rename-param <file> <symbol> <param> <new_name>
codeos edit add-param <file> <symbol> <param-text> --at <index> --value <expression>
codeos edit remove-param <file> <symbol> <param-name>
codeos edit move-symbol <file> <symbol> <to-file> [--dry-run]
codeos edit safe-delete <file> <symbol> [--force]
```

- `move-symbol` moves a function, type or constant, with its doc comments and attributes, to
  the end of another file (created when missing) and fixes what refers to it, like
  IntelliJ's Move. Rust: the target is a module of the same crate; a `mod` line is added, a
  private symbol used elsewhere becomes `pub(crate)`, paths and `use` lines (also an item of
  a `use` group) are rewritten, and a reference with no path gets rust-analyzer's `Import`
  quick fix. Go: the target is a file of the same package, and gopls organizes the imports of
  both files. Other languages, a Go target in another package, a method in an `impl` and
  a constant that depends on `iota` are refused with the reason. It ends with the
  diagnostics of every file it touched; an error left is listed under `Not fixed`, with
  `unfixed` in `--json`. `--dry-run` lists the plan and changes nothing (the imports the
  server adds are known only after the move).
- `safe-delete` deletes the symbol, with its doc comments and attributes, only when nothing
  uses it. Uses come from the language server, without the symbol's own declaration and the
  uses inside its own lines (recursion). With uses it deletes nothing, lists each as
  `path:line:column  text` and exits 1 (`--json`: `ok: false`, `uses`). A trait or interface,
  and a method declared in one, also counts its implementations (`implementations` in `--json`).
  `--force` deletes anyway and lists the places that now break. The blank lines around the
  symbol are tidied, and the lines removed and the file's diagnostics come back.
  A test function has no uses, so it is deleted like any other.

- `replace` swaps the whole symbol, the doc comments and attributes directly above it
  included (no blank line between), for the text.
- `insert-after` and `insert-before` add the text as a sibling with one blank line between.
- `rename-param` finds the parameter in the function's signature and renames it with the
  same path as `codeos rename` (every use, in every file).
- `add-param` and `remove-param` change the signature and every call. The calls are the
  language server's references to the function; the parameter list and each argument list
  are edited on the syntax tree, so method calls (`x.f(a)`) and calls inside Rust macros
  (`println!("{}", f(a))`) are found. `--at` is the new parameter's index, not counting
  `self` or `cls`; the parameter count appends. `Type::f(&x, a)` gets its argument one place
  later, as the receiver is written there. Arguments one per line keep that layout. If a
  reference is not a call it can edit (the function passed as a value, a call with too few
  arguments, an implementation of the same trait method), nothing is written and the places
  are listed. `use` and `import` lines are left alone. It prints each file changed with its
  number of edits, then their diagnostics. Rust, Go, Java, TypeScript, JavaScript and Python.
- The text is re-indented: its common indentation goes, the symbol's is added.
- No match lists the closest names. Several matches list each as `path:line`, its kind and
  the exact name path to use, plus `name@LINE` to pick one when paths are equal.
- The file is written through a temporary file and a rename (permissions kept), the language
  server is told, and the file's diagnostics after the edit come back.

```
$ codeos edit replace src/lib.rs add < new_add.txt
src/lib.rs:25-28  replaced function add
Diagnostics: 1 errors, 0 warnings
src/lib.rs:26:9  error E0425  cannot find value `undefined_name` in this scope [rustc]
```

`--json`: `{"ok", "op", "symbol", "kind", "path", "first", "last", "errors", "warnings",
"diagnostics": [...as codeos diagnostics]}`; `rename-param` adds `param`, `new_name`, `edits`,
`files` and `leftovers`. The command exits 0 when the edit was made: read `errors`.

#### codeos edit structural

The editor's structural edits (Refactor / Quick Fix, `Space a`) at a position, for Rust, Go
and Java files. They work on the syntax tree, so no language server starts and they answer
at once.

```
codeos edit structural <action> <file>:<line>:<column> [--json]
codeos edit structural surround <file>:<line>:<column> --with <template> [--to-line N]
codeos edit structural list <file>:<line>:<column>
```

| Action | What it does |
|---|---|
| `split-args` / `join-args` | Put the arguments, parameters, array or struct literal items of the list at the position on separate lines, or back on one line |
| `arg-left` / `arg-right` | Swap the argument at the position with its neighbor |
| `statement-up` / `statement-down` | Swap the statement or member with its neighbor, doc comments and attributes with it |
| `remove-surrounding` | Take the `if` (no else), `for`, `while`, `loop`, block or `try` around the position away; its body stays one indent unit out |
| `surround` | Wrap the line (or the lines up to `--to-line`) in `--with`: Rust `if`, `if let`, `for`, `while`, `loop`, `block`; Go `if`, `if err != nil`, `for`, `for range`, `block`; Java `if`, `for`, `while`, `try`, `block` |
| `list` | The actions that apply at the position |

The file is saved and the lines changed are printed, with the cursor the editor would have
after the edit. An action that does not apply (or a template that is unknown) exits 1 with
the reason and changes nothing.

```
$ codeos edit structural split-args src/main.rs:2:12
src/main.rs:2-6  Put Arguments on Separate Lines
    2      total(
    3          width,
    4          height,
    5          depth,
    6      );
cursor 3:10
```

`--json`: `{"ok", "action", "path", "first", "last", "cursor": {line, column}, "lines": [...]}`;
`list` gives `{"ok", "path", "actions": [{name, title}]}`.

### codeos format

```
codeos format <file>... [--changed] [--base <ref>] [--json]
```

Formats files and saves them. Without `--changed` it formats the whole file as the editor's
Format Document does: the file's external formatter (rustfmt, gofmt, ...), else the language
server. With `--changed` it formats only the lines changed against git (HEAD, or the merge
base of `--base` and HEAD; uncommitted changes included; an untracked file counts whole),
by asking the server's `textDocument/rangeFormatting` once per changed range and applying
the edits last range first. Use it on files you edited: it never reformats code you did not
write. A server that cannot format ranges is named and the file is left as it was, since
`--changed` never falls back to the whole file. gopls and rust-analyzer do not offer range
formatting (rust-analyzer only with a nightly rustfmt and `rustfmt.rangeFormatting.enable`).

```
$ codeos format src/lib.rs --changed
src/lib.rs  formatted lines 12-14, 30
$ codeos format src/lib.rs --changed
src/lib.rs  no changed lines
```

Each file prints `formatted lines A-B`, `already formatted`, `no changed lines` or
`not formatted: <why>`. `--json`: `{"ok", "files": [{"path", "status", "formatted":
[[first, last]...], "error"}]}`. Exits 1 when any file was not formatted.

### codeos mv

Moves or renames a file or folder and updates what refers to it, through the language
server's `workspace/willRenameFiles`: Rust's `mod` declarations and paths (rust-analyzer),
and import paths in TypeScript and JavaScript (TypeScript 7's `tsc --lsp`,
typescript-language-server). The edits are saved first, then the file moves. Use it instead
of `mv` or `git mv`, which leave those references broken.

```
$ codeos mv src/shop.rs src/cart.rs
Moved src/shop.rs -> src/cart.rs
  rust-analyzer updated 2 references in 1 file:
    src/lib.rs:1  cart
    src/lib.rs:4  cart
```

`<to>`'s folders are created. `--dry-run` prints the edits and moves nothing; `--json` gives
`from`, `to`, `server`, `edits`, `files` (`path`, `edits`) and `note`. With a server that does
not update references (gopls: Go imports name packages, not files) it says so and moves
the file anyway. In the editor, Rename / Move (Explorer `r`) does the same.

### codeos deps

Which project files a file imports, which packages outside the project it uses, and which
project files import it. Use it before moving, splitting or deleting a file. It reads the
source (no language server, no daemon), so it answers at once, in Rust (`mod` declarations
and `use` paths), Go (imports inside the module in `go.mod`, as the package's files),
TypeScript and JavaScript (relative imports, `tsconfig.json` `paths`) and Python (relative
and package imports). Paths are relative to the project folder.

```
$ codeos deps src/query.rs
imports (8)
  src/calls.rs
  src/cli.rs
  src/context.rs
  src/daemon.rs
  src/impact.rs
  src/lsp.rs
  src/symedit.rs
  src/verify.rs
external (3)
  ropey
  serde_json
  std
imported by (10)
  src/calls.rs
  src/context.rs
  src/daemon.rs
  src/deps.rs
  src/impact.rs
  src/main.rs
  src/mcp.rs
  src/outline.rs
  src/symedit.rs
  src/verify.rs
```

An empty section prints `imports: none`. `--json`: `{"ok": true, "file", "imports": [...],
"external": [...], "imported_by": [...]}`. The `verify --related` command uses the same
TypeScript and JavaScript resolver.

### The background daemon

A language server needs seconds to load a project (rust-analyzer on a mid-size crate: 5 to 7
s), and an agent would pay that on every call. So the first query in a project starts a
daemon that keeps the servers loaded:

| | Time (small Rust crate) |
|---|---|
| First query, cold | 6.4 s |
| Next queries | 0.05 s |
| `diagnostics` right after an edit | 3.1 s (waits for the server's check, rustc included) |

- **One daemon per project**, started detached as `codeos lsp daemon <project>`. It holds one
  server per language it was asked about.
- **It stays current.** Before each answer it sends files that changed on disk to the server
  (as an edit and a save, so full checks like `cargo check` run), and tells the server which
  other project files were created, changed or deleted. Ignored files (`.gitignore`) and
  `target`, `node_modules` and `.git` are not watched.
- **It waits only when it must:** a warm server is asked at once; `diagnostics` waits for
  the server to go quiet only when changes were sent since its last check.
- **It ends itself** after 15 idle minutes, and when the `codeos` binary is replaced (so a
  new install never answers with old code).
- Sockets and logs: `~/.cache/codeos/daemons/<hash>.sock` and `.log` (or
  `$XDG_CACHE_HOME/codeos/daemons`).

| Command | Does |
|---|---|
| `codeos lsp warm [path]` | Start the daemon for the project at `path` (default `.`) and a server for each language found there, without waiting for them to load |
| `codeos lsp stop` | Stop every daemon |
| `--no-daemon`, `CODEOS_NO_DAEMON=1` | Answer in the command's own process (a fresh server each time) |

The daemon runs on macOS and Linux.

## Running tests

`codeos test` runs the test at a line, or every test in a file, with the project's own tool,
and answers with what matters: passed or failed, each failure as `path:line` with its
message, and the output's last 40 lines when something failed. There is no filter syntax to
know, and no hundreds of lines to search for the one assertion.

```
$ codeos test src/lib.rs:14
FAILED fails in 0.1 s  (cargo test 'fails')
  src/lib.rs:14:9  assertion `left == right` failed
        left: 6000
       right: 6001
  test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 1 filtered out
```

| Language | Runs | A failure's place comes from |
|---|---|---|
| Rust | `cargo test <name>` (`--test <file>` under `tests/`) | `panicked at path:line:col` |
| Go | `go test ./<dir> -v -run '^Name$'` | `file.go:line:` lines, and the first project frame of a panic |
| Python | `python3 -m pytest -q file::Class::test` | `file.py:line: Error`, with the `E` lines |
| JS/TS | `bun test`, `npx vitest run` or `npx jest`, `-t <name>` | the first stack frame outside `node_modules` |
| Makefile | `make -C <dir> [-f <file>] <target>`: the target whose rule holds the line; no line runs the default goal | make's own output (the tail) |

The line can be anywhere inside the test; with no line, every test in the file runs.
The test picked is the one the editor's Run Test picks at that line. `--json` gives
`passed`, `failures` (`place`, `message`), `summary`, `note`, `exit_code`, `seconds` and
`output`. The exit code is 0 when the tests passed and 1 when not; a filter that matched no
test is a failure too, with the note "no test ran". `--timeout <seconds>` (default 600, the
build counted) stops the run and every process it started.

`codeos test --changed [--base <ref>]` runs the tests of the files changed in git: the
uncommitted ones (staged, unstaged and untracked), and with `--base` also everything since
the merge base of `<ref>` and HEAD. Deleted files and unknown languages are skipped. A test
file runs its tests, as `codeos test <file>` does; a Rust source file runs `cargo test
<module path>`; a Go file runs its whole package once (`go test ./dir -v`, no `-run`
filter), however many files of it changed. Python and JS/TS source files that are not test
files, and Makefiles, are skipped. Identical commands run once. It prints one summary line,
then each failing run as above:

```
$ codeos test --changed
FAILED 1 of 2 runs in 4.2 s  (src/csv.rs, src/syntax.rs)

FAILED src/csv.rs in 2.1 s  (cargo test 'csv::')
  ...
```

`--json` gives `passed`, `files` and `runs` (each run as above). The exit code is 0 when all
passed or nothing ran ("No changed files with tests"), 1 when any run failed.

### codeos verify

The command to run after editing: is my change OK? One call replaces `diagnostics`,
`test --changed` and a check of what else calls the code you touched.
`codeos verify [--base <ref>] [--timeout <seconds>] [--json]` takes the files changed in git
(the set `codeos test --changed` uses) and prints a first line, `VERIFY PASSED` or
`VERIFY FAILED` with the counts, then three sections:

- **Diagnostics**: errors and warnings of the changed files that have a language server, as
  `path:line:column  severity  message`.
- **Tests**: the tests of the changed files, run and formatted as `codeos test --changed`
  does (the summary line, then each failing run with its `path:line` and message).
- **Untested callers**: the changed functions (found from `git diff -U0`, against the merge
  base with `--base`, else working tree against HEAD; an untracked file counts as wholly
  changed) that have a caller, one level up, in a file the tests did not run, as
  `function (path:line) -> caller path:line  caller`. At most 20 changed functions are
  examined; it says when it capped. In Go a test run covers its whole package.

```
$ codeos verify
VERIFY FAILED  2 files, 1 error, 0 warnings, 1 of 1 test run failed, 1 untested caller

Diagnostics
  src/lib.rs:3:7  error  cannot add `&str` to `i32`

Tests
  FAILED 1 of 1 run in 0.2 s  (src/lib.rs)
  ...

Untested callers
  total (src/lib.rs:2) -> src/other.rs:2  use_it
```

The exit code is 0 only when there are no errors and every test passed; warnings and
untested callers are listed but do not fail it. With nothing changed it says so and exits 0.
`--json` gives one object: `ok`, `passed`, `files`, `errors`, `warnings`, `diagnostics`
(`path`, `line`, `column`, `severity`, `code`, `message`), `tests` (as `codeos test
--changed --json`), `untested_callers` (`function`, `path`, `line`, `caller`,
`caller_path`, `caller_line`), `functions`, `examined`, `capped` and `notes` (what could
not be checked, such as a language server that is not installed). The tests run in your
process; the language server half goes through the [daemon](#the-background-daemon).

### codeos gate

`codeos gate [--base <ref>] [--head <ref>] [--request <text>] [--merge] [--json]` answers
whether a branch may be merged without a person reading it. It writes the base branch and the
branch merged into it to two temporary folders and runs the project's tests in both, recording
what every function of the changed files gets and gives back. Each recorded call is also made
again with one argument changed, the same way in both. Then it compares the answers.

In Python the test files that name what changed run first, and a difference they show ends the
run. Otherwise all tests run once in each version, and the gate notes which of them enter a
changed function; only those are recorded and compared, for the rest runs the same code in both.

```
$ codeos gate --base main
STOPPED: discount(price=-1) returns -1, now returns 0

Compared: 1 functions on 4 inputs from 1 tests and 21 generated ones; 5 changed lines run

  shop.py::discount
    input  price=-1
    old    returns -1
    new    returns 0
    from   tests/test_shop.py::test_discount, one argument changed by the gate
```

The answer is `WOULD MERGE` (exit code 0) only when all of this holds, else `STOPPED` (1):

- Every changed function ran in both versions, on at least 3 different inputs when it takes
  any, and gave the same answer: result, exception, and changes to its arguments. A Python
  function that the tests call less often is called by the gate, with values the tests passed
  elsewhere and values its type hints allow. Such calls count from 8 results on that are not
  all the same; a call the gate had to stop (it wrote a file, say) never counts.
- Every changed line that can run was run by a test, or by a call the gate made in both. In
  Python that is each part of it that runs by itself: both sides of `a if b else c`, what comes
  after `and` and `or`, a lambda's body, a statement on the line of its `if`.
- Every test ran to its end in both versions. A run that is out of time still shows the
  differences it found, and says how many tests are left.
- Constants, signatures and defaults are the same, and no public name is new or gone. The type
  hints of public Python functions are the same too: no answer changes with them, but what a
  type checker says to the project's users does (`hint`).
- Every changed piece of Python code outside functions set a name whose value was compared.
- The new version's tests pass where the old version's did.
- No other file changed what the gate can't see: dependencies, CI, data files, other languages.
- No test is removed, newly skipped or allowed to fail, and none checks less (`weaker-test`).
  A test that only moved or got another name is not removed. When a change that would merge
  edits tests or their data, the old tests run on the old version and the new ones on the new
  version once more, and every test must pass with as many cases as before. In Python it must
  also make as many checks (`assert`, `assertEqual`, `pytest.raises` and calls named like
  them), so a mark in a data file or an `execute=False` does not switch one off unseen. Go
  tests are compared by the cases that pass only.

Changes to comments, docstrings, formatting and docs alone merge without a run. When only tests
changed, the changed test files (in Go their packages; for a `conftest.py` or test data, the
tests of that folder) run three times, and must end and pass each time (`tests-alone`). Licences,
code owner files and testing code that the project ships to its users do not count as docs or
tests. A `.gitignore` counts as docs when it ignores the same files of the project as before.

A new test file that does not load with the old version (it imports what the change adds) runs
there as it was before the change, and the answer says so. A Go test that ends the whole test
process (a panic in a goroutine, `os.Exit`) is left out and run alone, so that the others are
still compared. Go tests that read the project's own source files see the new version's files
in both runs.

A difference has to come from the change. In Python every test sees the same clock, random
numbers, ids and folders in all runs. The old version always runs twice, and the tests that
showed a difference run again, old and new. When the old version is seen to differ from
itself on an input, that input is left out: it is no difference, and no evidence of being the
same either. When only the new version is unsteady, the change may have made it so, and the
answer is `STOPPED` (`unsteady`).

With `ANTHROPIC_API_KEY` set, a difference that was found is compared with the request
(`--request`, `--request-file`, else the branch's commit messages) by a model, and merges when
every difference is what was asked. The diff and the request are sent to Anthropic for that;
`--question <file>` writes what would be sent to a file and sends nothing. A
model is never asked to excuse something that did not run, nor about a change of more than 20
lines of code or one that takes away what an old test expects: those stop. The exception is a
test removed together with the private function it calls (`gone-test`): that is a question. A yes is an opinion:
measured on old changes, a model also said yes to some that were reverted later.

With `--write-tests` (off by default) and the key set, a model also writes tests, in two cases:

- A change stops only because something did not run: a changed line no test runs, a changed
  function that got no input or too few. (A new public name or a changed declaration may be there
  too, when the request can be compared afterwards.) Without the option the report says that it
  could have helped.
- A change to code has no reason left to stop, or only ones that go to the comparison with the
  request. The tests are then to make the two versions answer differently, an attack before the
  merge. Every changed function that both versions have must be compared on at least one written
  input that the project's tests don't have (or take no arguments), else the change stops (`not-
  attacked`) and the functions that were not reached are named. The project's whole suite runs
  before a model is asked, and written tests never count as the project's own. So with the option
  on, a merge means that somebody looked for a difference; the report says how many inputs that
  were. A change to comments, docs or tests alone is not attacked, nor one in files without a
  function that both versions have.

The model gets the diff, the changed files and up to three test files. Its tests go into the
temporary folders, never into your repository, and run in both versions like the project's own:

- What differs under a written test is reported like any other difference (`written by a model`).
- They add inputs and lines that ran, and take nothing away. Only tests that pass in every run
  of both versions count; one that fails, hangs or varies adds nothing. They are not among the
  project's tests in the report.
- A function that needs them must be compared on at least 8 inputs with different answers, and a
  changed line counts only when written calls of its function were compared, each the same or a
  difference that is reported.
- A test for something new can pass only in the new version. It counts for the lines of what is
  new, and the change still stops (`new`) until its request was compared.

`--tests-question <file>` writes that question to a file and sends nothing;
`--tests-answer <file>` runs the tests in an answer from a file
(`{"tests": [{"folder": "tests", "code": "..."}]}`, or what the API gave back). Both turn the option on. `--json` lists the
written tests under `written`. Equal answers to inputs a model chose are weaker evidence than a
test that a person wrote for that code.

**Written tests are code from a model that runs on your machine**, with your user's rights and
without a look by you. They have the same protection as the project's own tests here and no more:
a home folder of their own, an environment with only `PATH`, the language, and Go's and the
proxy's settings (so no `ANTHROPIC_API_KEY`), and a limit of 2 minutes, at which the whole process
tree is stopped. Nothing keeps them from
reading or writing other files or from using the network; the model is told not to. The text of
the change is part of the question, so whoever wrote the change can try to steer them. For
changes from people you don't trust, run the gate in a container, as you would their tests, or
without `--write-tests`. The MCP tool `gate` never runs written tests.

Nothing is merged without `--merge`, which moves the base branch to exactly what was run and
fails if the branch moved meanwhile. The same inputs giving the same answers is evidence, not
a proof: speed, memory, races, what is written to files or sent over a network, and inputs
nobody tried are not compared.

Python needs pytest and the project's dependencies in its environment (`--python` names
another interpreter). When a test does not load because a package is not installed, the answer
names the package, the test and the `pip install` command. The tests run on this machine as they would by
hand; generated calls are kept from writing files, starting programs and using the network in
Python, and are not made at all in Go files that import such packages.

As a pull request check in GitHub Actions, after the steps that install the project:

```yaml
- uses: actions/checkout@v7
  with: { fetch-depth: 0 }
- run: codeos gate --base "origin/$GITHUB_BASE_REF" | tee -a "$GITHUB_STEP_SUMMARY"; exit "${PIPESTATUS[0]}"
  shell: bash
```

### codeos shape

Program by showing the result instead of describing it. A shape is a command (requests to an
API, a CLI run, a script) and the output wanted from it, kept in the project as
`.codeos/shapes/<name>.cmd` and `<name>.out`.

```
$ codeos shape new tasks -- sh .codeos/shapes/tasks.sh
saved .codeos/shapes/tasks.out (32 lines): edit it into the output you want, then codeos shape check tasks
```

Edit `tasks.out` into what the command should print: add `"due": "2026-12-10"` to a response,
change a status to 422 with the exact error message. Text that changes on every run is written
`{{any}}`. Then `codeos shape check` (MCP `shape_check`) runs the command and lists each
difference, `+` a line the output should have and `-` one it should not, with its line in the
wanted output. That list is the agent's task: change the code until the check passes. Exit code
1 while one differs. `codeos verify` runs every shape too, and fails while one differs.

## Debug snapshots

`codeos debug` runs a test or the program under a debugger and, at each breakpoint hit,
records the call stack and the local variables (one level into structures and lists), then
lets it go on. It replaces rounds of "add a print, rebuild, rerun" with one call, and it does
not change the code.

```
codeos debug --break src/order.rs:142 [--break ...] [--when "qty > 10"] \
             [--run tests/api.rs:20] [--hits 3] [--timeout 120] [--json]
```

| Option | Meaning |
|---|---|
| `--break <file>:<line>` | Where to stop (lines from 1). Repeat for more |
| `--when <expr>` | Stop only when it is true, in the debugger's language (`qty > 10` works in lldb, dlv and Python) |
| `--run <file>:<line>` | What runs: the test at that line, or the program when the line is in no test. Default: the first `--break` |
| `--hits <n>` | Hits recorded before the program is stopped (default 3) |
| `--timeout <s>` | Seconds for the run, the build not counted (default 120) |

**Crashes stop it too:** a Rust panic, a Python exception that leaves your code (a failing
`assert` in a test), and a Go panic are recorded as a hit where they happen, so a failing
test shows the values at the line that failed.

```
$ codeos debug --break src/lib.rs:11 --when "line > 1000" --run src/lib.rs:21
Debugged test totals_the_cart: 1 hit, the program exited with code 0

Hit 1: breakpoint 1.1 at src/lib.rs:11 in shop::total
  stack:
    src/lib.rs:11  shop::total
    src/lib.rs:26  shop::tests::totals_the_cart
    (7 frames outside the project)
  locals:
    sum: long = 600
    item: shop::Item * = 0x00000001006a5418
      qty: int = 12
      price: long = 450
    line: long = 5400

Output (last 6 lines):
  ...
```

| Language | Debugger | Install |
|---|---|---|
| Rust, C, C++, Swift | lldb-dap | `xcode-select --install` on macOS, or LLVM's lldb-dap |
| Go | dlv | `go install github.com/go-delve/delve/cmd/dlv@latest` |
| Python | debugpy | `python3 -m pip install debugpy` (in the project's environment; tests run with pytest) |

Rust builds with `cargo test --no-run` or `cargo build` first. Apple's lldb has no Rust
plugin, so a `String` shows as an address; numbers, structs, slices and `Vec` lengths read
fine. Breakpoints on lines with no code move to the next line with code, and the report says
so in a `note:` line. `--json` gives `hits[]` with `reason`, `stack` and `locals` (each with
`name`, `type`, `value`, `fields`), plus `ended` and `output`.

## MCP server

`codeos mcp` serves the same answers as MCP tools over stdio, for agents that call tools
rather than run commands. Each tool answers with the text the command prints, and a bad call
(a missing file, no server) comes back as a tool error with the reason.

| Tool | Arguments | Same as |
|---|---|---|
| `definition` | `file`, `line`, `column` | `codeos def` |
| `type_definition` | `file`, `line`, `column` | `codeos typedef` |
| `refs` | `file`, `line`, `column` | `codeos refs` |
| `implementations` | `file`, `line`, `column` | `codeos impl` |
| `hover` | `file`, `line`, `column` | `codeos hover` |
| `calls` | `file`, `line`, `column`, `outgoing`, `depth` (both optional) | `codeos calls` |
| `impact` | `file`, `line`, `column`, `depth` (optional) | `codeos impact` |
| `graph` | `file`, `line`, `column`, `depth`, `format` (both optional) | `codeos graph` |
| `preview` | `text` (Markdown or one Mermaid diagram), `width` (optional) | `codeos preview --plain` |
| `context` | `file`, `line`, `column`, `budget` (optional) | `codeos context` |
| `symbols` | `file`, `query` (optional) | `codeos symbols` |
| `diagnostics` | `files` (a list) | `codeos diagnostics` |
| `find` | `paths` (a list), `pattern`, `lang` (optional) | `codeos find` |
| `syntax` | `file`, `line`, `column` | `codeos syntax` |
| `problems` | `dir`, `severity` (both optional) | `codeos problems` |
| `debug_snapshot` | `breakpoints` (a list of `file:line`), `when`, `run`, `hits`, `timeout` | `codeos debug` |
| `test` | `file`, `line` (optional), `timeout`; or `changed`, `base` (optional) instead of a file | `codeos test` |
| `verify` | `base`, `timeout` (both optional) | `codeos verify` |
| `gate` | `base`, `head`, `request`, `root`, `timeout` (all optional); it never merges | `codeos gate` |
| `shape_check` | `dir`, `names` (both optional) | `codeos shape check` |
| `review_comments` | `all`, `branch` (both optional) | `codeos review comments` |
| `review_done` | `id`, `reply` (optional), `branch` | `codeos review done` |
| `rename` | `file`, `line`, `column`, `new_name`, `dry_run` (optional) | `codeos rename` |
| `replace_symbol` | `file`, `symbol`, `text` | `codeos edit replace` |
| `insert_after_symbol` | `file`, `symbol`, `text` | `codeos edit insert-after` |
| `insert_before_symbol` | `file`, `symbol`, `text` | `codeos edit insert-before` |
| `rename_param` | `file`, `symbol`, `param`, `new_name` | `codeos edit rename-param` |
| `add_param` | `file`, `symbol`, `param`, `at`, `value` | `codeos edit add-param` |
| `remove_param` | `file`, `symbol`, `param` | `codeos edit remove-param` |
| `move_symbol` | `file`, `symbol`, `to`, `dry_run` (optional) | `codeos edit move-symbol` |
| `safe_delete` | `file`, `symbol`, `force` (optional) | `codeos edit safe-delete` |
| `move` | `from`, `to`, `dry_run` (optional) | `codeos mv` |
| `structural_edit` | `file`, `line`, `column`, `action`, `with`, `end_line` (the last two optional) | `codeos edit structural` |
| `deps` | `file` | `codeos deps` |
| `format` | `files`, `changed`, `base` (both optional) | `codeos format` |
| `organize_imports` | `files` (a list) | `codeos imports` |
| `run_code` | `code` | (code mode, below) |

**Code mode.** `run_code` runs a short JavaScript program that calls the other tools, and
only what the program returns and logs comes back. Use it to chain or filter several calls
in one step instead of reading every answer:

```js
// How many references to `answer` each file has.
const { references } = await tools.refs({ file: "src/query.rs", line: 260, column: 8 });
const perFile = {};
for (const r of references) perFile[r.path] = (perFile[r.path] ?? 0) + 1;
return perFile;
```

```
{
  "tool_calls": 1,
  "result": { "src/daemon.rs": 1, "src/mcp.rs": 1, "src/query.rs": 2, "src/symedit.rs": 1, "src/verify.rs": 1 }
}
```

The code is the body of an async function: `await` each call and `return` the result. Every
tool in the table is `tools.<name>(args)` with the same arguments. In a program, a tool that
has a JSON form gives it, the same as the command's `--json` without `ok` (`refs` gives
`{server, references: [{path, line, column, text}]}`); the others give their text. A tool
error, or a refusal such as `safe_delete` finding uses, is thrown and can be caught.
`console.log` lines come back as `logs`. The answer is JSON with `result`, `logs`,
`tool_calls` and, when the program failed, `error`. The sandbox (QuickJS) has no files,
network or timers. Limits: 30 s of script time (time inside tool calls not counted), 50 tool
calls, 100 KiB of output, 64 MiB of memory.

The queries go through the project's [daemon](#the-background-daemon), so they are as fast
as the commands. `rename`, `replace_symbol`, the `insert_*` tools, `rename_param`, `add_param`, `remove_param`, `move_symbol`, `safe_delete`, `structural_edit`, `format`, `organize_imports` and `apply_code_action` change and save files, `debug_snapshot` and `test` run code, and
`review_done` marks a comment; `run_code` does what the tools it calls do; the others only read.

**Registering it.** `codeos mcp install` registers the server with each agent it finds:

| Agent | How |
|---|---|
| Claude Code | `claude mcp add --scope user codeos -- <codeos> mcp` |
| Codex | `codex mcp add codeos -- <codeos> mcp` |
| agy | `agy mcp add codeos <codeos> mcp` |
| opencode | `mcp.codeos` in `~/.config/opencode/opencode.json` |
| pi | `mcpServers.codeos` in `~/.pi/agent/mcp.json` |

`--agents "claude pi"` limits it to those agents. It leaves a server that is already
registered alone, and keeps the rest of the JSON files as they are. `install.sh` runs it;
`--no-mcp` skips that. `codeos mcp tools` lists the tools.

## Review Agent Work

Agents work best in their own git worktree (Claude Code's `isolation: worktree`, ComOS
workers, `git worktree add`), so they never touch the checkout the person is editing.
Review Agent Work brings that work home.

**Open it:** `Space A` in vim mode, or **Git: Review Agent Work** in All Commands.
It lists:

- every other worktree of the repository (label: its branch, or its folder when detached),
  with how many files are uncommitted and how many commits it is ahead;
- every local branch not merged into HEAD that no worktree has checked out.

**The review tab** shows one diff per source, from where the work split off
(`git merge-base HEAD <its HEAD>`) to its files now: commits, uncommitted changes and new
untracked files together. The heading counts the hunks and files left.

| Key | Does |
|---|---|
| `a` | Accept the hunk under the cursor: apply it to this checkout's files |
| `x` | Reject the hunk: hide it from the review |
| `c` | Comment on the hunk for the agent (see [Review comments](#review-comments)) |
| `A` / `X` | Accept or reject every hunk of the file under the cursor |
| `]c` / `[c` | Next / previous hunk |
| `r` | Read the agent's work again (it may still be working) |

- Accepting writes files only. Nothing is staged or committed; Source Control, the gutter
  and open tabs show the change, and `u` in the file or Discard in Source Control undo it.
- **The agent's worktree is never written to.** Rejecting only hides a hunk.
- After `a` or `x` the cursor is on the next hunk, so a review is `a`, `x`, `a`, ...
- Decisions are remembered by the hunk's file and lines (not line numbers), so `r` shows
  only what is new. They last until CodeOS quits.
- A hunk that no longer applies (the same lines changed here) reports git's error and
  stays; binary files are copied by hand.
- A file with unsaved edits open is not changed: save or close it first.

### Review comments

When a hunk is nearly right, `c` on it asks for a comment ("use a TAX constant instead of
11") and saves it for the agent. The agent reads it, changes its work, and marks it done
with a reply; `r` in the review shows the reply.

```
# ▸ #1 open: use a TAX constant instead of 11          under the hunk, while it is unchanged

# Comments on hunks that changed since:                in the heading, once the agent changed it
# ▸ #1 lib.rs:1 done: use a TAX constant instead of 11
#   agent: added const TAX, total uses it
```

**The agent's side**, run from its worktree (or as MCP tools):

| Command | MCP tool | Does |
|---|---|---|
| `codeos review comments [--all] [--json]` | `review_comments` | The open comments on the branch checked out here: number, file and line, the comment, and the hunk it is about (`--all`: done ones too) |
| `codeos review done <id> [reply...]` | `review_done` | Mark one done, with a reply the person sees |

`--branch <name>` reads another branch's comments and `-C <dir>` runs as if in `<dir>`.

Comments are stored per branch (or detached worktree's folder name) in the repository's
shared git folder, `<git common dir>/codeos/review/<branch>.json`, which every worktree of
the repository reads. So the agent's worktree is still never written to, and comments never
show up in a diff or a commit. The Review Agent Work list shows how many are open for each
source.

## Skills

CodeOS has three agent skills, plain `SKILL.md` files in [skills/](../skills):

| Skill | Teaches an agent to |
|---|---|
| `codeos-code-intel` | Use `codeos refs/def/hover/symbols/diagnostics/rename` (or the MCP tools) instead of grep for finding definitions, callers, types and errors, and how to read their output |
| `codeos-review-handoff` | Leave its work so the person can review it in CodeOS: its own worktree and branch, never main, clear commits, how to tell the person to review it, and how to act on review comments |
| `codeos-theme-creator` | Make a CodeOS color theme file with `codeos theme new` and `codeos theme check`: what each key colors, contrast, matching a named color scheme |

**Claude Code** installs them as a plugin; the repository is its marketplace:

```
/plugin install codeos --marketplace feryadialoi/codeos
```

or from a shell, `claude plugin marketplace add feryadialoi/codeos` and `claude plugin
install codeos@codeos`. The plugin has no version number of its own, so its version is the
git commit and `claude plugin update codeos@codeos` takes whatever is on main. In Claude
Code the skills are named `codeos:codeos-code-intel` and so on.

**Codex, agy, opencode and pi** read `~/.agents/skills`. Copy the folders there, or let
`install.sh` do it.

**`install.sh` does both:** every release archive carries the `skills/` folder of the same
commit as the binary. It installs the plugin when the `claude` command is there (and removes
copies an older CodeOS put in `~/.claude/skills`, so no skill loads twice), and copies the
skills into `~/.agents/skills` when `~/.agents` exists. Running it again updates them;
`--no-skill` skips them.

## Recipes

**Fail a CI job on type errors in changed files:**

```sh
git diff --name-only origin/main -- '*.rs' '*.ts' \
  | xargs codeos diagnostics --json --no-daemon \
  | jq -e '.errors == 0'
```

**Every caller of a function, as a list of files:**

```sh
codeos refs --json src/api.rs:40:8 | jq -r '.references[].path' | sort -u
```

**Warm the servers when an agent session starts** (Claude Code SessionStart hook, ComOS
worker setup, or a shell alias):

```sh
codeos lsp warm . >/dev/null 2>&1 &
```

**Tell an agent about CodeOS in a project's CLAUDE.md or AGENTS.md** (when the skills are
not installed):

```markdown
Use `codeos refs|def|hover <file>:<line>:<col>`, `codeos symbols <file> [--query X]` and
`codeos diagnostics <files>` (add --json) to find definitions, callers, types and errors
instead of grep. Lines and columns count from 1. Work in your own git worktree and branch;
the owner reviews it with Space A in CodeOS.
```

## Troubleshooting

| Symptom | Cause and fix |
|---|---|
| `the rust language server is not installed` | `codeos lsp install rust` (or the language's name); `codeos lsp status` lists them |
| `<file>: unknown language` | The file's extension has no language in CodeOS |
| `nothing found` for a name that exists | The position is not on the name: columns count from 1, in characters. Use `codeos symbols <file>` to get exact positions |
| The first query is slow | The server is loading the project. `codeos lsp warm .` ahead of time; later queries are fast |
| Answers miss a change just made | The daemon reads changes from disk: save the file. Changes in ignored folders are not seen |
| `codeos debug` reports 0 hits | The breakpoint's line did not run: check the `note:` lines, that `--run` points inside the right test, and the output tail |
| A query hangs about 180 s and fails | The server never finished loading; see `~/.cache/codeos/daemons/*.log`, `codeos lsp stop`, and retry with `--no-daemon` to see its errors |
| Old behavior after updating CodeOS | Daemons stop when the binary changes; `codeos lsp stop` stops any left |
| Review Agent Work lists nothing | No other worktree and no unmerged local branch; `git worktree list` shows what git knows |
| `Can't apply to <file>` on `a` | The same lines changed in this checkout too: take the change by hand, or `x` it |
