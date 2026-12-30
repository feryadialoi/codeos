<div align="center">

# ⌨️ CodeOS

**A code editor for the terminal with a whole IDE inside, built to work alongside AI coding agents.**

![Release](https://img.shields.io/github/v/release/feryadialoi/codeos?color=61afef)
![Rust 2024](https://img.shields.io/badge/rust-2024-b7410e?logo=rust)
![macOS and Linux](https://img.shields.io/badge/platform-macOS%20%7C%20Linux-lightgrey?logo=apple)
![MCP server](https://img.shields.io/badge/MCP-server-8a63d2)
![License: MIT](https://img.shields.io/badge/license-MIT-blue)

[Why CodeOS](#-why-codeos) · [Showcase](#-showcase) · [Install](#-install) · [Features](#-features) · [For AI agents](#-for-ai-agents) · [Keys](#-keys) · [Settings](#-settings)

<img src="docs/images/hero.png" alt="CodeOS editing Rust: the Explorer, sticky scope headers, inlay hints, semantic colors and a hover with docs" width="900">

</div>

## ✨ Why CodeOS

One binary that runs anywhere a terminal does, over SSH too, with what you would otherwise
open an IDE for. Agents get the same language servers and debugger as commands, and you keep
the final say on what they change.

| Capability | What you get |
|---|---|
| 🎹 **Vim first, but approachable** | Full vim (operators, text objects, macros, registers, ex commands) with `Space` and a letter for every command, so no terminal steals a key. `mode = "default"` gives VS Code keys instead |
| 🧠 **Language servers** | Completion, diagnostics, hover, go to definition, references, call hierarchy, rename, quick fix, inlay hints and semantic colors for Rust, Go, Python, TypeScript, Java, Swift, HTML, Markdown, SQL and any server you add |
| 🧪 **Run and debug tests** | `▶ Run` and `⏵ Debug` on every test, results in a panel, breakpoints, stepping and variables (cargo, go, pytest, jest, vitest, bun, Robot Framework, Karate) |
| 🌿 **Git built in** | Gutter markers, hunk stage and reset, a Source Control view, blame, and zdiff3 merge conflicts |
| 🤖 **Made for agents** | `codeos refs`, `def`, `hover`, `calls`, `impact`, `context`, `rename`, `test` and `debug` as commands and as MCP tools, grep-like output or `--json` |
| 👀 **Review Agent Work** | Accept or reject an agent's changes hunk by hunk, and comment on a hunk for the agent to fix |
| 📝 **Markdown and CSV** | Markdown read rendered (tables, task boxes, highlighted code blocks) and CSV as an aligned table, both on `Space m`, still editable; a Markdown Preview beside the text (`Space v`) that draws Mermaid, C4 and OpenAPI blocks; Mermaid, SVG and images as real pictures in Rex, kitty and Ghostty, as text elsewhere |
| 🎨 **Themes and Lua** | Bundled themes that follow your terminal, your own theme files, remappable keys and `init.lua` |

## 📸 Showcase

<table>
<tr>
<td width="50%"><img src="docs/images/markdown.png" alt="Markdown reading view"><br><b>Markdown, read rendered.</b> Headings, task boxes, links as their text, aligned tables and code blocks in their language. The cursor's line stays raw for editing.</td>
<td width="50%"><img src="docs/images/csv.png" alt="CSV table view"><br><b>CSV as a table.</b> Columns aligned, numbers to the right, the header pinned and the cursor's cell marked.</td>
</tr>
<tr>
<td width="50%"><img src="docs/images/calls.png" alt="Call hierarchy with a preview"><br><b>Call Hierarchy.</b> Who calls a function, as a tree you expand, with a live preview of each call site.</td>
<td width="50%"><img src="docs/images/tests.png" alt="Test lenses and Test Results"><br><b>Tests in place.</b> <code>▶ Run</code> and <code>⏵ Debug</code> after every test header, the last result next to it, the output below.</td>
</tr>
<tr>
<td colspan="2"><img src="docs/images/picker.png" alt="Go to File with a preview"><br><b>Go to File.</b> Fuzzy, respects <code>.gitignore</code>, and previews the file in its colors before you open it.</td>
</tr>
</table>

## 🚀 Install

```sh
curl -fsSL https://raw.githubusercontent.com/feryadialoi/codeos/main/install.sh | sh
```

This installs a prebuilt binary to `~/.local/bin/codeos` (macOS and Linux, checked against
its SHA-256 sum). For the agents it finds, it also installs CodeOS's agent skills (as a
plugin in Claude Code, in `~/.agents/skills` for Codex, agy, opencode and pi) and registers
its MCP server.

`codeos update` installs the latest release the same way when it is newer than yours
(`--check` only says whether there is one).

`codeos uninstall` removes it again: the binary, the MCP registrations, the plugin and skills,
and the daemons' cache. It lists what it removes and asks first. Your settings stay unless you
add `--purge`, and language servers stay, since other editors may use them.

The skills alone, in Claude Code:

```
/plugin install codeos --marketplace feryadialoi/codeos
```

| Option (`sh -s -- ...`) | Does |
|---|---|
| `--build` | Build from source with cargo |
| `--dir DIR` | Install into DIR (or set `CODEOS_INSTALL_DIR`) |
| `--no-skill` | Leave out the agent skills |
| `--no-mcp` | Don't register the MCP server |

## 👣 First steps

```sh
codeos              # the current folder as the project
codeos ~/work/api   # another folder
codeos src/main.rs  # open a file
```

| Key | Does |
|---|---|
| `Space p` | Go to File |
| `Space Space` | All Commands: every command, with its key |
| `i` then `Esc` | Type, then back to Normal mode |
| `Space w`, `Space q` | Save, Close Editor (`:wq` and friends work too) |
| `?` | Every key, the ones for where you are first |

Language servers install with `codeos lsp install <language>`; `codeos lsp status` shows
which are there.

Hands-on tutorials for every feature, from editing to debugging, Git and agents, are in
[docs/tutorial](docs/tutorial/README.md).

## 🧰 Features

**Editing:** multi-cursor (`Cmd+D` or vim `gn`, add cursor above and below with vim `gk` `gj`), syntax-aware Expand
Selection, Move, Duplicate and Delete Line, Toggle Comment, auto-indent, folding, word wrap,
snippets with tabstops (`Tab` / `Shift+Tab`, from the language server or your own TOML files),
system clipboard (OSC 52 over SSH), and full vim: operators and text objects, Visual Block,
registers, macros, marks, surround, `.` repeat, and ex commands (`:s`, `:g`, `:norm`,
`:sort`, ranges).
Spell check underlines misspelled words in Markdown and git commit messages (`spell =
"comments"` adds comments and strings in code, never the code itself): `]s` `[s` move between
them, `z=` suggests, `zg` adds a word to `spell.txt`, `zw` marks one wrong. Names used in the
file count as words, and only the lines on screen are checked.
`.editorconfig` is followed when a file opens and on save: indent style and size (over the
detected indent), line endings, the final line break and trailing whitespace.

**Navigation:** Go to File (fuzzy, respects `.gitignore`), Go to Symbol, Go to Open
Editor, Open Recent, Find in File, Find and Replace in Project, a jump list across files,
pickers with a preview and their own Normal mode: workspace Diagnostics (`Space X`, Tab filters
by severity), Keymaps (`Space K`, Enter runs one), Registers (`Space y`, Enter pastes), Marks,
the Jump List and Command History, and `Space ;` to resume the last picker. Pinned files as in harpoon: `Space M` pins the
file, `Space 1` to `Space 9` open the pins, `Space '` lists them (`J` `K` reorder, `dd`
removes); each project keeps its own. A quickfix list as in vim, filled by
`:grep`, `:vimgrep`, `:cdiag` or `Ctrl+Q` in a picker, shown by `:copen`, stepped with `]q` `[q`,
and edited in one go with `:cdo` and `:cfdo` (one undo step per file).

**Code intelligence:** syntax highlighting with tree-sitter (Rust, Go, Python, JavaScript,
TypeScript, TSX, JSON, YAML, TOML, Shell, Bend, SQL, pip requirements files; Robot Framework
and Gherkin/Karate `.feature` files by their own lexers, with tests, keywords and scenarios in the
Outline), and language servers for Rust, Go, Python,
JavaScript/TypeScript, HTML, Java, Swift, Bend, SQL (PostgreSQL), Robot Framework (RobotCode,
which also finds the keywords of libraries installed in the project's `.venv`) and Karate (a
server built into codeos: Go to Definition of `read('...')` and `call read('...@tag')` paths,
variables and `karate-config.js` keys, completion of verbs, variables, paths and tags, hovers,
callers of a feature, and paths or tags that lead nowhere): completion, diagnostics inline and in
Problems, Go to Definition, Implementation and Type Definition, Find References, Call
Hierarchy (callers and callees as a tree you expand), Hover, parameter hints, inlay hints,
highlight of the symbol under the cursor, Rename Symbol, Quick Fix, Format Document. In Go,
Java and Rust, Refactor / Quick Fix also lists CodeOS's own edits on the syntax tree: put
arguments on one line or on separate lines, move an argument left or right, move a statement
up or down with its doc comments and attributes, Surround With (`if`, `for`, `try / catch`
...) and Remove Surrounding ([tutorial](docs/tutorial/02-editing.md#11-rearrange-code-arguments-statements-and-surroundings)). With
Bend 2 installed (`bend version` says 2 or later), Bend files are checked by `bend <file>
--check-only` on open and save instead of bend-language-server, which reads only Bend 1: the
first error shows at its place (in the imported file when it is there, and named on the first
line of the file that imports it), and laws without a proof yet show as information. Sticky
scroll pins the headers of the scopes (impl, function, class) you are inside at the top of the
editor. Each test shows a dim `▶ Run  ⏵ Debug` after its header, to click, and its last result.
`Space E` shows an Outline of the file's symbols beside the editor, as aerial: it follows the
cursor, Enter or a click jumps, `za` `h` `l` fold. Breadcrumbs over the text show the path and
the symbols around the cursor (`api › api.go › Handler › POST /tasks`, closures given to a
call named by its string); a click on a part lists the files or symbols beside it.

**TODO comments:** as todo-comments.nvim marks them, `TODO:`, `FIXME:`, `HACK:`, `WARN:`,
`PERF:`, `NOTE:` and `TEST:` (or `TODO(name):`) inside a comment show their keyword in its own
color and the rest of the comment tinted to match. `Space Y` lists every one in the project
(files git does not ignore) in a picker with a preview; type a kind (`fixme`, `note`) to see
only those. `]t` / `[t` move to the next / previous one in the file.

**Colors in code:** a color value (`#rrggbb`, `#rrggbbaa`, and in CSS, HTML, JS and TS also
`#rgb`, `rgb()` and `hsl()`) is drawn on its own color, as nvim-colorizer does
(`color_swatches`, on by default). `rainbow_brackets = true` colors `()`, `[]` and `{}` by how
deep they nest, six theme colors in turn, in code only (not in strings or comments).

**AI inline completion:** with `ai_completion = "claude"` in config.toml (and
`ANTHROPIC_API_KEY` set), a pause in typing asks Claude (`ai_model`, the newest Haiku by
default) for the text that continues at the cursor, shown dim as in copilot: `Tab` takes it,
`Alt+Right` / `Ctrl+Right` one word, `Esc` or typing drops it. Off by default: nothing is sent.

**Formatters:** Format Document and format on save run the language's own formatter when it
is installed, as conform.nvim does: Go `goimports` then `gofumpt` (else `gofmt`), Rust
`rustfmt` (the crate's edition), Python `ruff format`, JS/TS/JSON/CSS/HTML/Markdown/YAML
`prettier` (the project's node_modules first), TOML `taplo`, shell `shfmt`; otherwise the
language server formats. Only changed lines are replaced, as one undo step; a formatter's
error leaves the text as it was. `[format.go] commands = [["gofumpt"]]` in config.toml
picks your own.

**Linters:** as nvim-lint does, a file is linted when it is opened or saved, in the
background: Go `golangci-lint` (1.x and 2.x), Python `ruff check`, JS/TS `eslint` (the
project's own, when it has an eslint config), shell `shellcheck`. What they find shows with
the language server's diagnostics, named by the linter (`gl`, Problems). `[lint.<language>]`
in config.toml picks your own.

**Markdown:** headings, bold and italic, link text and URLs, `code`, and code blocks in their
own language's colors (```rust, ```go, ```sh ...); links and headings work through marksman.
`Space m` (`Ctrl+Alt+Q`) reads it rendered: headings without `#`, bullets and task boxes, links as
their text without the URL, quotes, rules and aligned tables. Each line stays one line and
the cursor's line shows raw, so editing works as usual.

**Markdown Preview:** `Space v` (`Ctrl+Alt+V`, "Markdown: Open Preview to the Side") opens
the file rendered in a split to the right. It works in any terminal and over SSH. Paragraphs wrap to the split, tables are boxed and their cells wrap, code blocks sit in a
box with their language's colors, and GitHub alerts (`> [!NOTE]`) show their kind. Fenced
diagrams are drawn as text: Mermaid flowchart, sequence, class, state, ER, C4 (Context,
Container, Component, Dynamic, Deployment) and architecture, ```c4 and C4-PlantUML blocks,
and ```openapi blocks (an OpenAPI or Swagger spec, JSON or YAML) as an index of operations,
parameter tables and schema trees. The preview follows the text's cursor and redraws as you
type; a wide diagram scrolls sideways. `codeos preview <file.md>` prints the same in a terminal,
and with no file it reads a pipe: `codeos graph src/a.rs:3:7 --format mermaid | codeos preview`.
Agents get it as the MCP tool `preview`.

**Pictures:** in a terminal with kitty graphics (Rex, kitty, Ghostty) the preview draws Mermaid
diagrams, ```svg blocks and local images (`![](image.png)` on a line of its own) as real
pictures; images on the web are never downloaded and stay their text. While a diagram is half
typed, the last good picture stays with the error under it. A PNG, JPEG, GIF (first frame) or
WebP file opens in a tab that shows it, and `Space v` on an SVG shows its picture beside the
text. Other terminals show the text diagrams; `pictures = false` in config.toml does so
everywhere.

A Markdown viewer of your own can take its place: with `[markdown] viewer = "glow -p"` in
config.toml, `Space v` runs that command on the file instead. A terminal viewer (`glow -p`,
`mdos --term` for MarkdownOS in the terminal) gets the whole screen, kitty images included,
and quitting it brings CodeOS back; an app (`mdos` opens the MarkdownOS window) just opens.

**CSV and TSV:** each column in its own color, and `Space m` (`Ctrl+Alt+Q`) shows the file as a
table: columns aligned, numbers to the right, the header row pinned, the cursor's row and
cell marked. Moving works as in the text; `i` or any edit shows the text again.

**Makefiles:** syntax colors, targets in Go to Symbol, and `▶ Run` on each target, which runs
`make <target>` in the Test Results panel (`Space t` on a target does the same).

**REST client:** `.http` and `.rest` files (the JetBrains / VS Code REST Client format) get
colors and a `▶ Send` on each request; `Space t` sends the one under the cursor on a background
thread and the response opens beside the file: status, time and size, headers, and the body
pretty-printed and colored as JSON, HTML or XML. `@var = value`, `{{var}}`, `{{$uuid}}`,
`{{$timestamp}}`, `{{$randomInt}}`, environments from `http-client.env.json` (HTTP: Select
Environment), and `# @name login` then `{{login.response.body.$.token}}`.

**Python:** a project's Python is found in this order: `[python] interpreter` in config.toml (a
path, or a venv folder), the one picked with Python: Select Interpreter, `$VIRTUAL_ENV`, the
project's `.venv` or `venv`, then `python3` on PATH. A uv project (`uv.lock` or `[tool.uv]`) runs
through `uv run`, which creates `.venv` on first use. Tests, the debugger, the language server,
ruff, black, mypy and the terminal all use that one Python. The status bar names it in a Python
file (`Python 3.12.4 (.venv)`). Python: Select Interpreter lists the project's environments and
the Pythons found, marks the current one, and remembers your pick per project; Automatic goes
back to finding one. The language server restarts to use it.

**Database client:** connections from `[db.<name>] url = ...` in config.toml and the project's
`.env` `DATABASE_URL` (PostgreSQL, MySQL, SQLite, through `psql`, `mysql` and `sqlite3`). Each
statement of a `.sql` file has a `▶ Run`; `Space t` runs the one under the cursor (or the
selection) and the result opens beside it as a table with its row count and time. Database:
Browse lists a connection's tables: Enter shows the first 100 rows, `d` the columns and indexes.
SQL files get their own colors, and PostgreSQL's language server (`codeos lsp install sql`)
shows syntax errors as you type. With your database in the project's
`postgres-language-server.jsonc` (`postgres-language-server init` makes one), it also
completes tables and columns and shows a table's columns on hover.

**MongoDB:** a `mongodb://` or `mongodb+srv://` connection (`[db.<name>]`, or `MONGODB_URI` in
`.env`) runs through `mongosh`. A `.mongodb.js` (or `.mongodb`) file is a playground, as in VS
Code's MongoDB extension: each block of lines up to a blank line has a `▶ Run`, and `Space t`
runs the one under the cursor. The block's last statement is the result, so
`const o = db.orders.findOne()` then `db.orders.find({ total: { $gt: o.total } })` works as
one. Documents show as a table with a column per field (ObjectIds and dates readable, nested
documents as JSON), at most 100 from a cursor. Database: Browse lists the collections: Enter
shows the first 100 documents, `d` the fields seen in them with their types, and the indexes.

**Tasks:** `Space .` lists the project's tasks: package.json scripts (run with npm, pnpm, bun or
yarn by the lockfile), cargo build, test, run, clippy and each `[[bin]]`, Go build, test and
`go run` of each main package, Makefile targets, justfile recipes, Taskfile tasks, and your own
`[[task]] name, cmd, cwd` in config.toml. Enter runs one in a new terminal tab named after it;
the status bar shows it running, then its exit code and time. Task: Rerun Last runs it again.

**Run and debug:** run the test at the cursor or the file's tests (cargo, go, pytest, jest,
vitest, Playwright, bun, Robot Framework, Karate), and debug them with breakpoints, stepping, the call stack and variables
(lldb-dap for Rust, C, C++ and Swift; dlv for Go; debugpy for Python; RobotCode's debugger for
Robot Framework, with breakpoints on keyword lines and `${variables}` in scope). Robot tests run with
`python -m robot` in the project's Python (reports go to `$TMPDIR/codeos-robot`, not the
project); Karate scenarios run through Maven and the project's runner class (the JUnit test
calling `Runner.path(...)` or `@Karate.Test`) with `-Dkarate.options=<file>:<line>`, so a whole
file keeps the runner's tags, or with the `karate` command where there is no pom.xml.

**Git:** change markers in the gutter, hunk preview, stage and reset, a Source Control view
(diff, stage, commit, discard, pull, push), blame, merge conflict resolution (zdiff3), and
Review Agent Work.

**Everywhere else:** a terminal panel with tabs, Split Editor, file icons (Nerd Fonts),
color themes with a live preview, remappable keys, and Lua config in `init.lua`.

**Zen and maximize:** `Space Z` shows the file alone (no Explorer, tabs, status bar, line
numbers or breadcrumbs) with its text centered at `zen_width = 100` columns; opening a panel
ends it. `gw m` or `Ctrl+W m` (View: Maximize Split) lets the focused split fill the editor area, and again
brings the other splits back as they were.

## 🤖 For AI agents

Agents get what the compiler and the debugger know instead of what grep finds, and you keep
the final say over what lands in your checkout.

| For | What | How |
|---|---|---|
| Agent | Definitions, type definitions, references, implementations, hover, symbols, diagnostics | `codeos def`, `typedef`, `refs`, `impl`, `hover`, `symbols`, `diagnostics` |
| Agent | Find code by its syntax tree, no language server: `$A.unwrap()`, `if err != nil { return $ERR }`, or a tree-sitter query; the nodes around a position | `codeos find <path>... <pattern> [--lang L]`, `codeos syntax <file>:<line>:<col>` |
| Agent | Errors and warnings drawn on the code as rustc does it, for every language: the lines involved, a mark under each place and why it matters | `codeos diagnostics <file>...`, MCP `diagnostics`; also after every edit and in `verify` and `problems` |
| Agent | Every error and warning in the project, like the Problems view | `codeos problems [<dir>] [--severity error\|warning]`, MCP `problems` |
| Agent | Who calls a function, or what it calls, as a tree | `codeos calls <file>:<line>:<col> [--outgoing] [--depth N]` |
| Agent | Before changing a function: its callers, tests that reach it, files that use it | `codeos impact <file>:<line>:<col> [--depth N]` |
| Agent | The neighborhood of a symbol as a graph: callers, callees, implementations (text, mermaid or JSON) | `codeos graph <file>:<line>:<col> [--depth N] [--format text\|mermaid\|json]` |
| Agent | Which project files a file imports and which import it | `codeos deps <file>` |
| Agent | Before editing a function: its docs, source, types, callers and tests in one call, within a token budget | `codeos context <file>:<line>:<col> [--budget N]` |
| Agent | After editing: is my change OK? Errors, tests of what changed, untested callers | `codeos verify [--base <ref>]` |
| You and an agent | Program by showing the result: save a command's output, edit it into what it should print, and the difference is the agent's task | `codeos shape new <name> -- <command>`, `codeos shape check` |
| Agent | Replace or insert a function by name, rename, add or remove a parameter (every call follows), then see the diagnostics | `codeos edit replace\|insert-after\|insert-before\|rename-param\|add-param\|remove-param <file> <symbol> ...`; `codeos edit safe-delete <file> <symbol>` deletes only when nothing uses it |
| Agent | Many edits over many files in one call, all or none, with the nearest text when one does not match and an optional diagnostics check: the replacement for a Python script or `sed -i` | `codeos edit files [--dry-run] [--check] < edits.json`, MCP `edit_files` |
| Agent | Put arguments on one line or separate lines, move an argument or statement, surround lines with `if` or `for`, remove what surrounds them (Rust, Go, Java; the tool is `structural_edit`) | `codeos edit structural <action> <file>:<line>:<col>` |
| Agent | Format only the lines it changed (never the whole file), through the server's range formatting | `codeos format <file>... --changed [--base <ref>]` (MCP `format`) |
| Agent | Move a function, type or constant to another file (Rust module, Go file of the same package) and fix the paths and imports that refer to it | `codeos edit move-symbol <file> <symbol> <to-file> [--dry-run]`, MCP `move_symbol` |
| Agent | Rename a symbol in every file | `codeos rename <file>:<line>:<col> <new_name>` |
| Agent | After an edit: remove unused imports and sort the rest through the language server | `codeos imports <file>...` |
| Agent | List and apply the language server's quick fixes and refactors (MCP `code_actions`, `apply_code_action`) | `codeos fix <file>:<line>:<col> [--end <line>:<col>] [--apply <number\|title>]` |
| Both | Move or rename a file, updating `mod` lines and imports | Explorer `r`, `codeos mv <from> <to>` |
| Agent | Run the test at a line; get pass or fail and each failure's `path:line` | `codeos test <file>:<line>` |
| Agent | The stack and variables at a line, or where a test panics | `codeos debug --break <file>:<line> --run <test>:<line>` |
| Agent | All of the above as tools | `codeos mcp` (registered by `codeos mcp install`) |
| You | Accept or reject an agent's changes hunk by hunk | `Space A`: Review Agent Work |
| Both | You comment on a hunk (`c`); the agent reads it, fixes it, and replies | `codeos review comments`, `codeos review done <id> "reply"` |
| Both | You annotate a line or selected lines of any file; the agent reads them the same way, and its reply shows after the lines | `Space N`, "Agent: Annotate Lines"; `codeos review comments` |
| Both | Skills that teach agents these, and theme making | The `codeos` Claude Code plugin, or [skills/](skills) |

```
$ codeos refs src/review.rs:175:8
src/review.rs:175:8  pub fn hunk_key(rel: &str, hunk: &[String]) -> u64 {
src/review.rs:184:5  hunk_key(&f.rel, &f.header)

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

Positions count from 1, output reads like `grep -n`, and `--json` gives one object. A
background daemon per project keeps the language servers loaded, so after the first query
answers take about 0.05 s. The full guide, with every command, the MCP tools and recipes, is
[docs/agents.md](docs/agents.md).

## 🎹 Keys

`Cmd` keys need a terminal that passes them on through the kitty keyboard protocol (kitty,
Ghostty, WezTerm). Every `Cmd` key also works with `Ctrl` (`Ctrl+P`, `Ctrl+S`, ...), and the
All Commands shows the keys that work in your terminal. Rex and iTerm2 keep `Cmd` for
themselves, which is why vim mode puts every command on `Space`.

### Vim mode

Vim mode is the default. Turn it off with `mode = "default"` in `config.toml`, Keys in
Settings, or **Vim Mode: Toggle** in All Commands. Insert mode is the ordinary
editor, so `Cmd+C`, `Cmd+V` and `Cmd+D` keep working there. Every Normal mode command has a key
without `Cmd` or `Ctrl` (Rex and iTerm2 keep some of those for themselves); vim's `Ctrl` keys
work too.

| Key | Action |
|---|---|
| `Space p`, `Space Space`, `Space s`, `Space b` | Go to File, All Commands, Go to Symbol, Go to Open Editor |
| `Space /`, `Space e`, `Space o`, `Space w`, `Space q` | Toggle comment (the line, or the selected lines), Show/Hide Explorer, Focus Explorer (or Source Control, when it is shown) or back to the file or diff, Save, Close Editor; Find in File is `Space f` or `/`, Find in Project `Space F` |
| `i a I A o O`, `v V` (`Ctrl+v`), `Esc` | Type, select (characters, lines, a block), back to Normal |
| `gn`, `gj` `gk` (`3gj`) | Several cursors: add one at the next match (as `Cmd+D`), below, above; `i a I A c s d x y p P` and `h j k l w b 0 ^ $` then act at every cursor, `v` turns them into one Visual Block, `Esc` goes back to one |
| `gj` or `gk`, `v`, then `d c y I A ~ > <` | Visual Block: act on the same columns of every line; `I`, `A`, `c` type on all of them |
| `h j k l w b e ge 0 ^ $ g_ _ - \| gg G H M L { } % f t ; ,` | Moves, with counts (`3j`) |
| `s` + characters + label | Jump labels (as flash.nvim): every match on screen gets a one or two letter label, type it to jump; works after `d c > < gc g~` (`ds ab` then the label deletes to there) and in Visual; `Enter` takes the nearest, `Esc` stops. `cl` changes one character |
| `zj zk`, `zz zt zb` (`Ctrl+d Ctrl+u Ctrl+f Ctrl+e Ctrl+y`) | Scroll half a page down / up; put the line in the middle, top, bottom (`Ctrl+b` stays Show/Hide Explorer) |
| `zh zl` (`zH zL`), a sideways swipe or `Shift`+wheel | Scroll the editor sideways by half its width (the swipe and wheel by 4 columns), up to the end of the longest line in view; the cursor stays where it is |
| `Shift+Tab Tab` (`Ctrl+o Ctrl+i`), ``` `` ``` | Back and forward through jumps (G, %, n, marks, H M L ...), across files |
| `d c y > < gc` + move or `iw i" i( ap it at ...` | Operators (`dd`, `ciw`, `3>>`, `gcc`, `dit`) |
| `af if`, `ac ic`, `aa ia` | Function, class (struct, impl, interface, type) and argument text objects from the syntax tree (`daf`, `cia`, `yic`); a count or `af` again in Visual takes the one around it |
| `ys{move}{c}`, `yss{c}`, `cs{old}{new}`, `ds{c}`, Visual `S{c}` | Surround with `( [ { < " '` or `` ` `` (`b r B a` in `ys` and `S`; after `ds` and `cs` a letter starts jump labels); an opening bracket adds spaces; `t` works in `cs` and `ds` for tags |
| `x D C S r R J gJ ~ p P gp gP u U .` | Edits (R types over), paste (`gp` leaves the cursor after it), undo, redo (also `Ctrl+R`), repeat (Visual changes too, on a same-size region) |
| `g- g+`, `Space u` | Undo is a tree: an edit after undo keeps the old branch. `g-` `g+` walk the states by time across branches; the Undo Tree panel lists them with their age and change, `j k` preview, `Enter` keeps, `Esc` goes back. With `persistent_undo` (on by default) the history is saved on save and close and comes back when the file opens with the same text |
| `g~ gu gU` + move (`gUiw`, `guu`), `Ctrl+a Ctrl+x` | Change case; add to or take from the number at the cursor |
| `"a` before `y d c p` (`"ayy`, `"ap`, `"A` appends) | Named registers; without one, the system clipboard |
| `gv`, `ZZ`, `ZQ`, `&` | Reselect, write and close, close without saving, repeat the last `:s` |
| `qa` … `q`, `@a`, `@@`, `3@a` | Record a macro into a register, play it (with a count) |
| `ma`, `'a`, `` `a `` | Set a mark; jump to its line or its exact spot |
| `/ n N * #`, `:` | Find, the `:` prompt (Up and Down walk its history; Visual `:` starts with `:'<,'>`) |
| `gf`, `gx`, `]]` `[[`, `g;` `g,` | Open the file under the cursor (`path:line` jumps to the line), open the URL, next / previous function or type, previous / next change |
| Insert: `Ctrl+W`, `Ctrl+U`, `Ctrl+H`, `Ctrl+R {reg}`, `Ctrl+O {cmd}` | Delete a word / to line start / a character, put in a register, run one Normal command |
| `Space \ h l c`, `gw w o m j` (or `Ctrl+W` then `h l w v s q c o m`) | Windows: split, move, close; next window, close the others, maximize, the panel below (see Windows, files and settings) |
| `]d [d`, `]e [e`, `gl` | Next / previous diagnostic or error (wraps, takes a count); the line's diagnostics in a popup |
| `]t [t`, `Space Y` | Next / previous TODO comment; every TODO, FIXME, HACK, WARN, PERF, NOTE and TEST in the project |
| `]c [c`, `Space i`, `Space S`, `Space U` | Next / previous git change; preview, stage, or reset the hunk (reset is undoable and not saved) |
| `Ctrl+j Ctrl+k` (`Ctrl+n Ctrl+p`) in a picker, then `Esc` | Move while typing; `Esc` gives the picker a Normal mode: `j k gg G`, `Enter` opens, `i` types, `Esc` or `q` closes |

`Space` works the same on the welcome screen and in the Explorer (`Enter` opens a file
there).

### Ex commands

| Command | Action |
|---|---|
| `:q` `:q!` `:w` `:wq` `:x` `:wa` `:qa` `:qa!` `:wqa` | Close (quits on the last tab), write, or both, as in vim; `:` with a number goes to that line. With unsaved changes, quitting (`:qa`, `Space Q`, `Ctrl+Q`) asks once for all files together: do it again to quit without saving, or `:wqa` saves them all |
| `:s/old/new/`, `:%s/old/new/gi`, `:3,$s#a#b#g` | Substitute with vim's pattern syntax (`\(` `\|` `\<`, `&`, `\1`); one undo step |
| `:d :m :t :y :j :> :< :norm :sort :e` | Line commands on a range (`N . $ % 'a '<,'> /pat/ +N`), e.g. `:'<,'>m0`, `:%norm A;`, `:sort u` |
| `:g/pat/cmd`, `:v/pat/cmd` | Run a command on the lines that match (or don't), e.g. `:g/TODO/d`; one undo step |
| `:source`, `:lua <code>` | Reload init.lua, run a line of Lua |
| `:grep pat`, `:vimgrep /pat/`, `:cdiag` | Fill the quickfix list with the project's matching lines, or every diagnostic (`Ctrl+Q` in a picker sends its places too) |
| `:copen` `:cclose` `:cn` `:cp` `:cfirst` `:clast` `:cc N` | Show or hide the quickfix list, step through it (`]q` `[q` too) |
| `:cdo cmd`, `:cfdo cmd` | Run an ex command at each entry (`:cdo s/old/new/`, `:cdo norm A;`) or once per file; one undo step per file |

### Default keys

| Key | Action |
|---|---|
| `Cmd+P` | Go to File |
| `Cmd+Shift+P` or `F1` | All Commands |
| `Cmd+F`, `Cmd+G`, `Cmd+Shift+G` | Find in File, Find Next, Find Previous |
| `Ctrl+G` | Go to Line |
| `Cmd+S`, `Cmd+Shift+S` | Save, Save As |
| `Cmd+N`, `Cmd+W` (`Ctrl+W` in Rex), `Cmd+Q` | New File, Close Editor, Quit. The `×` on a tab closes it too |
| `Cmd+C`, `Cmd+X`, `Cmd+V` | Copy, Cut, Paste; with nothing selected they take the whole line |
| `Cmd+Z`, `Cmd+Shift+Z` | Undo, Redo |
| `Alt+Shift+↑`, `Alt+Shift+↓` | Move Line Up, Down |
| `Cmd+Shift+D`, `Cmd+Shift+K` | Duplicate Line, Delete Line |
| `Cmd+/` | Toggle Comment |
| `Cmd+D` | Select the word, then add a cursor at the next match |
| `Cmd+Alt+↑`, `Cmd+Alt+↓` (`Ctrl+Alt+↑`, `Ctrl+Alt+↓`) | Add Cursor Above, Below |
| `Alt+↑`, `Alt+↓` | Expand, Shrink Selection by syntax |
| `Cmd+Shift+O`, or `@` in Go to File | Go to Symbol in File |
| `Cmd+B`, `Cmd+Shift+E` | Toggle Explorer, Focus Explorer |
| `Ctrl+H`, `Ctrl+L` | Focus left / right: Explorer, then each split (not in the Terminal panel; in vim Insert `Ctrl+H` deletes) |
| `Cmd+1` to `Cmd+9`, `Ctrl+PgDn`, `Ctrl+PgUp` | Switch Tab |

### Code

| Key | Action |
|---|---|
| `F12`, vim `gd` | Go to Definition |
| `Cmd+F12` / `Ctrl+F12`, vim `gi` | Go to Implementation; vim `gy` Go to Type Definition |
| `Shift+F12`, vim `gr` | Find All References |
| `Shift+Alt+H`, vim `Space I` | Call Hierarchy: `l`/`→` expand, `h`/`←` collapse, `Tab` incoming or outgoing, `Enter`/`o` jump |
| `F9`, vim `K` | Hover |
| `F2`, vim `Space r` | Rename Symbol |
| `F8`, vim `Space x` | Problems |
| `Cmd+.`, `Alt+Enter`, vim `Space a` | Refactor / Quick Fix |
| `Shift+Alt+F`, vim `Space =` | Format Document (the language's formatter when installed, else the language server's) |
| typing, or `Ctrl+Space` | Completion: `↑ ↓` choose, `Enter` or `Tab` accept |
| `Tab`, `Alt+→` / `Ctrl+→` while a dim AI suggestion shows | Take it, or its next word (`ai_completion` in config.toml) |
| typing `(` or `,`, `Shift+Ctrl+Space` | Parameter hints for the call the cursor is in |
| `Ctrl+Alt+Q`, vim `Space m` | Doc comments: reading mode / editing mode |
| `Ctrl+Alt+V`, vim `Space v` | Markdown: Open Preview to the Side (diagrams, tables, OpenAPI and local images); also an SVG's picture |
| `Alt+Cmd+[` / `Alt+Cmd+]` (`Ctrl+Shift+[` / `Ctrl+Shift+]`), vim `za zc zo zM zR`, or a click on `▾` / `▸` at the left of the gutter | Fold / Unfold; Fold All and Unfold All in All Commands |

### Run and debug

| Key | Action |
|---|---|
| `F7`, vim `Space t` | Run the test at the cursor (cargo, go, pytest, jest, vitest, Playwright, `bun test` in Bun projects), or the Makefile target; `Shift+F7` (`Space T`) the file's tests, `Ctrl+F7` (`Space !`) rerun |
| `F5`, vim `Space D` | Debug the test at the cursor or the program; `F5` again continues |
| `Ctrl+F8`, or a click on a line number | Set or clear a breakpoint |
| `F10` / `F11` / `Shift+F11`, `Shift+F5` | Step over / into / out, stop |

### Find and replace

| Key | Action |
|---|---|
| `Alt+Cmd+F` / `Ctrl+Alt+F`, vim `Space R` | Replace: type what to find, Enter, the replacement; Enter replaces one, `Alt+Enter` all |
| `Shift+Cmd+F` / `Ctrl+Shift+F`, vim `Space F` | Find in Project: matches grouped under each file (name, folder, count), with line numbers; Enter opens one |
| `Shift+Cmd+H` / `Ctrl+Shift+H`, vim `Space H` | Replace in Project: search, Enter, type the replacement; Enter shows the count, Enter again replaces |

### Git

| Key | Action |
|---|---|
| `Ctrl+Shift+G` / `Cmd+Shift+G`, vim `Space G` | Source Control: Enter diff, `s` stage or unstage, `a` stage all, `c` commit, `d` discard (asks, keeps a copy in the Trash), `p` pull, `P` push. Files show as a tree of folders: `h`/`l` or Enter close and open a folder, `s` on a folder stages or unstages all of it. "Source Control: View as Tree or List" switches to a flat list |
| `s`, `d`, Enter in a diff tab | Stage (or unstage) the hunk under the cursor; discard it (asks first, keeps a copy in the Trash); Enter opens the file at that line |
| `t` in a diff, "View: Diff Side by Side or One Column" | Every diff (Source Control, a commit, Compare with Branch, Review Agent Work, a pull request) shows added lines on green, changed lines on blue with the changed words brighter, and deleted lines on gray, in their syntax colors, with no git symbols; each file starts with its path and what happened to it. Side by side (Before left, Now right) when the window is 160 columns or wider, one column otherwise; `t` switches |
| `F7` / `Shift+F7`, vim `]c` `[c` in a diff | Next or previous change |
| Enter on "7 unchanged lines" in a diff | Shows those lines in place (not in Review Agent Work, which shows the changes only) |
| vim `Space N` (on a line or a Visual selection), "Agent: Annotate Lines" | An annotation for the agent working in this checkout, on the line or the selected lines. It is shown after its first line (`◆ #3 ...`, with `┊` on the rest), saved as a review comment on the checked-out branch, so the agent reads it with `codeos review comments` or the `review_comments` MCP tool and answers with `review done`. The reply shows in its place (`✓ #3 ... → reply`) as soon as the agent writes it. It follows its lines when they move. "Agent: Remove Annotations on Line" takes them away |
| vim `Space A`, "Git: Review Agent Work" | Review what an agent changed in another worktree or an unmerged branch, as one diff since it split off (uncommitted and new files too): `a` accepts the hunk into your files, `x` rejects it, `c` comments on it for the agent, `A` / `X` the whole file, `]c` `[c` move, `r` reads it again. Nothing is staged or committed, and the agent's worktree is never touched |
| `Alt+1` `Alt+2` `Alt+3` `Alt+0` (vim `g1` `g2` `g3` `g0`) in a merge conflict | Keep yours, theirs, both, or the base (zdiff3); `Alt+Enter` (vim `g Enter`) keeps the part the cursor is in |
| `F7` / `Shift+F7`, vim `]x` `[x` in a file with conflicts | Next or previous conflict |
| `Ctrl+Alt+B` / `Cmd+Alt+B`, vim `gb` | Toggle Blame: the cursor line's author, age and commit. On from the start; `blame = false` in config.toml (or Settings) starts with it off |
| vim `Space L`, "Git: File History", "Git: Log" | The file's commits (following renames), or the repository's, in a picker whose preview is the selected commit's diff; Enter opens the whole commit in a tab: its message, the files it changed (Enter on one jumps to its diff) and every diff (Enter on a line opens the file there) |
| vim `Space V`, "Git: Branches..." | Branches, local then remote, the current one marked, with their last commit's age and a preview of their log: Enter switches (refused, naming the files, when uncommitted changes would be overwritten; nothing is stashed or discarded for you), `Ctrl+N` makes a branch of the typed name, `Ctrl+D` (or `dd` in Normal mode) deletes one after asking. Open files reload after a switch |
| "Git: Worktrees..." | The repository's worktrees: branch, uncommitted changes, commits ahead of main, with a preview of its folder and both. Enter opens one in place of the folder open now (CodeOS starts again there with the tabs it had; refused with unsaved edits), `Ctrl+N` makes one of the typed branch beside the project (`shop-fix-tax`), `Ctrl+R` reviews its work here (Review Agent Work), `Ctrl+D` (or `dd`) deletes its folder after asking and keeps the branch. The main one, the open one, a locked one, and one with uncommitted changes or commits on no branch are never deleted. In Branches, `Ctrl+T` makes a worktree of the selected branch, and Enter on a branch another worktree holds shows that worktree |
| "Git: Stash Changes...", "Git: Stash List..." | Stash every change (new files too) with a message; the list previews each stash's diff: Enter applies, `p` pops, `dd` drops after asking |
| vim `Space J`, "Git: Open lazygit" | lazygit in a large floating window over the editor, in the project's top folder; it takes every key, and when it quits the git state is read again and changed files reload. Needs `brew install lazygit` |
| "Git: Pull Requests...", "Git: Check Out Pull Request..." | The repository's open pull requests through `gh` (number, title, author, review state); one opens in a tab with its description, checks, reviews and diff, review comments under their lines: `c` comments on the line under the cursor (kept until you send the review), `S` submits a review (comment, approve or request changes) with a summary, `r` reads it again. Checking one out uses `gh pr checkout`, refused like a branch switch when changes would be overwritten |
| "Git: Compare with Branch..." | The working tree (new files too) against a branch: the changed files, then their diffs; `r` reads it again |

### Windows, files and settings

| Key | Action |
|---|---|
| `Ctrl+\`, vim `Space \` | Split Editor; `F6` / `Shift+F6` (vim `Space l` / `Space h`) move between splits; `Ctrl+H` / `Ctrl+L` move left / right across Explorer, split, split |
| vim `Space \ h l c`, `gw w o m` (or `Ctrl+W` then `h l w v s q c o`) | Windows: split, move, close the split (or the editor); next window, close the other splits, maximize |
| vim `:vs file` (`:sp file`) | Split the editor and open the file in the new split (path from the project folder) |
| ``Ctrl+` `` / `Cmd+J`, vim `Space j` | Terminal panel: open and focus, or hide (the shell keeps running) |
| `Esc` in the Terminal panel | Back to the editor, the panel stays open (at the shell's prompt; while a program such as vim or fzf runs, Esc is its key) |
| ``Ctrl+Shift+` `` | New terminal in a new tab of the panel (also click `+`); `Ctrl+PgDn`/`Ctrl+PgUp` or a click switches; `exit` or Terminal: Kill closes one |
| `Ctrl+R`, vim `Space O` | Open Recent: files opened lately, from any project |
| Explorer `a` / `r` / `d` | New file (end with `/` for a folder), Rename / Move (updates Rust `mod` lines and TS/JS imports), Move to Trash (press `d` twice) |
| Drag the Explorer's right border | Resize the Explorer (also "View: Widen Explorer" / "View: Narrow Explorer" in All Commands, `explorer.widen` / `explorer.narrow` for keybindings.toml); the width is remembered |
| `Alt+Z`, vim `Space z` | Toggle word wrap |
| vim `Space C`, "Preferences: Color Theme" | Color Theme: moving through the list shows each theme, Enter keeps it, Esc goes back |
| `Cmd+,` / `Ctrl+,`, vim `Space ,` | Settings: theme, keys, format on save, word wrap, inlay hints, sticky scroll, test lenses, icons; Enter changes one and saves it to config.toml |

## 🧠 Language servers

CodeOS knows a server for each language and starts the one on your PATH.

```
$ codeos lsp status
$ codeos lsp install python typescript html
```

Use another server for a language in `config.toml`, or add one CodeOS does not ship by
listing the files it serves (extensions or file names):

```toml
[lsp.java]
command = ["my-java-server", "--stdio"]

[lsp.elixir]
command = ["elixir-ls"]
files = ["ex", "exs"]
install = "brew install elixir-ls"   # optional: what `codeos lsp install elixir` runs
```

An added server works in the editor and in the agent commands like a built-in one
(diagnostics, definition, hover, references, rename). Syntax colors are only for the
languages CodeOS ships a grammar for.

## 🎨 Themes

Bundled: `dark` and `light` (they follow the terminal's own colors), `one-dark`,
`gruvbox-dark`, `gruvbox-light`, and JetBrains' `jetbrains-dark`, `jetbrains-light` and
`darcula`; `auto` (the default) picks dark or light from the
terminal's background. Pick one with `Space C`.

Your own theme is a file in `~/.config/codeos/themes/<name>.toml` that starts from a bundled
theme and changes what you set. It appears in Color Theme as soon as you open it.

```
$ codeos theme new ocean --from one-dark   # a file with every key filled in, to edit
$ codeos theme check ocean                 # mistakes, and colors hard to read
$ codeos theme list
```

```toml
base = "one-dark"
accent = "#00d7ff"

[syntax]
keyword = "#c678dd"
comment = "#7f848e"
```

An agent can make one for you: the `codeos-theme-creator` skill teaches it the format.

## 🔧 Settings

Settings live in `~/.config/codeos` (or `$XDG_CONFIG_HOME/codeos`).

Installing (and `codeos update`) writes `config.toml` with every setting commented out at its
default, each with a line on what it does: uncomment the ones you want to change. A config.toml
from an older CodeOS, missing some setting, is brought up to that file on install, update and
start, with your settings kept (the old one is kept as `config.toml.bak`); one already current is
never touched. `codeos config default` prints the file as shipped.
Preferences: Settings changes a setting while running and writes its line for you. Some examples:

`config.toml`:

```toml
icons = "none"   # when your terminal font has no Nerd Font glyphs
mode = "default"   # VS Code style keys; "vim" (the default) is vim keys with Space for commands
format_on_save = true   # Save formats first (the language's formatter, else the language server)
theme = "one-dark"   # a bundled theme or a theme file's name; "auto" (the default) follows the terminal
transparent = true   # bundled themes leave the background to a transparent terminal
ui = "rich"          # panels without borders on a tinted background; "simple" (the default) is bordered cards
wrap = true          # long lines wrap
inlay_hints = false  # no inlay hints
sticky_scroll = false   # no scope headers pinned at the top of the editor (on by default)
breadcrumbs = false   # no path and symbol bar over the text (on by default)
pictures = false      # diagrams as text and no images, also where the terminal can show them (on by default)
relative_numbers = true   # line numbers count from the cursor's line
inline_diagnostics = false   # no diagnostic messages at the end of lines
highlight_references = false   # no highlight of the other uses of the symbol under the cursor
semantic_highlighting = false   # no language server colors over the syntax colors (on by default)
test_lens = false    # no Run / Debug lenses after test headers
rainbow_brackets = true   # brackets colored by depth (off by default)
color_swatches = false    # no color values on their own color (on by default)
persistent_undo = false   # no undo history kept after a file is closed
spell = "comments"   # spell check comments and strings too ("markdown", the default: Markdown and commit messages; "off")
```

`keybindings.toml` changes keys. Action ids are listed in [src/keymap.rs](src/keymap.rs).

```toml
[bindings]
"cmd+k" = "file.save"
"ctrl+e" = "explorer.focus"
"cmd+d" = "none"          # unbind a key
```

### init.lua

Put Lua in `~/.config/codeos/init.lua`:

```lua
codeos.keymap("n", "<leader>tt", "view.toggleTerminal", { desc = "Terminal" })
codeos.keymap("n", "gh", function() codeos.notify(codeos.buf.path() or "no file") end)
codeos.keymap("i", "<C-d>", function() codeos.insert(os.date("%Y-%m-%d")) end)
codeos.command("Make", function(args) codeos.run("make " .. args) end)
codeos.on("save", function(path) codeos.notify("saved " .. path) end)
codeos.opt.relative_numbers = true
```

- `codeos.keymap(mode, keys, target, {desc=})`: mode `"n"`, `"i"`, `"v"` or `""` (default
  keys); keys in vim notation (leader is Space); target an action id, a `":command"`, or a
  function.
- `codeos.command(Name, fn)`: `:Name args` calls `fn(args)`.
- `codeos.on("save" | "open" | "start", fn)`.
- `codeos.run(cmd)` shows its output in Test Results; `codeos.insert`, `codeos.notify`,
  `codeos.action(id)`.
- `codeos.buf.path()`, `.text()`, `.line(n)`, `.cursor()`; `codeos.opt.theme`, `.wrap`,
  `.relative_numbers`, `.format_on_save`, `.transparent`, `.inlay_hints`.

`:source` reloads init.lua and `:lua <code>` runs a line. `codeos config check` reports
errors with their line, for CI.

## 🔗 See also

[ChartOS](https://github.com/feryadialoi/chartos): dashboards in the terminal from Grafana,
Claude Code usage or JSON written by any program, drawn as kitty pixel charts or 24-bit text.
Run it in a pane beside CodeOS to watch a service's latency while you work on it.

## 📐 Design

See [DESIGN.md](DESIGN.md) for the principles, naming and the plan.

## 📄 License

MIT
