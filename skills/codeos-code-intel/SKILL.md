---
name: codeos-code-intel
description: Find definitions, callers, types and compile errors through the language server with the codeos CLI (codeos refs, calls, impact, context, def, typedef, impl, hover, symbols, diagnostics, verify, rename) instead of grep, change text in several places or files in one call, all or none, instead of a Python script or sed (codeos edit files), and run tests or inspect a failing one (codeos test, codeos debug). Use when looking for where a function, type or variable is defined or used, what type something has, what a file contains, whether code compiles after an edit, when renaming a symbol across files, or when running a test and finding why it fails, in any project with Rust, Go, Python, TypeScript/JavaScript, Java, Swift, HTML, Robot Framework or Karate (.feature) code and the codeos binary on PATH.
---

# Code answers from the language server (codeos)

`codeos` asks the same language server an editor uses (rust-analyzer, gopls, basedpyright,
typescript-language-server, ...). It knows which `new` is which, follows imports and
traits, and ignores comments and strings. grep does none of that.

Check it is there once: `command -v codeos`. If a server is missing, the error says which
`codeos lsp install <name>` adds it.

## Which command

| You want | Run |
|---|---|
| Every use of a symbol (callers, readers, implementations' uses) | `codeos refs <file>:<line>:<col>` |
| Who calls a function, as a tree (`--outgoing`: what it calls; `--depth 2` or `3`: further up or down) | `codeos calls <file>:<line>:<col>` |
| Before changing a function: its callers, the tests that reach it (with the command to run each) and the files that use it | `codeos impact <file>:<line>:<col>` (`--depth 2` default, up to 3) |
| Before editing an unfamiliar function: its definition, docs, full source, types, callers and tests in one call, fitted to a token budget | `codeos context <file>:<line>:<col>` (`--budget 4000` default; the end lists what was cut) |
| The neighborhood of a symbol as a graph: callers, callees, what implements it (`--format mermaid` for a diagram, `json` for nodes and edges) | `codeos graph <file>:<line>:<col>` (`--depth 1` default, up to 3; MCP `graph`); drawn: `codeos graph <file>:<line>:<col> --format mermaid \| codeos preview` (MCP `preview` with `text`) |
| Where a symbol is defined | `codeos def <file>:<line>:<col>` |
| Where the type of a variable, parameter or expression is defined (`def` stops at the variable's own declaration) | `codeos typedef <file>:<line>:<col>` |
| The types that implement an interface or trait (Go types never name the interface, so `refs` misses them); on a type, the interfaces it implements (gopls) or its impl blocks (rust-analyzer) | `codeos impl <file>:<line>:<col>` |
| Its type, signature and docs | `codeos hover <file>:<line>:<col>` |
| What a file declares, with positions and line ranges (no imports or locals) | `codeos symbols <file>` (`--all`: every symbol) |
| A symbol by name anywhere in the project | `codeos symbols <any file of that language> --query <name>` |
| Every place a code shape occurs, whatever its formatting (no language server): `$X` is one node, `$$$` a run of nodes, a pattern starting with `(` is a tree-sitter query | `codeos find <path>... '$A.unwrap()' --lang rust` (MCP `find`); `codeos syntax <file>:<line>:<col>` shows the node kinds at a position (MCP `syntax`) |
| Compile errors and warnings after an edit | `codeos diagnostics <file>...` |
| Every error and warning in the whole project, files you did not name too (first 500, then a count line) | `codeos problems [<dir>] [--severity error\|warning]` |
| Is my change OK: errors, tests of what changed, changed functions with callers the tests did not run | `codeos verify` (`--base main`: the whole branch; `--related`: also the JS/TS tests importing a changed file; MCP `root`: a repository other than the session's folder) |
| What the person wants the program to print: how today's output differs from the one they edited | `codeos shape check` (MCP `shape_check`) |
| Rename a symbol everywhere | `codeos rename <file>:<line>:<col> <new_name>` (try `--dry-run` first) |
| Add a missing import, extract a variable or function, or apply any other quick fix or refactor the language server offers | `codeos fix <file>:<line>:<col> [--end <line>:<col>]` lists them numbered, `--apply <number\|exact title>` runs one and shows the diagnostics after (MCP `code_actions`, `apply_code_action`) |
| Change text in several places or files (what you would do with a Python script, `sed -i` or many Edit calls): one call, all edits or none, each with an exact count, the nearest text shown when one does not match, `--check` for diagnostics | `codeos edit files [--dry-run] [--check]` with JSON on stdin (MCP `edit_files`), see below |
| Replace a whole function or type by name, or add one next to it (no text matching) | `codeos edit replace <file> <symbol>`, `insert-after`, `insert-before` (text on stdin or `--text-file`) |
| Put arguments on one line or separate lines, move an argument or a statement, surround lines with `if` or `for`, remove what surrounds them (Rust, Go, Java) | `codeos edit structural split-args\|join-args\|arg-left\|arg-right\|statement-up\|statement-down\|remove-surrounding\|surround <file>:<line>:<col>`; `list` names what applies (MCP: `structural_edit`) |
| Remove unused imports and sort the rest after an edit (gopls, TypeScript; rust-analyzer says it cannot) | `codeos imports <file>...` |
| Rename a function's parameter | `codeos edit rename-param <file> <symbol> <param> <new>` |
| Add or remove a parameter and change every call | `codeos edit add-param <file> <symbol> <param-text> --at <index> --value <expr>`, `codeos edit remove-param <file> <symbol> <param-name>` |
| Move a function, type or constant to another file (Rust module, Go file of the same package), references fixed | `codeos edit move-symbol <file> <symbol> <to-file>` (MCP `move_symbol`; `--dry-run` first) |
| Delete a function or type only when nothing uses it (lists the uses otherwise) | `codeos edit safe-delete <file> <symbol> [--force]` (MCP `safe_delete`) |
| Move or rename a file or folder, updating mod lines and imports | `codeos mv <from> <to>` |
| Which project files a file imports, which packages it uses, and which files import it (before moving, splitting or deleting it; Rust, Go, TS/JS, Python, from the source, no server) | `codeos deps <file>` (MCP `deps`) |
| Format the lines you changed, never the whole file (the tool `format` with `changed: true`) | `codeos format <file>... --changed [--base <ref>]` |
| Run one test, or a file's tests, and see where it failed | `codeos test <file>:<line>` (no line: the whole file) |
| Run the tests of what you changed in git | `codeos test --changed` (`--base main`: the whole branch) |
| The values at a line while a test runs, or where a test panics | `codeos debug --break <file>:<line> --run <test file>:<line> [--when <expr>]` |

Still use grep for plain text: log messages, config keys, TODOs, file names.

**Editing text: `edit files`, never a Python script or sed.** One call changes many files and
any text file (Rust, TOML, JS, CSS, Markdown), with no language server. Each `old` must occur
`count` times (1 by default, or `"all"`), or the whole call fails before any file is written
and names the edit with the nearest text. It prints a diff, keeps permissions, symlinks and
line endings, and `--check` adds the diagnostics. A script cannot do these: it writes the
first files before it fails at the fifth, a replace that matches nothing passes silently,
nothing says what changed, and a person sees an opaque script, not a diff.

Before, a Python script:

```sh
python3 - <<'E'
def sub(f, pairs):
    s = open(f).read()
    for a, b in pairs:
        assert s.count(a) == 1, (f, s.count(a), a[:60]); s = s.replace(a, b)
    open(f, 'w').write(s)
sub('src/events.rs', [('marks.join("   ")', 'marks.join("  ")')])
sub('README.md', [('three marks', 'two marks')])
E
cargo check
```

After, the same as one call:

```sh
codeos edit files --check <<'E'
{"edits": [
  {"file": "src/events.rs", "old": "marks.join(\"   \")", "new": "marks.join(\"  \")"},
  {"file": "README.md", "old": "three marks", "new": "two marks"}
]}
E
```

`file` can be a list of paths (the same edit in each). Other forms: `{file, from, to, new}` replaces from the start of one marker to the end of
another, `{file, symbol, new}` a symbol, `{file, create}` a new file, `{file, append}` text at
the end; `"regex": true` makes `old` a regex (`$1` in `new`). `--dry-run` shows the diff only.
For an edit computed from file text, send one `run_code` that reads with
`tools.read_file({file})` and `tools.list_files({pattern})` and writes with
`tools.edit_files({edits})`.

**As MCP tools.** If your tools include `definition`, `type_definition`, `refs`, `implementations`, `calls`, `impact`, `context`, `hover`, `symbols`, `deps`,
`diagnostics`, `problems`, `verify`, `test`, `debug_snapshot`, `rename`, `replace_symbol`, `insert_after_symbol`, `insert_before_symbol`, `rename_param`, `add_param`, `remove_param`, `move_symbol`, `safe_delete`, `edit_files`, `structural_edit` and `organize_imports` from the `codeos` MCP server, call those instead of running the
commands: same arguments (`file`, `line`, `column`, from 1), same answers.

**Several calls in one step.** When you would make many calls and read every answer, such
as hover on each of 20 references or refs then a filter, send one `run_code` instead: a
JavaScript async function body that calls `await tools.refs({file, line, column})` and the
other tools with the same arguments, and returns only what you need. Query tools give JSON
there (`refs` gives `{references: [{path, line, column, text}]}`); a tool error is thrown.

## Positions

- `<file>:<line>:<col>`, **both counting from 1**, column in characters. Any character of
  the name works.
- To get a position without counting columns, run `codeos symbols <file>` and copy the
  `path:line:col` of the symbol, or take the line number from your editor/grep and the
  column of the name in that line.
- Output paths are relative to the project root (the folder with Cargo.toml, go.mod,
  package.json, pyproject.toml, .git, ...), not to your current folder.

## Reading the output

Text output is one result per line, like `grep -n`:

```
$ codeos refs src/api.rs:40:8
src/api.rs:40:8  pub fn load(id: u64) -> Result<User> {
src/http.rs:112:20  let user = api::load(id)?;
$ codeos diagnostics src/api.rs
src/api.rs:41:18  error E0308  mismatched types [rustc]
   |
41 |     let n: u32 = "a";
   |            ---   ^^^ expected `u32`, found `&str`
   |            |
   |            expected due to this
```

Errors and warnings are drawn on their code, in every language: `^` marks the error, `-` a
related place with why it matters, `:::` another file, and `=` the rest of the message. That
is often enough to fix it without opening the file. For the lines alone:
`codeos diagnostics <file> | grep -E '^[^ ]+:[0-9]+:[0-9]+  '`.

Add `--json` for one object to parse:

- refs: `{"ok":true,"server":..,"references":[{"path","line","column","text"}]}`
- def: same with `"definitions"`; typedef: same with `"type_definitions"`; impl: same with `"implementations"`; hover: `{"ok":true,"hover":"<markdown>"}`
- calls: `{"ok":true,"direction":"incoming","roots":[{"name","path","line","column","sites","calls":[...]}]}`
- context: `{"ok":true,"budget","tokens","symbol":{"name","kind","path","line"},"docs","source":{"path","start_line","total_lines","shown_lines","text"},"types":[{"path","line","header"}],"callers":[{"name","path","line","calls","text"}],"tests":[..as impact..],"cut":[{"section","omitted","at"}]}`
- impact: `{"ok":true,"symbol":..,"callers":[..as calls..],"tests":[{"path","line","name","command"}],"files":[{"path","refs"}]}`
- symbols: `{"ok":true,"symbols":[{"name","kind","container","path","line","column"}]}`
- diagnostics: `{"ok":true,"errors":N,"warnings":N,"diagnostics":[{"path","line","column","end_line","end_column","severity","code","source","message","text","related":[{"path","line","column","end_line","end_column","message","text"}],"rendered"}]}` (`rendered`: the drawing, when there is one)
- problems: `{"ok":true,"errors":N,"warnings":N,"files":N,"total":N,"shown":N,"truncated":bool,"notes":[..],"problems":[..as diagnostics]}`
- edit: `{"ok":true,"op","symbol","path","first","last","errors":N,"warnings":N,"diagnostics":[..as diagnostics]}`
- rename: `{"ok":true,"edits":N,"files":[{"path","edits"}],"leftovers":[{"path","line","text"}]}`
- any failure: `{"ok":false,"error":"..."}`

Exit codes: 0 answered (also "nothing found", printed on stderr), 1 failed, 2 bad usage.
`diagnostics` exits 0 even with errors: read the lines or `errors`.

## Habits that pay off

- **After editing code, run `codeos verify`** before saying the change works: errors,
  tests of what you changed and untested callers in one call, exit 0 only when it is OK.
- **When the project has shapes (`.codeos/shapes/`), `codeos shape check` is the task.** Each
  is a command and the output the person edited it to print: change the code, never the
  `.out` file, until it passes. Fix the first difference first; later ones often follow from it.
- **For one file, `codeos diagnostics` on it is the quick check.** It includes the compiler's own check (cargo check, tsc) and is
  much faster than a full build when the server is warm.
- **Before editing an unfamiliar function, run `codeos context`** instead of separate def, hover, refs and calls calls. If its Cut list names something you need, ask for it or raise `--budget`.
- **Before changing a function, run `codeos impact`** for its callers, the tests to rerun and the files it touches.
- **Before changing a function's signature, run `codeos refs`** on it to see every caller,
  or `codeos calls --depth 2` to see the callers of those callers too.
- **Prefer `codeos edit replace` / `insert-after` / `insert-before` to text edits for whole functions.** The symbol is a name path (`Table::row_of`); no whitespace or duplicated line can make it fail, and the file's diagnostics come back at once.
- **Rename with `codeos rename`, not search and replace.** Read its "Not renamed" list:
  mentions in comments, docs and strings that you should update by hand.
- **Move files with `codeos mv`, not `mv` or `git mv`.** It updates Rust `mod` lines and
  TypeScript/JavaScript imports that point at the file, so the build does not break.
- **Run tests with `codeos test <file>:<line>`, not the test tool directly.** It knows
  each tool's filter syntax and answers with the failing `path:line` and the assertion's
  values instead of the whole output. After a fix, run the same line again.
- **When a test fails and the cause is not obvious, take a debug snapshot before adding
  prints.** Break on the line you suspect, `--run` the failing test, add `--when` to catch
  only the bad case. A panic or failing assert is a hit too, so even one breakpoint early in
  the test shows the values at the line that failed. It never changes the code, so there is
  nothing to clean up after.
- `nothing found` usually means the position is off by a column. Recheck with `codeos
  symbols <file>`.

## Speed

The first query in a project starts a background daemon that loads the server (a few
seconds, up to a minute on a large project); after that queries answer in well under a
second, and the daemon picks up files changed on disk by itself. Start it early with
`codeos lsp warm .` (returns at once). `codeos lsp stop` ends it; `--no-daemon` runs one
query on its own.

Full reference: `docs/agents.md` in the CodeOS repository
(https://github.com/feryadialoi/codeos/blob/main/docs/agents.md).
