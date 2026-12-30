# 11. The CLI and MCP server for AI agents

In this tutorial you will learn to run the `codeos` commands that give a coding agent answers from the language server, register the MCP server with your agents, and install the agent skills.

The commands work in a terminal, without the editor. Run them from the project folder. The full reference is [docs/agents.md](../agents.md).

## 1. Learn the position format

Most commands take a position: `<file>:<line>:<column>`.

- Lines and columns count from 1.
- A column counts characters, not bytes.
- Point at any character of the name.
- The file can be relative to the current folder.

Output is one result per line, `path:line:column  text`, so it reads like `grep -n`. Add `--json` to any query to get one JSON object with an `"ok"` field.

To find exact positions in a file, list its symbols first:

```
$ codeos symbols src/review.rs
src/review.rs:23:1  struct Source
src/review.rs:26:5  field label  (in Source)
```

Add `--query <text>` to search the whole project:

```
$ codeos symbols src/review.rs --query open_review
src/review.rs:275:12  function open_review  (in App)
```

The first query in a project starts a background daemon that keeps the language server loaded, so later queries answer fast. Run `codeos lsp warm .` to start it ahead of time, and `codeos lsp stop` to stop it.

## 2. Find definitions, references and types

Run `codeos def` to see where a symbol is defined:

```
$ codeos def src/review.rs:248:32
src/review.rs:82:8  pub fn sources(top: &Path) -> Vec<Source> {
```

Run `codeos refs` to see every use of it:

```
$ codeos refs src/review.rs:175:8
src/review.rs:175:8  pub fn hunk_key(rel: &str, hunk: &[String]) -> u64 {
src/review.rs:184:5  hunk_key(&f.rel, &f.header)
```

Run `codeos hover` to see its type and docs, as Markdown:

```
$ codeos hover src/review.rs:175:8
```

## 3. See who calls a function

Run `codeos calls` on a function:

```
$ codeos calls src/testrun.rs:55:4
src/testrun.rs:55:4  declared
src/testrun.rs:70:26    rust_test
src/testrun.rs:85:26    go_test
```

Add `--outgoing` to see what it calls instead. Add `--depth 2` or `--depth 3` to go more levels.

## 4. Check what a change will touch

Before you change a function, run `codeos impact`. You see its callers, the tests that reach it with the command that runs each, and the files that use it:

```
$ codeos impact src/csv.rs:42:8
Callers
  src/csv.rs:42:8  parse
  src/ui.rs:310:21    draw_csv
Tests
  src/csv.rs:210  splits_quoted_fields  cargo test 'splits_quoted_fields'
Files
  src/csv.rs  6 refs
  src/ui.rs  2 refs
```

Before you edit a function you do not know, run `codeos context`. It gives the symbol, its docs, its source, its types, its callers and its tests in one answer:

```
$ codeos context src/csv.rs:82:8 --budget 500
```

`--budget` is the size of the answer in tokens (default 4000). What does not fit is listed at the end under a Cut heading.

## 5. Check for errors

Run `codeos diagnostics` on one or more files:

```
$ codeos diagnostics src/main.rs web/app.ts
src/main.rs:3:18  error E0308  mismatched types [rustc]
  |
3 |     let n: i32 = "x";
  |            ---   ^^^ expected `i32`, found `&str`
  |            |
  |            expected due to this

web/app.ts:2:7  error 2741  Property 'age' is missing in type '{ name: string; }' but required in type 'User'. [ts]
  |
1 | interface User { name: string; age: number }
  |                                --- 'age' is declared here.
2 | const u: User = {
  |       ^
```

Each error and warning is drawn on its code, whatever the language: `^` marks the error, `-` a related place and why it matters. Edits, `codeos verify` and `codeos problems` draw errors too.

The command exits 0 whatever it finds. With `--json`, read the `errors` field.

To check the whole project instead of named files, run `codeos problems [<dir>] [--severity error|warning]`. It lists every error and warning, also in files nobody opened, then a count line such as `1 error, 1 warning in 1 file` (the first 500 problems, the first 20 errors drawn, and it says when there are more).

## 6. Verify a change

After an edit, run `codeos verify`. It checks the files changed in git: their diagnostics, their tests, and the changed functions that have callers no test ran.

```
$ codeos verify
VERIFY FAILED  2 files, 1 error, 0 warnings, 1 of 1 test run failed, 1 untested caller

Diagnostics
  src/lib.rs:3:7  error  cannot add `&str` to `i32`
```

Add `--base main` to also check everything since the branch split from `main`. The exit code is 0 only when there are no errors and every test passed.

## 7. Rename a symbol

Run `codeos rename` with the position and the new name:

```
$ codeos rename src/editor.rs:200:12 word_around
Renamed word_at → word_around with rust-analyzer: 4 edits in 2 files
  src/editor.rs    3
  src/language.rs  1
Not renamed: 1 mentions the language server does not track
  README.md:12  `word_at`
```

Add `--dry-run` to see the edits without changing files.

To move or rename a file and update `mod` lines and imports, run `codeos mv <from> <to>`.

To rearrange code the way Refactor / Quick Fix does (Rust, Go, Java), run `codeos edit structural <action> <file>:<line>:<col>`. The actions are `split-args`, `join-args`, `arg-left`, `arg-right`, `statement-up`, `statement-down`, `remove-surrounding` and `surround --with if`. `codeos edit structural list <file>:<line>:<col>` names the ones that apply at that position. The file is saved and the lines changed are printed.

To change text in several places or files in one step, run `codeos edit files` with the edits as JSON on stdin. It replaces writing a Python script or `sed -i`: every edit says how many times its text must occur (1 unless you say), nothing is written unless all edits apply, a wrong match names the edit and shows the nearest text, and `--check` adds the diagnostics of the changed files. In MCP it is the tool `edit_files`.

Before, a Python script:

```sh
python3 - <<'E'
def sub(f, pairs):
    s = open(f).read()
    for a, b in pairs:
        assert s.count(a) == 1, (f, s.count(a), a[:60]); s = s.replace(a, b)
    open(f, 'w').write(s)
sub('src/events.rs', [('marks.join("   ")', 'marks.join("  ")')])
sub('src/top/console.rs', [('f.set("model", "opus")', 'f.set("model", "sonnet")')])
sub('README.md', [('three marks', 'two marks')])
E
cargo check
```

After, one call that changes all three files or none, and names the failing edit:

```sh
codeos edit files --check <<'E'
{"edits": [
  {"file": "src/events.rs", "old": "marks.join(\"   \")", "new": "marks.join(\"  \")"},
  {"file": "src/top/console.rs", "old": "f.set(\"model\", \"opus\")", "new": "f.set(\"model\", \"sonnet\")"},
  {"file": "README.md", "old": "three marks", "new": "two marks"}
]}
E
```

`file` can be a list of paths, for the same edit in each. The other forms are `{file, from, to, new}` (replace a range from one marker to another), `{file, symbol, new}`, `{file, create}` and `{file, append}`, and `old` can be a regex with `regex: true`. `--dry-run` prints the diff and writes nothing. A program in `run_code` can read files with `tools.read_file` and `tools.list_files` and send the computed edits as one `tools.edit_files` call.

To format only the lines you changed, run `codeos format <file> --changed`. It asks the language server to format each changed range and never touches the rest of the file; a server that cannot format ranges is named and the file stays as it was.

To use the language server's quick fixes and refactors (add a missing import, extract a variable), list them with `codeos fix <file>:<line>:<col>` (add `--end <line>:<col>` for a selection), then apply one with `--apply <number|exact title>`:

```
$ codeos fix src/main.rs:2:17 --end 2:22 --apply "Extract into variable"
Applied: Extract into variable (rust-analyzer)
  src/main.rs  lines 2-3 (+2 -1)
Diagnostics: none
```

## 8. Edit a symbol by name

`codeos edit` changes a whole symbol by its name, not by matching text. The symbol is a name path such as `parse`, `Table::row_of` or `tests::parse_works`. The text comes from `--text-file` or from stdin.

Replace a function:

```
$ codeos edit replace src/lib.rs add < new_add.txt
src/lib.rs:25-28  replaced function add
Diagnostics: 1 errors, 0 warnings
src/lib.rs:26:9  error E0425  cannot find value `undefined_name` in this scope [rustc]
```

Add a function after or before another one:

```
$ codeos edit insert-after src/lib.rs add --text-file sub.txt
$ codeos edit insert-before src/lib.rs add --text-file setup.txt
```

Rename a parameter of a function, in every file:

```
$ codeos edit rename-param src/lib.rs add a left
```

Add a parameter, or remove one, and change every call to match. `--at` is the new
parameter's index and `--value` is what each call passes for it:

```
$ codeos edit add-param src/lib.rs Shape::area "h: u32" --at 1 --value 5
src/lib.rs:6  added parameter `h: u32` at 1 to impl Shape/area with the argument `5`: 4 edits in 2 files
  src/lib.rs  3
  src/other.rs  1
Diagnostics: none
$ codeos edit remove-param src/lib.rs Shape::area h
```

If one use of the function is not a call it can edit (it is passed as a value, say), nothing is
changed and the place is listed.

Move a function to another file (Rust module or Go file of the same package), with its doc
comments, and fix the paths, `use` lines and imports that refer to it. The MCP tool is
`move_symbol`:

```
$ codeos edit move-symbol src/lib.rs helper src/util.rs
src/lib.rs:7-10  moved function helper to src/util.rs
  src/util.rs  made helper pub(crate), since it is used outside its new module
  src/lib.rs:2  added `mod util;`
  src/lib.rs:1  Import `crate::util::helper`
Diagnostics: none
```

Add `--dry-run` to see the plan first.

Each edit prints the file's diagnostics after the edit.

## 9. Run a test

Run `codeos test` with a line inside a test:

```
$ codeos test src/lib.rs:14
FAILED fails in 0.1 s  (cargo test 'fails')
  src/lib.rs:14:9  assertion `left == right` failed
        left: 6000
       right: 6001
```

Without a line, every test in the file runs. `codeos test --changed` runs the tests of the files changed in git. The exit code is 0 when the tests passed and 1 when not.

## 10. Look inside a running test

Run `codeos debug` with a breakpoint and the test to run. At each hit you see the call stack and the local variables:

```
$ codeos debug --break src/lib.rs:11 --when "line > 1000" --run src/lib.rs:21
Debugged test totals_the_cart: 1 hit, the program exited with code 0

Hit 1: breakpoint 1.1 at src/lib.rs:11 in shop::total
  stack:
    src/lib.rs:11  shop::total
    src/lib.rs:26  shop::tests::totals_the_cart
  locals:
    sum: long = 600
    line: long = 5400
```

`--when` stops only when the expression is true. `--hits` sets how many hits are recorded (default 3). The debuggers are lldb-dap (Rust, C, C++, Swift), dlv (Go) and debugpy (Python).

## 11. Show the output you want with shapes

A shape is a command and the output you want from it.

1. Run `codeos shape new tasks -- sh .codeos/shapes/tasks.sh`. CodeOS saves what the command prints as `.codeos/shapes/tasks.out`.
2. Edit `tasks.out` into the output you want. Write `{{any}}` for text that changes on every run.
3. Run `codeos shape check`. You see each difference: `+` a line the output should have, `-` a line it should not have.

That difference is the agent's task. The agent changes the code until `codeos shape check` passes. `codeos verify` runs the shapes too.

## 12. Register the MCP server

`codeos mcp` serves the same answers as MCP tools, for agents that call tools instead of running commands.

1. Run `codeos mcp install`. It registers the server with each agent it finds: Claude Code, Codex, agy, opencode and pi.
2. To register it with some agents only, run `codeos mcp install --agents "claude pi"`.
3. Run `codeos mcp tools` to list the tools.

The install script registers the server for you, and `codeos update` refreshes the registration with the skills and the Claude Code plugin. The install script prints a line that starts with `MCP server,` for each agent. Pass `--no-mcp` to the install script to skip it.

| MCP tool | Same as |
|---|---|
| `definition`, `type_definition`, `refs`, `implementations`, `hover` | `codeos def`, `typedef`, `refs`, `impl`, `hover` |
| `calls`, `impact`, `graph`, `context` | `codeos calls`, `impact`, `graph`, `context` |
| `preview` | `codeos preview --plain`: draws Markdown or one Mermaid diagram (`text`) |
| `symbols`, `deps`, `diagnostics`, `problems` | `codeos symbols`, `deps`, `diagnostics`, `problems` |
| `find`, `syntax` | `codeos find`, `codeos syntax` |
| `verify`, `test`, `debug_snapshot` | `codeos verify`, `test`, `debug` |
| `shape_check` | `codeos shape check` |
| `rename`, `move` | `codeos rename`, `mv` |
| `format` | `codeos format` |
| `organize_imports` | `codeos imports` |
| `code_actions`, `apply_code_action` | `codeos fix`, `codeos fix --apply` |
| `replace_symbol`, `insert_after_symbol`, `insert_before_symbol`, `rename_param`, `add_param`, `remove_param`, `move_symbol` | `codeos edit replace`, `insert-after`, `insert-before`, `rename-param`, `add-param`, `remove-param`, `move-symbol` |
| `edit_files` | `codeos edit files` |
| `structural_edit` | `codeos edit structural` |
| `safe_delete` | `codeos edit safe-delete` |
| `review_comments`, `review_done` | `codeos review comments`, `review done` |
| `run_code` | Code mode: a short program that calls the tools above |

`run_code` lets the agent chain several tools in one call. It sends a JavaScript program, CodeOS runs it in a sandbox, and only what the program returns comes back. For example, to list the references to a function outside the tests:

```js
const { references } = await tools.refs({ file: "src/query.rs", line: 260, column: 8 });
return references.filter((r) => !r.path.startsWith("tests/")).map((r) => `${r.path}:${r.line}`);
```

The answer is JSON:

```
{
  "tool_calls": 1,
  "result": ["src/daemon.rs:244", "src/mcp.rs:709", "src/query.rs:225", "src/query.rs:260", "src/symedit.rs:442", "src/verify.rs:541"]
}
```

Each tool is `tools.<name>(args)` with the same arguments as the tool itself. Query tools give their JSON (as `--json` prints it), the others their text. A tool error is thrown. See [the MCP server section of docs/agents.md](../agents.md#mcp-server) for the limits.

## 13. Answer review comments and annotations

When you review an agent's work in CodeOS and leave comments, or annotate lines with `Space N` (see [10. Agents: review and annotations](10-agents-review-and-annotations.md)), the agent reads them from its checkout:

```
$ codeos review comments
#1 a.txt:2-3 (open)
  make these upper case
  on these lines:
    TWO
    three
```

The agent makes the change, then marks the comment done with a reply:

```
$ codeos review done 1 "THREE now"
```

`--all` lists done comments too. `--branch <name>` reads another branch's comments, and `-C <dir>` runs as if in `<dir>`.

## 14. Install the agent skills

CodeOS has three skills that teach an agent these commands:

| Skill | Teaches the agent to |
|---|---|
| `codeos-code-intel` | Use `codeos refs`, `calls`, `impact`, `context`, `def`, `hover`, `symbols`, `diagnostics`, `verify`, `rename`, `test` and `debug` instead of grep |
| `codeos-review-handoff` | Work in its own worktree and branch, report work for Review Agent Work, and answer review comments and annotations |
| `codeos-theme-creator` | Make a CodeOS color theme with `codeos theme new` and `codeos theme check` |

In Claude Code, install them as a plugin:

```
/plugin install codeos --marketplace feryadialoi/codeos
```

Or from a shell:

```
$ claude plugin marketplace add feryadialoi/codeos
$ claude plugin install codeos@codeos
```

In Claude Code the skills are named `codeos:codeos-code-intel`, `codeos:codeos-review-handoff` and `codeos:codeos-theme-creator`. `claude plugin update codeos@codeos` updates them.

Codex, agy, opencode and pi read skills from `~/.agents/skills`. The install script copies the skills there when `~/.agents` exists, and installs the Claude Code plugin when the `claude` command is there. Pass `--no-skill` to skip the skills.

## Commands in this tutorial

| Command | Action |
|---|---|
| `codeos symbols <file> [--query <text>]` | A file's symbols, or a project-wide search |
| `codeos find <path>... <pattern> [--lang L]` | Code by its syntax tree: `'$A.unwrap()'`, `'foo($$$)'`, or a `(query) @capture` |
| `codeos syntax <file>:<line>:<col>` | The syntax nodes around a position, innermost first |
| `codeos def <file>:<line>:<col>` | Where the symbol is defined |
| `codeos typedef <file>:<line>:<col>` | Where the type of a variable, parameter or expression is defined |
| `codeos refs <file>:<line>:<col>` | Every reference to the symbol |
| `codeos impl <file>:<line>:<col>` | The types that implement an interface or trait; on a type, the interfaces it implements or its impl blocks |
| `codeos hover <file>:<line>:<col>` | Its type and docs |
| `codeos calls <file>:<line>:<col> [--outgoing] [--depth N]` | Who calls the function, or what it calls |
| `codeos impact <file>:<line>:<col> [--depth N]` | Callers, tests and files that depend on it |
| `codeos graph <file>:<line>:<col> [--depth N] [--format text\|mermaid\|json]` | The symbol, its callers, callees and implementations as a graph |
| `codeos context <file>:<line>:<col> [--budget N]` | Everything about the symbol in one answer |
| `codeos diagnostics <file>...` | Errors and warnings |
| `codeos imports <file>...` | Remove unused imports and sort the rest, save, list the lines |
| `codeos problems [<dir>] [--severity error\|warning]` | Every error and warning in the project |
| `codeos verify [--base <ref>]` | Is the change OK |
| `codeos rename <file>:<line>:<col> <new_name> [--dry-run]` | Rename in every file |
| `codeos fix <file>:<line>:<col> [--end <line>:<col>] [--apply <number\|title>]` | List or apply quick fixes and refactors |
| `codeos mv <from> <to>` | Move a file and update references |
| `codeos deps <file>` | The project files it imports, the packages it uses, and the files that import it |
| `codeos edit replace\|insert-after\|insert-before <file> <symbol> [--text-file F]` | Edit a symbol by name |
| `codeos edit rename-param <file> <symbol> <param> <new_name>` | Rename a parameter |
| `codeos edit files [--dry-run] [--check]` | Edits over many files as JSON on stdin, all or none (instead of a Python script or sed) |
| `codeos edit structural <action> <file>:<line>:<col> [--with <template>]` | Split or join arguments, move an argument or statement, surround, remove surrounding |
| `codeos edit add-param <file> <symbol> <param-text> --at <index> --value <expr>`, `remove-param <file> <symbol> <param-name>` | Add or remove a parameter and update every call |
| `codeos edit safe-delete <file> <symbol> [--force]` | Delete a symbol only when nothing uses it |
| `codeos test <file>[:<line>]`, `codeos test --changed` | Run tests |
| `codeos debug --break <file>:<line> [--when EXPR] [--run <file>:<line>]` | Stack and variables at a line |
| `codeos shape new <name> -- <command>`, `codeos shape check` | Wanted output, and the difference |
| `codeos lsp warm .`, `codeos lsp stop` | Start or stop the daemon |
| `codeos mcp install [--agents LIST]`, `codeos mcp tools` | Register the MCP server, list its tools |
| `codeos review comments`, `codeos review done <id> [reply]` | Read and answer review comments |

Back: [10. Agents: review and annotations](10-agents-review-and-annotations.md).
