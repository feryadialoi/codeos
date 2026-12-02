# CodeOS

A code editor for the terminal, written in Rust.

CodeOS starts in vim mode: Normal mode first, `i` to type, `Esc` back, and `Space` then a
letter for every command. With `mode = "default"` in `config.toml` it works the way VS Code
and IntelliJ do instead: typing types, `⌘C` copies, `⌘P` finds a file, `⌘⇧P` finds any
command. It runs in any terminal and over SSH.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/feryadialoi/codeos/main/install.sh | sh
```

This installs a prebuilt binary to `~/.local/bin/codeos`. Add `--build` (`sh -s -- --build`)
to build from source with cargo.

## Use

```sh
codeos              # the current folder as the project
codeos ~/work/api   # another folder
codeos src/main.rs  # open a file
```

## Features

- Explorer, Tabs, Status Bar with git branch, line and column
- Syntax highlighting with tree-sitter: Rust, Go, Python, JavaScript, TypeScript, TSX, JSON, YAML, TOML, Shell, Bend
- File icons from Nerd Fonts, colored per language
- Go to File (fuzzy, respects `.gitignore`), Go to Symbol, Command Palette, Go to Line,
  Find in File
- Multi-cursor editing and syntax-aware Expand Selection
- Copy, Cut and Paste on the system clipboard (OSC 52 over SSH); with nothing selected they
  take the whole line
- Undo and Redo, Move Line, Duplicate Line, Delete Line, Toggle Comment, Indent and Outdent
- Auto-indent on Enter, indent guides, mouse clicks, drag to select and wheel scrolling
- Every key can be remapped, and `init.lua` adds key mappings, commands and hooks in Lua
- Language servers for Rust, Go, Python, JavaScript/TypeScript, HTML, Java, Swift and Bend:
  Completion, Problems, Go to Definition, Find References, Hover, Rename Symbol and
  Refactor / Quick Fix
- `codeos rename`, `refs`, `def`, `hover`, `symbols` and `diagnostics` ask the language server from the command line, for scripts and AI agents

## Keys

| Key | Action |
|---|---|
| `⌘P` | Go to File |
| `⌘⇧P` or `F1` | Command Palette |
| `⌘F`, `⌘G`, `⌘⇧G` | Find in File, Find Next, Find Previous |
| `⌃G` | Go to Line |
| `⌘S`, `⌘⇧S` | Save, Save As |
| `⌘N`, `⌘W` (`⌃W` in Rex), `⌘Q` | New File, Close Editor, Quit. The `×` on a tab closes it too |
| `⌘C`, `⌘X`, `⌘V` | Copy, Cut, Paste |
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

Press `?` (or `F10` while typing) for every key, with the ones for where you are listed first.

### Vim mode

Vim mode is the default. Rex and iTerm2 keep `⌘` keys for themselves, so `⌘P` never reaches
CodeOS there; vim mode gives every command a key that no terminal takes: `Space` then a
letter in Normal mode. Turn it off with `mode = "default"` in `config.toml`, Keys in
Settings (`⌃,`), or **Vim Mode: Toggle** in the Command Palette.

| Key | Action |
|---|---|
| `Space p`, `Space Space`, `Space o`, `Space ,` | Go to File, Command Palette, Go to Symbol, Go to Open Editor |
| `Space /`, `Space e`, `Space b`, `Space w`, `Space q` | Toggle comment (the line, or the selected lines), Focus Explorer, Show/Hide Explorer, Save, Close Editor; Find is `/` |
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

`Space` works the same on the welcome screen and in the Explorer (`Enter` opens a file there).

Insert mode is the ordinary editor, so `⌘C`, `⌘V` and `⌘D` keep working there.

`⌘` keys need a terminal that sends them to programs through the kitty keyboard protocol
(kitty, Ghostty, WezTerm). Every `⌘` key also works with `Ctrl` (`Ctrl+P`, `Ctrl+S`, ...),
and the Command Palette shows the keys that work in your terminal.

## For AI agents

CodeOS gives coding agents (Claude Code, Codex, agy, opencode, pi) language server answers on
the command line (`codeos refs`, `def`, `hover`, `symbols`, `diagnostics`, `rename`), and
gives you **Review Agent Work** (`Space A`) to accept or reject their worktrees' changes hunk
by hunk. Two agent skills teach agents both; `install.sh` installs them, or run
`codeos skill install`. The full guide is [docs/agents.md](docs/agents.md).

## Language servers

CodeOS knows a server for each language and starts the one on your PATH.

```
$ codeos lsp status
$ codeos lsp install python typescript html
```

| Key | Action |
|---|---|
| `F12`, vim `gd` | Go to Definition |
| `⇧F12`, vim `gr` | Find All References |
| `F9`, vim `K` | Hover |
| `F2`, vim `Space r` | Rename Symbol |
| `F8`, vim `Space x` | Problems |
| `⌘.`, `⌥Enter`, vim `Space a` | Refactor / Quick Fix |
| `⌃\`, vim `Space \` | Split Editor; `F6` / `⇧F6` (vim `Space l` / `Space h`) move between splits |
| `F7`, vim `Space t` | Run Test at cursor (cargo, go, pytest, jest, vitest, `bun test` in Bun projects); `⇧F7` (`Space T`) the file's tests, `⌃F7` rerun |
| `⌃⌥Q`, vim `Space m` | Doc comments: reading mode / editing mode |
| `F5`, vim `Space D` | Debug the test at the cursor or the program; `⌃F8` or a line number click sets a breakpoint, `F10` / `F11` / `⇧F11` step, `⇧F5` stop |
| `⌥⌘F` / `⌃⌥F`, vim `Space R` | Replace: type what to find, Enter, the replacement; Enter replaces one, `⌥Enter` all |
| `⇧⌘F` / `⌃⇧F`, vim `Space F` | Find in Project: matches grouped under each file (name, folder, count), with line numbers; Enter opens one |
| `⇧⌘H` / `⌃⇧H`, vim `Space H` | Replace in Project: search, Enter, type the replacement; Enter shows the count, Enter again replaces |
| `⌘,` / `⌃,` | Settings: theme, keys, format on save, word wrap, inlay hints, icons; Enter changes one and saves it to config.toml |
| vim `:q` `:q!` `:w` `:wq` `:x` `:wa` `:qa` `:qa!` | Close (quits on the last tab), write, or both, as in vim; `:` with a number still goes to that line |
| vim `:s/old/new/`, `:%s/old/new/gi`, `:3,$s#a#b#g` | Substitute with vim's pattern syntax (`\(` `\|` `\<`, `&`, `\1`); one undo step |
| vim `:d :m :t :y :j :> :< :norm :sort :e` | Line commands on a range (`N . $ % 'a '<,'> /pat/ +N`), e.g. `:'<,'>m0`, `:%norm A;`, `:sort u` |
| vim `:g/pat/cmd`, `:v/pat/cmd` | Run a command on the lines that match (or don't), e.g. `:g/TODO/d`; one undo step |
| Explorer `a` / `r` / `d` | New file (end with `/` for a folder), Rename / Move, Move to Trash (press `d` twice) |
| `⇧⌥F`, vim `Space =` | Format Document (the language server's formatter) |
| `⌥⌘[` / `⌥⌘]` (`⌃⇧[` / `⌃⇧]`), vim `za zc zo zM zR` | Fold / Unfold; Fold All and Unfold All in the Command Palette |
| `⌥Z`, vim `Space z` | Toggle word wrap |
| `⌃R`, vim `Space O` | Open Recent: files opened lately, from any project |
| `⌃`` / `⌘J`, vim `Space j` | Terminal panel: open and focus, or hide (the shell keeps running) |
| `⌃⇧`` | New terminal in a new tab of the panel (also click `+`); `⌃PgDn`/`⌃PgUp` or a click switches; `exit` or Terminal: Kill closes one |
| `⌃⇧G` / `⌘⇧G`, vim `Space G` | Source Control: ⏎ diff, `s` stage or unstage, `a` stage all, `c` commit, `d` discard (asks, keeps a copy in the Trash), `p` pull, `P` push |
| vim `Space A`, Command Palette "Git: Review Agent Work" | Review what an agent changed in another worktree or an unmerged branch, as one diff since it split off (uncommitted and new files too): `a` accepts the hunk into your files, `x` rejects it, `A` / `X` the whole file, `]c` `[c` move, `r` reads it again. Nothing is staged or committed, and the agent's worktree is never touched |
| `s` in a diff tab | Stage the hunk under the cursor (unstage it in a staged diff) |
| `d` in a diff tab | Discard the hunk under the cursor (asks first, keeps a copy in the Trash) |
| `⌥1` `⌥2` `⌥3` `⌥0` in a merge conflict | Keep yours, theirs, both, or the base (zdiff3); `⌥⏎` keeps the part the cursor is in |
| `F7` / `⇧F7`, vim `]x` `[x` in a file with conflicts | Next or previous conflict |
| `⌃⌥B` / `⌘⌥B`, vim `gb` | Toggle Blame: the cursor line's author, age and commit |
| `⌘F12` / `⌃F12`, vim `gi` | Go to Implementation; vim `gy` Go to Type Definition |
| typing `(` or `,`, `⇧⌃Space` | Parameter hints for the call the cursor is in |
| typing, or `⌃Space` | Completion: `↑ ↓` choose, `Enter` or `Tab` accept |

Use another server for a language in `config.toml`:

```toml
[lsp.java]
command = ["my-java-server", "--stdio"]
```

### Rename from the command line

```
$ codeos rename src/editor.rs:200:12 word_around
Renamed word_at → word_around with rust-analyzer: 4 edits in 2 files
  src/editor.rs    3
  src/language.rs  1
Not renamed: 1 mentions the language server does not track
  README.md:12  `word_at`
```

`--dry-run` changes nothing, `--json` prints the result for a program to read.

### Ask the language server from the command line

For AI agents and scripts: what the compiler knows, instead of what grep finds. Each
command starts the file's language server, waits for it to load, and prints one result per
line as `path:line:column` (counting from 1, like grep), or one JSON object with `--json`.

```
$ codeos refs src/review.rs:175:8          # every reference to the symbol there
src/review.rs:175:8  pub fn hunk_key(rel: &str, hunk: &[String]) -> u64 {
src/review.rs:184:5  hunk_key(&f.rel, &f.header)
$ codeos def src/review.rs:248:32          # where it is defined
src/review.rs:82:8  pub fn sources(top: &Path) -> Vec<Source> {
$ codeos hover src/review.rs:175:8         # its type and docs
$ codeos symbols src/review.rs             # the file's symbols
$ codeos symbols src/review.rs --query open_review   # symbols across the project
src/review.rs:275:12  function open_review  (in App)
$ codeos diagnostics src/main.rs a.ts      # errors and warnings once the server has checked
src/main.rs:3:18  error E0308  mismatched types [rustc]
```

A result-less query prints `nothing found` on stderr and exits 0; a failure exits 1.

The first query in a project starts a background daemon that keeps its language servers
loaded, so later queries answer in about 0.05 s (a cold rust-analyzer start is 5 to 7 s).
It sends files that changed on disk to the server, waits for the server's check when
something changed, and exits after 15 idle minutes or when codeos is reinstalled.
`codeos lsp warm [path]` starts it ahead of time, `codeos lsp stop` stops every daemon, and
`--no-daemon` (or `CODEOS_NO_DAEMON=1`) answers in the command's own process.

## Settings

Settings live in `~/.config/codeos` (or `$XDG_CONFIG_HOME/codeos`).

`keybindings.toml` changes keys. Action ids are listed in [src/keymap.rs](src/keymap.rs).

```toml
[bindings]
"cmd+k" = "file.save"
"ctrl+e" = "explorer.focus"
"cmd+d" = "none"          # unbind a key
```

`config.toml`:

```toml
icons = "none"   # when your terminal font has no Nerd Font glyphs
mode = "default"   # VS Code style keys; "vim" (the default) is vim keys with Space for commands
format_on_save = true   # Save formats with the language server first
theme = "one-dark"   # or "gruvbox-dark", "gruvbox-light", "dark", "light"; "auto" (the default) follows the terminal
transparent = true   # bundled themes leave the background to a transparent terminal
wrap = true          # long lines wrap
inlay_hints = false  # no inlay hints
relative_numbers = true   # line numbers count from the cursor's line
inline_diagnostics = false   # no diagnostic messages at the end of lines
```

### init.lua

Put Lua in `~/.config/codeos/init.lua` (or `$XDG_CONFIG_HOME/codeos/init.lua`):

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
