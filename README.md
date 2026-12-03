# CodeOS

A code editor for the terminal, written in Rust, and built to work alongside AI coding
agents.

- **Vim first, but approachable.** It starts in vim mode, with `Space` and a letter for
  every command, so no terminal can steal a key. With `mode = "default"` it works like VS
  Code and IntelliJ instead (`⌘P`, `⌘⇧P`, typing types).
- **An IDE, not just an editor.** Language servers, a debugger, a test runner, git with
  hunk staging and merge conflicts, a terminal panel, all in one binary that runs over SSH.
- **Made for agents too.** Agents get the language server and the debugger as commands and
  MCP tools, and you review their work hunk by hunk with **Review Agent Work** (`Space A`).

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/feryadialoi/codeos/main/install.sh | sh
```

This installs a prebuilt binary to `~/.local/bin/codeos` (macOS and Linux, checked against
its SHA-256 sum). For the agents it finds, it also installs CodeOS's agent skills (as a
plugin in Claude Code, in `~/.agents/skills` for Codex, agy, opencode and pi) and registers
its MCP server.

`codeos update` installs the latest release the same way when it is newer than yours
(`--check` only says whether there is one).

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

## First steps

```sh
codeos              # the current folder as the project
codeos ~/work/api   # another folder
codeos src/main.rs  # open a file
```

| Key | Does |
|---|---|
| `Space p` | Go to File |
| `Space Space` | Command Palette: every command, with its key |
| `i` then `Esc` | Type, then back to Normal mode |
| `Space w`, `Space q` | Save, Close Editor (`:wq` and friends work too) |
| `?` | Every key, the ones for where you are first |

Language servers install with `codeos lsp install <language>`; `codeos lsp status` shows
which are there.

## Features

**Editing:** multi-cursor (`⌘D`, add cursor above and below), syntax-aware Expand
Selection, Move, Duplicate and Delete Line, Toggle Comment, auto-indent, folding, word wrap,
snippets with tabstops (`Tab` / `⇧Tab`, from the language server or your own TOML files),
system clipboard (OSC 52 over SSH), and full vim: operators and text objects, Visual Block,
registers, macros, marks, surround, `.` repeat, and ex commands (`:s`, `:g`, `:norm`,
`:sort`, ranges).

**Navigation:** Go to File (fuzzy, respects `.gitignore`), Go to Symbol, Go to Open
Editor, Open Recent, Find in File, Find and Replace in Project, a jump list across files,
pickers with a preview and their own Normal mode.

**Code intelligence:** syntax highlighting with tree-sitter (Rust, Go, Python, JavaScript,
TypeScript, TSX, JSON, YAML, TOML, Shell, Bend), and language servers for Rust, Go, Python,
JavaScript/TypeScript, HTML, Java, Swift and Bend: completion, diagnostics inline and in
Problems, Go to Definition, Implementation and Type Definition, Find References, Call
Hierarchy (callers and callees as a tree you expand), Hover, parameter hints, inlay hints,
highlight of the symbol under the cursor, Rename Symbol, Quick Fix, Format Document. Sticky
scroll pins the headers of the scopes (impl, function, class) you are inside at the top of the
editor. Each test shows a dim `▶ Run  ⏵ Debug` after its header, to click, and its last result.

**Markdown:** headings, bold and italic, link text and URLs, `code`, and code blocks in their
own language's colors (```rust, ```go, ```sh ...); links and headings work through marksman.
`Space m` (`⌃⌥Q`) reads it rendered: headings without `#`, bullets and task boxes, links as
their text without the URL, quotes, rules and aligned tables. Each line stays one line and
the cursor's line shows raw, so editing works as usual.

**CSV and TSV:** each column in its own color, and `Space m` (`⌃⌥Q`) shows the file as a
table: columns aligned, numbers to the right, the header row pinned, the cursor's row and
cell marked. Moving works as in the text; `i` or any edit shows the text again.

**Makefiles:** syntax colors, targets in Go to Symbol, and `▶ Run` on each target, which runs
`make <target>` in the Test Results panel (`Space t` on a target does the same).

**Run and debug:** run the test at the cursor or the file's tests (cargo, go, pytest, jest,
vitest, bun), and debug them with breakpoints, stepping, the call stack and variables
(lldb-dap for Rust, C, C++ and Swift; dlv for Go; debugpy for Python).

**Git:** change markers in the gutter, hunk preview, stage and reset, a Source Control view
(diff, stage, commit, discard, pull, push), blame, merge conflict resolution (zdiff3), and
Review Agent Work.

**Everywhere else:** a terminal panel with tabs, Split Editor, file icons (Nerd Fonts),
color themes with a live preview, remappable keys, and Lua config in `init.lua`.

## For AI agents

Agents get what the compiler and the debugger know instead of what grep finds, and you keep
the final say over what lands in your checkout.

| For | What | How |
|---|---|---|
| Agent | Definitions, references, hover, symbols, diagnostics | `codeos def`, `refs`, `hover`, `symbols`, `diagnostics` |
| Agent | Who calls a function, or what it calls, as a tree | `codeos calls <file>:<line>:<col> [--outgoing] [--depth N]` |
| Agent | Before changing a function: its callers, tests that reach it, files that use it | `codeos impact <file>:<line>:<col> [--depth N]` |
| Agent | Rename a symbol in every file | `codeos rename <file>:<line>:<col> <new_name>` |
| Both | Move or rename a file, updating `mod` lines and imports | Explorer `r`, `codeos mv <from> <to>` |
| Agent | Run the test at a line; get pass or fail and each failure's `path:line` | `codeos test <file>:<line>` |
| Agent | The stack and variables at a line, or where a test panics | `codeos debug --break <file>:<line> --run <test>:<line>` |
| Agent | All of the above as tools | `codeos mcp` (registered by `codeos mcp install`) |
| You | Accept or reject an agent's changes hunk by hunk | `Space A`: Review Agent Work |
| Both | You comment on a hunk (`c`); the agent reads it, fixes it, and replies | `codeos review comments`, `codeos review done <id> "reply"` |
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

## Keys

`⌘` keys need a terminal that passes them on through the kitty keyboard protocol (kitty,
Ghostty, WezTerm). Every `⌘` key also works with `Ctrl` (`Ctrl+P`, `Ctrl+S`, ...), and the
Command Palette shows the keys that work in your terminal. Rex and iTerm2 keep `⌘` for
themselves, which is why vim mode puts every command on `Space`.

### Vim mode

Vim mode is the default. Turn it off with `mode = "default"` in `config.toml`, Keys in
Settings, or **Vim Mode: Toggle** in the Command Palette. Insert mode is the ordinary
editor, so `⌘C`, `⌘V` and `⌘D` keep working there.

| Key | Action |
|---|---|
| `Space p`, `Space Space`, `Space o`, `Space ,` | Go to File, Command Palette, Go to Symbol, Go to Open Editor |
| `Space /`, `Space e`, `Space b`, `Space w`, `Space q` | Toggle comment (the line, or the selected lines), Focus Explorer, Show/Hide Explorer, Save, Close Editor; Find in File is `Space f` or `/`, Find in Project `Space F` |
| `i a I A o O`, `v V ⌃v`, `Esc` | Type, select (characters, lines, a block), back to Normal |
| `⌃v` then `d c y I A ~ > <` | Visual Block: act on the same columns of every line; `I`, `A`, `c` type on all of them |
| `h j k l w b e ge 0 ^ $ g_ _ - \| gg G H M L { } % f t ; ,` | Moves, with counts (`3j`) |
| `⌃d ⌃u ⌃f ⌃e ⌃y`, `zz zt zb` | Scroll (`⌃b` stays Show/Hide Explorer) |
| `⌃o ⌃i` (or Tab), ``` `` ``` | Back and forward through jumps (G, %, n, marks, H M L ...), across files |
| `d c y > < gc` + move or `iw i" i( ap it at ...` | Operators (`dd`, `ciw`, `3>>`, `gcc`, `dit`) |
| `ys{move}{c}`, `yss{c}`, `cs{old}{new}`, `ds{c}`, Visual `S{c}` | Surround with `( [ { < " '` or `` ` `` (`b r B a`); an opening bracket adds spaces; `t` works in `cs` and `ds` for tags |
| `x D C s S r R J gJ ~ p P gp gP u ⌃R .` | Edits (R types over), paste (`gp` leaves the cursor after it), undo, repeat (Visual changes too, on a same-size region) |
| `g~ gu gU` + move (`gUiw`, `guu`), `⌃a ⌃x` | Change case; add to or take from the number at the cursor |
| `"a` before `y d c p` (`"ayy`, `"ap`, `"A` appends) | Named registers; without one, the system clipboard |
| `gv`, `ZZ`, `ZQ`, `&` | Reselect, write and close, close without saving, repeat the last `:s` |
| `qa` … `q`, `@a`, `@@`, `3@a` | Record a macro into a register, play it (with a count) |
| `ma`, `'a`, `` `a `` | Set a mark; jump to its line or its exact spot |
| `/ n N * #`, `:` | Find, the `:` prompt (Up and Down walk its history; Visual `:` starts with `:'<,'>`) |
| `]d [d`, `]e [e`, `gl` | Next / previous diagnostic or error (wraps, takes a count); the line's diagnostics in a popup |
| `]c [c`, `Space i`, `Space S`, `Space U` | Next / previous git change; preview, stage, or reset the hunk (reset is undoable and not saved) |
| `⌃j ⌃k` (`⌃n ⌃p`) in a picker, then `Esc` | Move while typing; `Esc` gives the picker a Normal mode: `j k gg G`, `Enter` opens, `i` types, `Esc` or `q` closes |

`Space` works the same on the welcome screen and in the Explorer (`Enter` opens a file
there).

### Ex commands

| Command | Action |
|---|---|
| `:q` `:q!` `:w` `:wq` `:x` `:wa` `:qa` `:qa!` | Close (quits on the last tab), write, or both, as in vim; `:` with a number goes to that line |
| `:s/old/new/`, `:%s/old/new/gi`, `:3,$s#a#b#g` | Substitute with vim's pattern syntax (`\(` `\|` `\<`, `&`, `\1`); one undo step |
| `:d :m :t :y :j :> :< :norm :sort :e` | Line commands on a range (`N . $ % 'a '<,'> /pat/ +N`), e.g. `:'<,'>m0`, `:%norm A;`, `:sort u` |
| `:g/pat/cmd`, `:v/pat/cmd` | Run a command on the lines that match (or don't), e.g. `:g/TODO/d`; one undo step |
| `:source`, `:lua <code>` | Reload init.lua, run a line of Lua |

### Default keys

| Key | Action |
|---|---|
| `⌘P` | Go to File |
| `⌘⇧P` or `F1` | Command Palette |
| `⌘F`, `⌘G`, `⌘⇧G` | Find in File, Find Next, Find Previous |
| `⌃G` | Go to Line |
| `⌘S`, `⌘⇧S` | Save, Save As |
| `⌘N`, `⌘W` (`⌃W` in Rex), `⌘Q` | New File, Close Editor, Quit. The `×` on a tab closes it too |
| `⌘C`, `⌘X`, `⌘V` | Copy, Cut, Paste; with nothing selected they take the whole line |
| `⌘Z`, `⌘⇧Z` | Undo, Redo |
| `⌥⇧↑`, `⌥⇧↓` | Move Line Up, Down |
| `⌘⇧D`, `⌘⇧K` | Duplicate Line, Delete Line |
| `⌘/` | Toggle Comment |
| `⌘D` | Select the word, then add a cursor at the next match |
| `⌘⌥↑`, `⌘⌥↓` (`⌃⌥↑`, `⌃⌥↓`) | Add Cursor Above, Below |
| `⌥↑`, `⌥↓` | Expand, Shrink Selection by syntax |
| `⌘⇧O`, or `@` in Go to File | Go to Symbol in File |
| `⌘B`, `⌘⇧E` | Toggle Explorer, Focus Explorer |
| `⌘1` to `⌘9`, `⌃PgDn`, `⌃PgUp` | Switch Tab |

### Code

| Key | Action |
|---|---|
| `F12`, vim `gd` | Go to Definition |
| `⌘F12` / `⌃F12`, vim `gi` | Go to Implementation; vim `gy` Go to Type Definition |
| `⇧F12`, vim `gr` | Find All References |
| `⇧⌥H`, vim `Space I` | Call Hierarchy: `l`/`→` expand, `h`/`←` collapse, `Tab` incoming or outgoing, `Enter`/`o` jump |
| `F9`, vim `K` | Hover |
| `F2`, vim `Space r` | Rename Symbol |
| `F8`, vim `Space x` | Problems |
| `⌘.`, `⌥Enter`, vim `Space a` | Refactor / Quick Fix |
| `⇧⌥F`, vim `Space =` | Format Document (the language server's formatter) |
| typing, or `⌃Space` | Completion: `↑ ↓` choose, `Enter` or `Tab` accept |
| typing `(` or `,`, `⇧⌃Space` | Parameter hints for the call the cursor is in |
| `⌃⌥Q`, vim `Space m` | Doc comments: reading mode / editing mode |
| `⌥⌘[` / `⌥⌘]` (`⌃⇧[` / `⌃⇧]`), vim `za zc zo zM zR` | Fold / Unfold; Fold All and Unfold All in the Command Palette |

### Run and debug

| Key | Action |
|---|---|
| `F7`, vim `Space t` | Run the test at the cursor (cargo, go, pytest, jest, vitest, `bun test` in Bun projects), or the Makefile target; `⇧F7` (`Space T`) the file's tests, `⌃F7` rerun |
| `F5`, vim `Space D` | Debug the test at the cursor or the program; `F5` again continues |
| `⌃F8`, or a click on a line number | Set or clear a breakpoint |
| `F10` / `F11` / `⇧F11`, `⇧F5` | Step over / into / out, stop |

### Find and replace

| Key | Action |
|---|---|
| `⌥⌘F` / `⌃⌥F`, vim `Space R` | Replace: type what to find, Enter, the replacement; Enter replaces one, `⌥Enter` all |
| `⇧⌘F` / `⌃⇧F`, vim `Space F` | Find in Project: matches grouped under each file (name, folder, count), with line numbers; Enter opens one |
| `⇧⌘H` / `⌃⇧H`, vim `Space H` | Replace in Project: search, Enter, type the replacement; Enter shows the count, Enter again replaces |

### Git

| Key | Action |
|---|---|
| `⌃⇧G` / `⌘⇧G`, vim `Space G` | Source Control: ⏎ diff, `s` stage or unstage, `a` stage all, `c` commit, `d` discard (asks, keeps a copy in the Trash), `p` pull, `P` push |
| `s`, `d` in a diff tab | Stage (or unstage) the hunk under the cursor; discard it (asks first, keeps a copy in the Trash) |
| vim `Space A`, "Git: Review Agent Work" | Review what an agent changed in another worktree or an unmerged branch, as one diff since it split off (uncommitted and new files too): `a` accepts the hunk into your files, `x` rejects it, `c` comments on it for the agent, `A` / `X` the whole file, `]c` `[c` move, `r` reads it again. Nothing is staged or committed, and the agent's worktree is never touched |
| `⌥1` `⌥2` `⌥3` `⌥0` in a merge conflict | Keep yours, theirs, both, or the base (zdiff3); `⌥⏎` keeps the part the cursor is in |
| `F7` / `⇧F7`, vim `]x` `[x` in a file with conflicts | Next or previous conflict |
| `⌃⌥B` / `⌘⌥B`, vim `gb` | Toggle Blame: the cursor line's author, age and commit |

### Windows, files and settings

| Key | Action |
|---|---|
| `⌃\`, vim `Space \` | Split Editor; `F6` / `⇧F6` (vim `Space l` / `Space h`) move between splits |
| `⌃`` / `⌘J`, vim `Space j` | Terminal panel: open and focus, or hide (the shell keeps running) |
| `⌃⇧`` | New terminal in a new tab of the panel (also click `+`); `⌃PgDn`/`⌃PgUp` or a click switches; `exit` or Terminal: Kill closes one |
| `⌃R`, vim `Space O` | Open Recent: files opened lately, from any project |
| Explorer `a` / `r` / `d` | New file (end with `/` for a folder), Rename / Move (updates Rust `mod` lines and TS/JS imports), Move to Trash (press `d` twice) |
| Drag the Explorer's right border | Resize the Explorer (also "View: Widen Explorer" / "View: Narrow Explorer" in the palette, `explorer.widen` / `explorer.narrow` for keybindings.toml); the width is remembered |
| `⌥Z`, vim `Space z` | Toggle word wrap |
| vim `Space C`, "Preferences: Color Theme" | Color Theme: moving through the list shows each theme, Enter keeps it, Esc goes back |
| `⌘,` / `⌃,` | Settings: theme, keys, format on save, word wrap, inlay hints, sticky scroll, test lenses, icons; Enter changes one and saves it to config.toml |

## Language servers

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

## Themes

Bundled: `dark` and `light` (they follow the terminal's own colors), `one-dark`,
`gruvbox-dark` and `gruvbox-light`; `auto` (the default) picks dark or light from the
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

## Settings

Settings live in `~/.config/codeos` (or `$XDG_CONFIG_HOME/codeos`).

`config.toml`:

```toml
icons = "none"   # when your terminal font has no Nerd Font glyphs
mode = "default"   # VS Code style keys; "vim" (the default) is vim keys with Space for commands
format_on_save = true   # Save formats with the language server first
theme = "one-dark"   # a bundled theme or a theme file's name; "auto" (the default) follows the terminal
transparent = true   # bundled themes leave the background to a transparent terminal
wrap = true          # long lines wrap
inlay_hints = false  # no inlay hints
sticky_scroll = false   # no scope headers pinned at the top of the editor (on by default)
relative_numbers = true   # line numbers count from the cursor's line
inline_diagnostics = false   # no diagnostic messages at the end of lines
highlight_references = false   # no highlight of the other uses of the symbol under the cursor
semantic_highlighting = false   # no language server colors over the syntax colors (on by default)
test_lens = false    # no Run / Debug lenses after test headers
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

## Design

See [DESIGN.md](DESIGN.md) for the principles, naming and the plan.

## License

MIT
