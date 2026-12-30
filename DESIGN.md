# CodeOS design notes

CodeOS is a code editor written fully in Rust that runs in the terminal. It grew out of
building terminal-files (tfx) and reuses what that project learned.

Status: v0.1.2 released (modern editing, vim mode, Keyboard Shortcuts overlay, Bend). v0.3
(language servers and refactoring) is built on the local `feat/lsp` branch, not pushed
yet (see section 5).

### Vision

CodeOS starts as a code editor, and code editor features come first. Later it grows toward
a comprehensive workflow tool around the code, beyond editing alone.

## 1. Principles

- **TUI first.** The main mode is a plain terminal UI drawn in text cells with ratatui. It
  works on any terminal and over SSH.
- **Kitty graphics only where text cells fall short.** Images, SVG and Mermaid diagrams in the
  previews (section 5, Pictures), and later charts. When the terminal lacks the kitty graphics protocol, those panes
  fall back to text. Editing never depends on kitty.
- **Speak the user's language.** Names come from what VS Code and IntelliJ show their users,
  never from vim, emacs or editor internals (see section 2).
- **Vim mode by default, non-modal on request.** Since 2026-12-02 (兴来大人's call) CodeOS
  starts in vim mode, since terminals keep many `⌘` keys for themselves (see "Terminals
  and the ⌘ key") and the `Space` leader reaches every command anyway. `mode = "default"`
  gives the familiar non-modal keys, with modern keyboard-driven features on top (see
  section 3).
- **Text styles, not only colors.** Terminals draw bold, italic, underline (with its own
  color) and dim. Comments are italic, headings and the logo bold, Problems underlined
  in red or yellow.
- **Everything is remappable.**

## 2. Naming

The same names are used in the UI and in the code.

| Not this | CodeOS name | Meaning |
|---|---|---|
| buffer, document | **File** (`struct File`) | An open file and its unsaved edits |
| window, split | **Editor**, **Split Editor** | The area where a file is edited |
| buffer list | **Tabs** | Open files across the top |
| file tree, dired | **Explorer** | Project files on the left |
| minibuffer, ex command | **All Commands** | Every action, searchable by name |
| fuzzy finder | **Go to File** | Open a file by typing part of its path |
| quickfix, diagnostics | **Problems** | Errors and warnings from the language server |
| yank, kill, put | **Copy**, **Cut**, **Paste** | System clipboard |
| mode line | **Status Bar** | Bottom line: path, Ln/Col, state |

Why "File" and not "Document": VS Code and IntelliJ both say File in their UI. "Document"
only exists in their developer APIs (`vscode.TextDocument`, IntelliJ's `Document`).

Why not "yank": in vim it means copy, in emacs it means paste. A VS Code user knows neither.

`struct File` does not clash with `std::fs::File`, because CodeOS calls `std::fs::read`
and `std::fs::write` and never imports `std::fs::File` by name.

## 3. Keyboard

### The usual keys

| Key | Action |
|---|---|
| `⌘C` `⌘X` `⌘V` | Copy, Cut, Paste. Copy or Cut with no selection takes the whole line |
| `⌘Z` `⌘⇧Z` | Undo, Redo |
| `⌘S` | Save |
| `⌘F` `⌘⇧F` | Find in File, Find in Project |
| `⌘W` | Close Editor |
| `⌘Q` | Quit (asks once for all files with unsaved changes; quitting again drops them) |

### Modern keyboard workflow

| Key | Action |
|---|---|
| `⌘P` | Go to File (fuzzy) |
| `⌘⇧P` | All Commands |
| `⌘T` / `⌘⇧O` | Go to Symbol in Project / in File |
| `⌘D` | Select next match, adding a cursor (multi-cursor) |
| `⌥↑` `⌥↓` | Expand / shrink selection by syntax (word, expression, block, function) |
| `⌥⇧↑` `⌥⇧↓` | Move line up / down |
| `⌘/` | Toggle comment |
| `F12` `⇧F12` | Go to Definition, Find References |
| `⌘B` | Toggle Explorer |
| `⌘1`..`⌘9` | Jump to Tab N |
| `⌃-` | Go back to the previous cursor location |

### Terminals and the ⌘ key

A terminal app only receives `⌘` when the terminal forwards it through the kitty keyboard
protocol (kitty, Ghostty and WezTerm can). Many terminals also keep `⌘C` and `⌘V` for their
own copy and paste. So:

- CodeOS enables the kitty keyboard protocol when the terminal supports it, and binds `⌘`.
- Every `⌘` binding has the same key on `Ctrl` as a fallback (`Ctrl+C`, `Ctrl+P`, ...).
- Bracketed paste is enabled, so the terminal's own `⌘V` paste still inserts text correctly.
- `F1` opens All Commands too, because many terminals cannot tell `Ctrl+Shift+P`
  from `Ctrl+P` without the kitty protocol.

Tested: `⌘P` reaches CodeOS in Ghostty, but not in Rex or iTerm2, which keep `⌘` keys for
themselves. That is why vim mode exists.

### Vim mode (the default)

On unless config.toml says `mode = "default"`; **Vim Mode: Toggle** and Keys in Settings
write that line so the choice lasts. Opening a file always starts in Normal mode. (Until
2026-12-02 it was opt-in, which left a new install in the non-modal keys with no Normal
mode, confusing when vim keys were expected.)

- Normal mode commands use a `Space` leader (`Space p` Go to File, `Space Space` All
  Commands, ...), so nothing depends on keys a terminal may keep.
- Motions, operators with counts and text objects, Visual and Visual Line, `.` repeat.
  A change and the typing after it undo as one step.
- Insert mode is the ordinary editor: `⌘C`, `⌘V`, `⌘D` and the rest still work.

### Keys no terminal takes

Where nothing is typed, plain letters are commands:

- Welcome screen and Explorer: `p` Go to File, `c` All Commands, `n` New File,
  `e` Explorer, `b` toggle Explorer, `q` Quit (welcome screen only), `?` keys.
- Explorer moves with arrows or `h j k l` (`l` opens a file), `g` and `G` for first and last.
- Vim Normal mode: `Space` then a letter. After `Space` (and `g`, `z`) a small window at
  the bottom lists the keys that can follow, which-key style.

### Keyboard Shortcuts overlay

`?` (in vim Normal mode, the Explorer and the welcome screen) or `F10` shows every key,
filtered as you type. It is context aware: the sections for where you pressed it come
first (Explorer keys in the Explorer, Visual mode keys in Visual mode, ...).

### Remapping

All bindings live in `~/.config/codeos/keybindings.toml` (or `$XDG_CONFIG_HOME/codeos`).
Actions have stable ids, listed in All Commands next to their current keys.

```toml
[bindings]
"cmd+k" = "file.save"
"ctrl+shift+e" = "explorer.focus"
"cmd+d" = "none"        # unbind
```

## 4. Architecture

| Layer | Choice | Why |
|---|---|---|
| UI | ratatui + crossterm | Same stack as tfx, so its code can be reused |
| Text storage | `ropey`, wrapped inside `struct File` | Edits are O(log n), large files stay fast, line and UTF-8 indexing built in |
| Syntax | `tree-sitter` + grammar crates | Incremental parsing for highlighting and syntax-aware selection |
| Language features | Own LSP client: `serde_json`, one reader thread per server, an mpsc channel | Small and synchronous; the main loop polls keys every 50 ms and drains server messages |
| Project files | `ignore` crate | Walks the project and respects `.gitignore` |
| Clipboard | `arboard`, OSC 52 as fallback | System clipboard locally, OSC 52 over SSH |
| Config | `toml` | Same as tfx |

Modules: `file` (text, undo, save), `editor` (cursors, selections, edits), `explorer`,
`palette` (All Commands, Go to File/Symbol/Line, Find, Rename, References, Problems),
`keymap`, `vim`, `help` (Keyboard Shortcuts), `syntax` (tree-sitter), `lsp` (server table,
JSON-RPC, positions, edits), `language` (what the editor does with servers), `cli`
(`codeos lsp`, `codeos rename`), `clipboard`, `config`, `icons`, `ui`, `app`.

Undo keeps snapshots of the rope (cloning a rope is cheap because its nodes are shared).
Consecutive typed characters merge into one undo step.

UI style follows the other tools: bordered cards with the title set into the top border,
colors from theme keys rather than raw hex, no solid colored bars at the left edge of rows.
That is `ui = "simple"`, the default. `ui = "rich"` (View: Toggle Rich UI) is opt-in and
follows AgentOS: `card` in `ui.rs` gives a surface of the same size instead (the background
with 5% white or 4% black mixed in, `theme::surface`), so keys, mouse and layout do not
change. The editor has no frame, panels that touch have a plain edge between them, and a
pop-up ends in the accent color. Without a known background it stays `simple`.

## 5. Scope

### v0.1: a usable editor (built)
- Open a folder or file, edit, save (atomic write, keeps permissions), Save As, New File
- Explorer, Tabs, Status Bar with git branch
- Nerd Font icons colored per language (`icons = "none"` turns them off)
- Go to File (respects `.gitignore`), All Commands, Go to Line, Find in File
- Copy, Cut, Paste (system clipboard, OSC 52 fallback), Undo, Redo (typing groups into one step)
- Move, Duplicate, Delete Line, Toggle Comment, Indent, Outdent, auto-indent on Enter
- Syntax highlighting (tree-sitter: Rust, Go, Python, JavaScript, TypeScript, TSX, JSON, Shell)
- Indent guides, scrollbar, bar cursor
- `keybindings.toml` remapping
- Mouse: click to place the cursor, drag to select, wheel to scroll

Known limits of v0.1: highlighting reparses the whole file after each change (fine up to
the 2 MiB cap, incremental parsing comes later); Find and Go to File rescan on every open.

### v0.2: modern editing (built)
- Multi-cursor: `⌘D` selects the word, then adds the next match; `⌘⌥↑`/`⌘⌥↓` add a cursor
  above or below. Typing, deleting, moving and paste happen at every cursor; Copy joins all
  selections; one undo reverts the whole step; Esc goes back to one cursor.
- Expand / Shrink Selection (`⌥↑`/`⌥↓`) by tree-sitter syntax nodes; word, line, file
  without a grammar.
- Go to Symbol in File (`⌘⇧O`), from each grammar's tags query, with live preview and Esc
  going back. In Go to File, `@` switches to symbols and `:` to Go to Line, as in VS Code.
- Tabs close with the `×` on the tab or a middle click.
- Indent detection takes the most common indent step, not the smallest indent.

### v0.3: code intelligence and refactoring (LSP) (in progress)

Built: server table with PATH detection and `codeos lsp status|install`, config override per
server, full-text sync, Problems (underlines, gutter colors, counts, list), Go to Definition,
Find References, Hover, Rename Symbol (open files get one undo step each, others are written),
headless `codeos rename` that waits for the server to finish loading ($/progress) and reports
leftover mentions. Verified with rust-analyzer and gopls. Not yet: completion, code actions.

Servers (found on PATH, or `[lsp.<name>] command = [...]` in config.toml). An `[lsp.<name>]`
with `files` is a server of the user's (`lsp::user_servers`, read once and leaked into
`'static` `Spec`s): it replaces a built-in of the same name, comes before the built-ins in
`spec_for`, and files with no built-in language get `Language::Other(i)`, whose name and
LSP language id are the server's name.

| Name | Languages | Server | Install |
|---|---|---|---|
| rust | Rust | rust-analyzer | `rustup component add rust-analyzer` |
| go | Go | gopls | `go install golang.org/x/tools/gopls@latest` |
| python | Python | basedpyright or pylsp | `uv tool install basedpyright` (PyPI) |
| typescript | JS, TS, TSX | typescript-language-server | `npm install -g typescript typescript-language-server` |
| html | HTML | vscode-html-language-server | `npm install -g vscode-langservers-extracted` |
| json | JSON | vscode-json-language-server | `npm install -g vscode-langservers-extracted` |
| yaml | YAML | yaml-language-server | `npm install -g yaml-language-server` |
| toml | TOML | taplo | `brew install taplo` |
| java | Java | jdtls | `brew install jdtls` |
| swift | Swift | sourcekit-lsp | Xcode command line tools |
| bend | Bend | bend-language-server (Bend 1); with Bend 2, `codeos bend-check-server` (`src/bendcheck.rs`), which runs `bend <file> --check-only` on open and save and maps the first error to its file and place | `cargo install bend-language-server`; Bend 2 from bend-lang.com |
| markdown | Markdown | marksman | `brew install marksman` |
| sql | SQL | postgres-language-server | `brew install postgres-language-server` (or npm `@postgres-language-server/cli`) |

Java: JetBrains' Java server is better but ships only inside its VS Code extension under a
preview license, with no supported standalone launch, so jdtls is the default.

Refactor / Quick Fix (`⌘.`, `⌥Enter`, vim `Space a`): the server's code actions for the cursor
or selection, with the problems there sent along. Preferred fixes first. Actions without an
edit are resolved (`codeAction/resolve`), commands run with `workspace/executeCommand`, and
edits the server pushes back (`workspace/applyEdit`) are applied. Verified with rust-analyzer.

Completion: asked for on a word's first letter and on the server's trigger characters
(`.`, `::`, ...), or with `⌃Space`; filtered locally by fuzzy match while typing. `↑ ↓`
(`⌃N ⌃P`) choose, `Enter`/`Tab` accept, `Esc` closes. The server's edit is stretched to the
cursor, and its extra edits (imports) are applied in the same undo step. Snippets are
asked off; any that arrive lose their placeholders. Verified with gopls (auto-import).

Still to do in v0.3:
- Rename File, with import updates where the server supports it

### Refactoring from the command line, for AI agents

The same refactors run headless, so an AI agent can rename a symbol through the language
server and leave nothing behind, instead of a text search and replace:

```
$ codeos rename src/editor.rs:120:12 to_line_col
Renamed line_col → to_line_col with rust-analyzer: 14 edits in 5 files
  src/editor.rs   9
  src/app.rs      3
  src/ui.rs       2
Not renamed: 2 mentions the language server does not track
  README.md:40     `line_col`
  src/ui.rs:88     // line_col in a comment
```

- Uses the editor's own LSP client, started without a UI.
- `--dry-run` prints the diff and writes nothing; `--json` gives an agent edits it can parse.
- After the rename it searches the project for the old name and lists what is left (docs,
  comments, strings) for a decision, rather than rewriting it silently.
- Fails with a non-zero exit when the server returns no edits, or when a file it would
  change has unsaved edits open in CodeOS.

### v0.4: in progress
Built: **Split Editor**. `⌃\` (`⌘\`, vim `Space \`) opens a split to the right showing
another open tab, up to four. Each split shows one tab; the focused split always shows the
active tab, so Go to File, the tab bar and `⌃Tab` change what the focused split shows. `F6`
and `⇧F6` (vim `Space l`, `Space h`) move between splits, a click focuses one, and `Space c`
(View: Close Split) closes it. Closing a tab moves any split showing it to a neighbor. Two
splits on the same tab share its cursor and scroll for now.

Built: **Run Test**. `F7` (vim `Space t`) runs the test the cursor is in, `⇧F7` (`Space T`)
the file's tests, `⌃F7` reruns the last run. CodeOS saves changed files, then runs the
project's own tool from the project folder: `cargo test <name>` (`--test x` under tests/),
`go test ./pkg -run '^Name$'`, `python3 -m pytest file::Class::name`, `npx vitest run` or
`npx jest -t`. Output streams into a Test Results panel under the Editors with a running,
passed or failed badge; Esc closes it when the Editor has nothing else to clear. Verified
with cargo.

Built: **reading mode for doc comments**. `⌃⌥Q` (`⌘⌥Q`, vim `Space m`, View: Toggle Reading
Mode for Doc Comments) draws rustdoc (`///`, `//!`), godoc (a `//` run above a
declaration), javadoc, JSDoc and Swift (`/** */`) and Python docstrings without their
markers. Markdown is styled (`code`, **bold**, *italic*, links, headings, lists, fenced
code) and so are javadoc's `{@code}`, `{@link}`, `@param`, `@return`, `@throws` and its HTML.
Each comment line still takes one screen line, so line numbers, scrolling and search stay
exact. The block holding the cursor is drawn raw, which is how a comment is edited.

Built: **emoji**. Text is measured, drawn and moved through by grapheme cluster
(unicode-segmentation), so ❤️ (U+2764 U+FE0F), 👍🏽 (skin tone), 👨‍👩‍👧 (ZWJ family) and 🇮🇩
(flag) are each one two-cell unit for the cursor, arrows, Backspace, Delete and clicks.

Built: **click feedback**. A click on a tab, a tab's close button, an Explorer row, a list
row or another split's title lights it in the accent color for 160 ms, so a click is
seen to land. A click in text needs none: the cursor moves there.

Built: **Debugger** (Debug Adapter Protocol, own client in `dap.rs`). Easy by default: `F5`
debugs the test the cursor is in, or else the program, with no launch file. Rust builds with
`cargo test --no-run` or `cargo build` first and debugs the result with lldb-dap (found with
`xcrun` on macOS); Go uses `dlv dap` (TCP), Python `debugpy` (`pytest` for a test).
Breakpoints: click a line number, `⌃F8`, or vim `Space B`; a red ● marks them, sent to the
debugger at start and whenever they change. When it stops, the file opens at the line,
marked ▶ with a yellow band, and the Debug panel shows the call stack (click a frame to
see it), the frame's local variables and the program's output. `F5` continue, `F10` step
over (only while paused; otherwise F10 is the shortcuts), `F11` into, `⇧F11` out, `⇧F5`
stop; vim `Space D` starts or continues. Verified with lldb-dap: breakpoints in a program
and in a test, step over, continue, stop. Go and Python are written but not yet verified
(dlv and debugpy are not installed here).

Built: **Replace in File**. `⌥⌘F` (`⌃⌥F`, vim `Space R`) opens Find as Replace's first
step: the query highlights live, Enter moves to the replacement. There Enter replaces the
selected match and selects the next; `⌥Enter` replaces every match as one undo step.

Built: **Find in Project**. `⇧⌘F` (`⌃⇧F`, vim `Space F`) searches every file the Explorer
shows (.gitignore respected, files over 2 MB and non-text skipped) as you type, from two
characters, with Find's smart case. Each result is the line, marked where it matched, with
`path:line`; Enter opens it with the match selected. At most 2000 results. The search runs
on each keystroke in the main loop, fine for most projects; a background search is the
next step if large ones feel slow.

Built: **file actions**. In the Explorer, `a` New File or Folder (in the selected folder or
next to the selected file; a path ending in `/` makes a folder, missing folders are made),
`r` Rename / Move (the whole path is editable, so it moves too; open tabs follow), `d` Move
to Trash (macOS Trash through the `trash` crate, so it can be put back; a second `d`
confirms, and it refuses while a file inside has unsaved changes). The same three are in
All Commands, working on the current file when the Editor has focus.

Built: **reload on change**. About once a second the open files' modification time and
size are compared with what was read or saved. A clean file reloads as one undoable change
(Undo brings back the text before), keeping the cursor's line and column. A file with
unsaved edits is not touched: one warning says Save will overwrite the disk copy. A file
deleted on disk stays open with a note that Save writes it again. Covers `git checkout`,
formatters and other tools writing files.

Built: **Format Document**. `⇧⌥F` (vim `Space =`) asks the language server to format the
file with its indent settings (rustfmt through rust-analyzer, gofmt through gopls, ...).
The edits apply as one undo step, and only if the file was not typed into while waiting.
Verified with rust-analyzer. Format on save is a later option.

Built: **auto-closing pairs**. `( [ {` add their closer when the next character is a
space, the end of the line or a closer; `" \` '` pair the same way unless typed right after a
letter (so `don't` stays as typed), and Rust never pairs `'` because of lifetimes. Typing a
closer that is already next steps over it, an opener typed over a selection wraps it, and
Backspace inside an empty pair deletes both. Works with every cursor.

Built: **parameter hints and more Go to**. Typing one of the server's trigger characters
(`(` and `,` usually) shows the call's signature above the cursor, the current parameter
underlined in the accent color, with the first line of its documentation; it follows the
typing and closes when the server says the cursor left the call, on Esc, or on any other
command. `⌃⇧Space` asks for it. Go to Implementation (`⌘F12`/`⌃F12`, vim `gi`) and Go to
Type Definition (vim `gy`, All Commands) work like Go to Definition: one result jumps,
several open a list. Verified with gopls (hints) and rust-analyzer (trait to impl).

Built: **Git markers**. The Explorer colors files by `git status` with a letter after
the name (`M` yellow, `A`/`U` green, `D`/conflict red), and folders take the color of what
changed inside. The gutter's last column marks lines that differ from `HEAD` as you type:
green ▎ added, yellow ▎ changed, red ▔ lines deleted above. Status is read every 2 s and
after a save; the `HEAD` text is read once per file and again after a commit or checkout,
and the line diff (similar crate) is redone only when the file's text changes. Outside a
repository nothing shows.

Built: **folding**, by indentation so it works for every language: a line folds the more
indented lines after it, and a closing `}` at the same indent stays visible. `⌥⌘[` /
`⌥⌘]` (`⌃⇧[` / `⌃⇧]`), vim `za` `zc` `zo` `zM` `zR`, and Fold All / Unfold All in the
All Commands. A folded line shows ▸ in the gutter and `⋯ N lines`; clicking the ▸ opens
it. Up, Down, page keys, scrolling and clicks step over hidden lines, and a cursor sent
into a fold (search, Go to, undo) opens it. Folds move with lines added or removed above;
typing on a fold's shown line keeps it, and an edit to a hidden line opens it.

Built: **word wrap** (`⌥Z`, vim `Space z`, View: Toggle Word Wrap). Long lines continue
on the next rows without a line number; Up and Down move by screen row keeping the column
within the row, and clicks map through a per-row table (line, first column) that the
view records as it draws, which folding uses too. No sideways scrolling while wrapped.

Built: **config files**. YAML and TOML get tree-sitter highlighting (JSON had it), and
the json, yaml and toml servers above give them diagnostics, completion and formatting
when installed. Verified: a broken file of each kind shows its error in Problems.

Built: **sessions and recent files**. On quit CodeOS writes each project's open tabs
(cursor, scroll, which was active) and the last 50 opened files to
`~/.config/codeos/state.json`; starting in the project opens those tabs again, and a file
named on the command line opens in front of them. Go to File lists recently opened files
first, marked "recently opened"; Open Recent (`⌃R`, vim `Space O`, since vim keeps `⌃R` for
redo) lists them across projects.

Built: **Terminal panel**. `⌃`` (also `⌘J`, vim `Space j`, View: Toggle Terminal) opens
the login shell in the project folder below the editors and focuses it; pressed in the
panel it hides it, and the shell keeps running for next time. The shell runs in a pseudo
terminal (portable-pty) and its screen is kept by the vt100 crate: colors, cursor,
full-screen programs such as vi, and 5000 lines of scrollback under the mouse wheel. The
focused panel gets every key except ⌘ shortcuts and the toggle; pastes go to it
(bracketed when the shell asks); a click on it focuses it, a click elsewhere leaves it.
When the shell exits the panel closes. vt100 was chosen over libghostty-vt, whose Rust
bindings are only raw third-party FFI to prebuilt binaries for now; the parser sits behind
`Terminal`, so switching later touches that file and the drawing.

Built: **inlay hints** (View: Toggle Inlay Hints, on by default). The language server's
hints for the files on screen, such as rust-analyzer's types and parameter names, are
drawn dim and italic in the text; they are asked for again when the file changes (at most
every 400 ms), when the server sends `workspace/inlayHint/refresh`, and every 3 s up to 10
times while the answer is empty (a server still indexing answers none). Hints move with
edits around them, and the cursor and clicks count their columns. They are not drawn
while wrapped or scrolled sideways. Verified with rust-analyzer; gopls and the TypeScript
server send hints only when their own settings turn them on, which CodeOS does not set yet.

Built: **format on save** (`format_on_save = true` in config.toml, off by default). Save
sends the latest text to the language server, asks it to format, applies the edits and
then writes the file. A file whose server can't format saves at once, and a server that
errors or takes more than 2 s does not hold the save back: the file is written unformatted.
Verified with rust-analyzer.

Built: **themes**. Syntax colors use the terminal's own palette, so they follow its theme;
the colors CodeOS draws itself (selection, current row, indent guides, accent, the
debugger's line, strong text) come in a dark and a light set. `theme = "auto"` (default)
asks the terminal for its background with OSC 11 before the screen starts, followed by a
Device Attributes query that every terminal answers, so a terminal that ignores OSC 11
costs no wait; a light background picks the light set. `theme = "dark"` or `"light"`
chooses directly. Verified: Rex answers `rgb:0d0d/1111/1717` (dark).

Built: **Source Control**. `⌃⇧G` / `⌘⇧G` (vim `Space G`, View: Source Control) swaps the
sidebar to a list of Staged and Changes from `git status`, titled with the branch; pressed
there it returns to the Explorer. Keys: ↑↓/jk move, ⏎ or a click opens the file's diff in
a tab (`git diff`, `--cached` for staged; a new file shows as all added), `s` stages
or unstages (Space too in default mode; in vim mode Space is the leader there, as in the
Explorer, so `Space p` and the rest work from Source Control), `a` stages everything, `c` asks for a message and commits the staged files,
`r` reads the status again. Diff tabs are views, not files: named like `a.rs (changes)`,
colored by line (added green, removed red, hunks cyan), reused for the same file, and
never unsaved. Discarding changes is left out on purpose: it destroys work and needs a
safer design first. Verified: diff, stage and commit in a scratch repository.

Built: **stage by hunk and blame**. In a diff tab (⏎ from Source Control now moves focus
into it), `s` stages the hunk under the cursor: CodeOS cuts the file header and that hunk
out of the diff and runs `git apply --cached`, or `--reverse` to unstage from a staged
diff; the tab then shows what is left. Git: Toggle Blame (`⌃⌥B`/`⌘⌥B`, vim `gb`) shows
after the cursor's line who changed it last, how long ago, the commit's summary and hash,
or "Not committed yet". It runs `git blame --porcelain --contents -` with the editor's text
on stdin, so unsaved edits line up, and again at most every 500 ms after a change.
Verified in a scratch repository: one of two hunks staged and unstaged, blame on committed
and edited lines.

Built: **push and pull**. In Source Control `p` pulls and `P` pushes (also Git: Pull and
Git: Push in All Commands); the title shows commits ahead ↑ and behind ↓ the
upstream and "push…"/"pull…" while one runs in the background. Pull is `--ff-only`: one
that needs a merge or rebase stops and says to do it in the Terminal panel, so CodeOS
never leaves a half-done merge. Push without an upstream publishes the branch (`push -u`)
to the only remote, or origin. Git never prompts (`GIT_TERMINAL_PROMPT=0`, ssh in batch
mode), since a prompt would draw over the editor: a remote needing a password fails with
git's message instead. Files a pull changed reload. Verified against a local bare remote:
publish, pull from another clone (the open file reloaded), push ↑1, and a diverged pull.

Built: **discard changes**, with two guards. `d` on a Changes row, or on a hunk in a diff
tab, first asks; `d` again confirms, and any other key in between cancels. Then the file
as it is goes to the Trash as `name (discarded date time)` before git touches it, so the
discarded work can be taken back. A tracked file is restored from the index
(`git restore`), a hunk is reverse-applied to the working file only, and an untracked file
goes to the Trash itself. Staged changes are never discarded (unstage first), and a file
open with unsaved edits is refused. Verified: a hunk discarded (the other kept), an
untracked file trashed, the cancel, and the backup copy found in the Trash.

Built: **Replace in Project** (`⇧⌘H`). It starts as Find in Project; Enter on the search
moves to the replacement while the matches stay listed. Enter shows how many matches in
how many files would change, and Enter again (with the same text) replaces them. Case
follows Find in Project: a search without capitals ignores case. Files open in a tab
change there as one undo step and stay unsaved for review; every other file is written
to disk, and its Git colors follow. Verified: 3 matches in 2 files, the open file changed
unsaved, the closed one written, a file without the text untouched.

Built: **inlay hints for Go and TypeScript**. gopls and typescript-language-server keep
hints off until the client asks, so each server now gets its own settings, sent three
ways because servers read different ones: as initializationOptions, as
workspace/didChangeConfiguration right after initialized, and in answers to
workspace/configuration (by section, such as `gopls` or `typescript.inlayHints`). Go turns
on variable, range, composite-literal, constant, type-parameter and parameter-name hints;
TypeScript and JavaScript turn on parameter names, parameter, variable, property and
return types, and enum values, in both naming styles: tsserver's flat
`includeInlay...` keys for typescript-language-server, and VS Code's nested
`inlayHints.parameterNames.enabled` keys for TypeScript 7's own server. Verified with gopls
(`total int := add(left: 1, right: 2)`) and with TypeScript 7.0.2 (`const total : number =
add(left: 1, right: 2)`, `Red = 0`).

TypeScript 7 is the Go rewrite: it has no tsserver, so typescript-language-server cannot
run on it (it reads its version as 1.0.0 and refuses hints). When `tsc --version` is 7 or
later, CodeOS starts `tsc --lsp --stdio` instead, and falls back to
typescript-language-server for TypeScript 5. That server gives diagnostics only when asked
(`textDocument/diagnostic`), so CodeOS now asks servers that offer it about the files on
screen: after a change (at most every 400 ms), every 3 s anyway since errors can come from
other files, and on `workspace/diagnostic/refresh`. Asked and pushed diagnostics are
merged with duplicates dropped, so a server that does both is not shown twice, and pushed
ones (such as rust-analyzer's cargo check) are never replaced. CodeOS does not advertise
pull support, so servers that push keep pushing. Verified: a TypeScript 7 type error shows
and clears after the fix, and gopls errors still show.

Built: **several terminals**, as tabs (兴来大人 chose tabs over side by side, since the
panel is short). The panel title is the tab row, `Terminal  1 …/codeos │ 2 …/sub  +`:
`⌃⇧`` or a click on `+` starts a shell in a new tab, a click on a tab or `⌃PgDn`/`⌃PgUp`
(inside the panel) switches, and `exit` or Terminal: Kill closes just that tab; the panel
closes with the last one. Hidden tabs keep running. A tab is named from the title the
shell sets (OSC 0/2, read through vt100's callbacks), without zsh's `user@host:` and cut
from the left so the folder or command shows; without a title it is the shell's name.

Chords used to drop Shift from every symbol, since a shifted symbol arrives as its own
character (`?`, not `/`). Under the kitty protocol `⌃⇧`` arrives as `` ` `` with Shift, so
Shift is now kept on unshifted keys (`` ` ``, digits, `- = [ ] \ ; ' , . /`); this also makes
the existing `⌃⇧[`/`⌃⇧]` fold bindings match. Verified live: two tabs, switching, `exit` in
one leaving the other, clicks on a tab and on `+`.

Built: **merge conflicts**, inline in the file (兴来大人 chose inline over a 3-pane merge
editor). Markers are found as the file is drawn, including the base section that
`merge.conflictstyle=zdiff3` (兴来大人's setting) adds after `|||||||`; markers out of
order, such as a Markdown `=======` underline, are not taken for a conflict. Each part gets
a full-row background (yours green, base gray, theirs blue), and the part holding the
cursor is brighter with a `▶` in the gutter, as lazygit marks the selected side. The
`<<<<<<<` line carries the hint (`conflict 1 of 2 · ⌥1 yours ⌥2 theirs ⌥3 both ⌥0 base ·
⌥⏎ this part · F7 next`) instead of a header row of its own, which would have needed
virtual rows in scrolling and clicks. `⌥1` `⌥2` `⌥3` `⌥0` and `⌥⏎` act only with the cursor
in a conflict, and `F7`/`⇧F7` only in a file that has one; elsewhere they keep their jobs
(tabs, Code Actions, Run Test). Vim has `]x` and `[x`. Each choice is one undo step.

Source Control lists unmerged files (UU, AA, DD, AU, UA, DU, UD) under MERGE CHANGES with
`!`; Enter opens the file at its first conflict. Staging one marks it resolved, and is
refused while it is unsaved or still has markers; so are stage all and commit while
MERGE CHANGES has files. The commit box starts with the first line of git's MERGE_MSG.
Verified with a real `git merge` with zdiff3: the colors in a styled capture, a staging
refused too early, ⌥2 and ⌥⏎ resolving both conflicts, then stage and commit
`Merge branch 'feature'` leaving a clean tree.

Built: **Settings in All Commands** (`⌘,`/`⌃,`, Preferences: Settings). A list of
the config.toml settings with their values: color theme (auto, dark, light), keys
(default, vim), format on save, word wrap, inlay hints and file icons. Enter moves the
selected one to its next value, applies it at once and writes that one line of
config.toml, keeping comments, other lines and tables; a missing key is added at the top.
The theme now switches while running; "auto" uses what the terminal said at startup, and
only when startup did not ask (theme was dark or light) does auto wait for the next
start. `wrap` and `inlay_hints` are new config.toml keys. Verified with a scratch config:
theme and wrap changed, `theme = "dark"   # keep this comment` kept its comment.

Built: **vim's `:` commands**. The `:` prompt (Go to Line) also takes `q`, `q!`, `w`, `wq`,
`x`, `wa`, `qa`, `qa!` and `wqa`. `:q` closes the tab and quits on the last one, as vim
quits with its last window, and asks once about unsaved changes like Close does; `:wq` and `:x`
write without format on save so the close never waits on a server. A number still goes
to that line.

Built: **bundled themes**: One Dark (Atom's) and Gruvbox dark and light, next to "dark"
and "light", which keep following the terminal's own palette. A bundled theme brings a
background, a text color, a 16-color palette and syntax colors: after each frame every
named color on screen (Reset, the 16 ANSI colors, indexed 0 to 15) is drawn through the
palette, the way a terminal theme works, so diffs, Git marks, the gray UI text and the
Terminal panel's programs match; truecolor and the 256-color cube stay as they are. Syntax
uses each theme's own table rather than the palette, so Gruvbox keywords are its red and
functions its green as in its vim theme. `transparent = true` (Settings: Transparent
background) leaves the background to the terminal, so a transparent terminal shows through
a bundled theme; dark, light and auto never paint it. Settings goes auto, dark, light,
one-dark, gruvbox-dark, gruvbox-light. Verified from styled captures: backgrounds #282c34,
#282828 and #fbf1c7, `let` in #c678dd, #fb4934 and #9d0006.

Built: **vim macros and marks**. `q{reg}` records every key from then on (Insert mode
typing and `:` commands too) until `q`; `@{reg}` plays them through the ordinary key
handling, `@@` repeats the last, and a count repeats the whole macro. The status bar shows
`recording @a`. A macro that plays itself is not started again. `m{a-z}` sets a mark in the
file; `'` jumps to its line's first non-blank and `` ` `` to the spot. Marks move with edits
before them, and one inside deleted text moves to where it was. (Marks are jumps only, not
yet motions for operators such as `d'a`.)

Built: **hover as Markdown**. The hover popup draws the server's Markdown: code fences
highlighted in their language (or the file's), without the ``` lines and with their
indentation kept; `---` as a rule; headings bold; and inline code, bold, italic and links
as the docs view draws them. The old popup wrapped by splitting on spaces, which dropped
code indentation.

Built: **`:s` substitute and relative line numbers**. `:s/old/new/flags` works on the
cursor's line, `%` on the file, and `N,M` (with `.` and `$`) on a range, with any delimiter.
Vim's default pattern syntax is turned into the regex crate's (`\(` `\)` `\|` `\+` `\=` are
operators, bare `( ) | +` are literal, `\<` `\>` are word edges), and the replacement takes
`&`, `\0`..`\9` and `\r`. Each line is matched on its own, as vim does; flags `g` and `i`.
The whole substitute is one undo step and the cursor ends on the last changed line.
`relative_numbers = true` (Settings: Relative line numbers) numbers lines by distance
from the cursor's line, which keeps its own number. Verified live: `:%s/foo/bar/g` gave
"3 substitutions on 3 lines" and the gutter read 2 1 3 1 around line 3.

Built: **vim Visual Block (`⌃v`)**. The block is the columns between the anchor's and
the cursor's, on every line between them, and is drawn and typed through the editor's
multi-cursor support: one selection per line. `d`/`x` and `y` act on each line's part (the
copy is the parts joined by line breaks, pasted as ordinary text); `c`, `I` and `A` leave a
cursor on every line in Insert mode, so typing goes into all of them, one undo step. `I`
and `c` skip lines too short to reach the block; `A` pads them with spaces, as vim does.
`~ u U` change case per line, `> <` and `gc` act on the whole lines. Columns count
characters, so a tab counts as one.

Built: **Space on the welcome screen and in the Explorer**. In vim mode `Space` is the
leader there too, with the same hint window; before, the welcome screen only had its one
letter commands and Space did nothing (in the Explorer it opened the file, which `Enter`
still does).

Built: **vim parity, round two** (2026-12-02, after 兴来大人 named CodeOS a serious nvim
replacement). Moves `H M L` (the lines on screen, folds skipped), `ge gE g_ _ - |`;
scrolling `⌃f ⌃e ⌃y`; a jump list (`G gg % { } n N * # H M L` and marks push the place
jumped from; `⌃o`/`⌃i`, or Tab, step through it, across files, at most 100 places; `` ` ` ``
and `''` go back to the last one); `⌃a`/`⌃x` with counts and negative numbers; Replace mode
(`R`, one undo step); `gJ`; the case operators `g~ gu gU` with moves, text objects and
`g~~ guu gUU`; named registers (`"a` to `"z`, `"A` appends, `"_` drops, `"+` is the
clipboard; registers never touch the system clipboard); marks as moves for operators
(`d'a`, ``y`a``); `gv`; `ZZ`, `ZQ`; `&` repeats the last `:s` on the cursor's line.
Kept CodeOS's own meaning where vim's would take a key users already have: `⌃b` is
Show/Hide Explorer (not page up) and `gi` is Go to Implementation (not insert where
Insert mode was left).

Built: **Find in Project grouped by file**. Results come as a heading per file (icon, name,
folder, number of matches) with that file's matching lines under it, each with its line
number; the selection steps over headings, and Enter or a click on a heading opens the
file. Replace in Project's list shows the same groups. Find in Project and Replace in
Project now also work with no file open (they were refused as editing actions, because
their ids start with `find.`).

Built: **Bun projects**. A project with `bun.lock`, `bun.lockb` or `bunfig.toml` runs its
tests with `bun test ./file -t name` (or `bunx vitest run` when it uses vitest); the `./`
makes bun take the file as a path instead of a filter. TypeScript in a Bun project needed
nothing new: with `@types/bun` installed the server already completes `Bun.` (113
entries), shows errors and hovers `bun` (checked on a `bun init` project).

Built: **nvim parity, round three** (2026-12-02, six parts built in parallel and merged).
The rest of this list was the last of what an nvim user reaches for daily.

- **Ex commands** (`src/ex.rs`). One range parser (`N . $ % 'a '< '> /pat/ +N -N A,B
  A;B`) feeds every command, `:s` included: `:d :m :t :co :y :j :> :< :norm :g :g! :v
  :sort :noh :e`. A command's edits collapse into one undo step, so a whole `:g` or
  `:normal` over a range undoes with one `u`. `:g` first records the matching lines in
  `Editor.tracked`, which edits move like marks and which drops a line whose text was
  deleted, then runs the command on each. `:normal` replays keys through the path macros
  use. Visual `:` opens the prompt with `:'<,'>`. Up and Down walk a history of 100
  commands, filtered by what was typed.
- **Pickers like Telescope.** Every list picker moves with `⌃j`/`⌃n` and `⌃k`/`⌃p`. With
  vim mode on, the first `Esc` puts the picker in its own Normal mode (`j`/`k`, `gg`/`G`,
  `Enter`, `i`/`a` back to typing, `Esc` or `q` closes). Go to Open Editor (`Space ,`)
  lists the tabs. On a terminal at least 110 columns wide the file pickers draw at 90% by
  70% with a highlighted preview of the selected file on the right, the target line
  centered and marked, read through a one-file cache keyed by path and mtime (no preview
  over 1 MB or for binary files).
- **Diagnostics like nvim's.** `]d`/`[d` and `]e`/`[e` (errors only) jump, wrap and take a
  count, and show the message. With `inline_diagnostics` on (the default) each line's most
  severe message is drawn after its text, dim and colored by severity, cut to the room
  left so it never covers code. `gl` lists the line's diagnostics with source and code;
  `K` puts them above the hover text.
- **Git hunks like gitsigns** (`src/hunk.rs`). The base is the file in the index, which
  the gutter marks now use too, so a staged hunk's mark goes away. `]c`/`[c` jump between
  hunks, `Space i` previews one in red and green, `Space S` stages it with `git apply
  --cached --unidiff-zero`, and `Space U` puts the index's lines back in the buffer as one
  undo step without writing the file. A change of `.git/index` drops the cached base, so
  staging in a shell updates the gutter. Side-by-side diff is not built yet.
- **Surround and repeat.** `ys{motion}{c}`, `yss`, `cs`, `ds` and Visual `S` follow
  vim-surround (an opening bracket adds inner spaces, a closing one does not); `ys` reuses
  the operator range code, so any motion or text object works. `it`/`at` and `dst`/`cst`
  find tag pairs with a name stack. `.` after a Visual change selects a same-size region at
  the cursor and applies it again. `gp`/`gP` paste and leave the cursor after the text.
  `Space /` toggles comments like `gcc`, on the line or the selection.
- **Lua config** (`src/script.rs`, 兴来大人 chose Lua as nvim does). `init.lua` in the
  config folder runs at startup in one embedded Lua 5.4 (mlua, vendored, so there is no
  system dependency). Lua runs on the main thread between keys and never borrows the
  editor: a callback reads a snapshot taken when it starts (the buffer as a cheap Rope
  clone, plus the settings) and its requests (insert, notify, action, run, opt) are queued
  and applied when it returns. Errors show with their line in init.lua and never stop the
  editor. User mappings are checked before vim's own keys; a prefix waits and shows in the
  hint window, and keys that match nothing go back to the built-in handling. `:source`
  reloads, `:lua` runs a line, and `codeos config check` runs the loader without the
  editor, for CI. Not yet: a timeout for pending keys, counts before user mappings.

Built: **Review Agent Work** (`src/review.rs`), the first thing past nvim parity: CodeOS as
the place where agents' work comes home. Agents (Claude Code, Codex, ComOS workers) work in
their own git worktrees; `Space A` lists the other worktrees and the local branches not
merged into HEAD, with uncommitted and commit counts. Choosing one opens a review tab: one
diff from `git merge-base HEAD <its HEAD>` to its files now, uncommitted changes and
untracked files (as new-file patches) included. `a` applies the hunk under the cursor to
this checkout with `git apply` (not staged, not committed), `x` rejects it, `A` and `X` do
the whole file, and the cursor moves on to the next hunk. Decided hunks are remembered by
their file and lines (not line numbers) for the session, so `r` can read the agent's
newest work again without showing them twice. The agent's tree is never written to. Not
yet: remembering decisions across restarts, conflicts when a hunk no longer applies (it
reports the error), and binary files (copied by hand).

Built: **language server answers on the command line** (`src/query.rs`): `codeos refs`,
`def`, `hover`, `symbols` (`--query` for the whole project) and `diagnostics`, next to
`codeos rename`. Agents otherwise find code with grep, which cannot tell a definition from
a comment or one `new` from another. Every command goes through `cli::Session`, which
`rename` now uses too: it starts the file's server, opens the files, waits until loading
($/progress) has ended and the server has been quiet, asks, and asks again when an early
answer was empty or "content modified". `diagnostics` waits for 3 quiet seconds so checks
that start after loading (cargo check, tsc) report, takes pushed diagnostics and pulls
them where the server offers it, and shares one server between files of the same
language and project. Output is `path:line:column` per result, relative to the project and
counted from 1, or `--json`. Checked against rust-analyzer and the TypeScript server.

Built: **the query daemon** (`src/daemon.rs`). A cold rust-analyzer takes 5 to 7 s before it
answers, which an agent pays on every call. The first query in a project starts `codeos lsp
daemon <root>` detached; it listens on a Unix socket named by the project's hash under
`~/.cache/codeos/daemons`, and keeps one `cli::Session` per language server. Each request
first syncs: open files whose stamp changed are sent again (didChange, then didSave so
cargo check runs), and a walk of the project (gitignore respected; `target`,
`node_modules` and `.git` skipped, since checks write there) reports created, changed and
deleted files as workspace/didChangeWatchedFiles. A warm server is asked at once (a change
it has not taken in yet answers "content modified" and is asked again); `diagnostics` waits
for 3 quiet seconds only when changes were sent since the last check. Measured on a small
crate: 6.4 s cold, 0.05 s warm, 3.1 s right after an edit (rustc's check included). The
daemon exits after 15 idle minutes, or when the codeos binary's mtime changes, so a new
install is never answered by old code. `codeos lsp warm` starts it and the servers for each
language found; `codeos lsp stop` stops them all. Unix only.

Built: **the MCP server** (`src/mcp.rs`). `codeos mcp` speaks MCP (JSON-RPC, one message per
line on stdio) and offers definition, refs, hover, symbols, diagnostics and rename. A tool
call becomes the same argument list as the command and goes through `daemon::ask`, falling
back to the process's own `Sessions`; rename runs `codeos rename --json` as a child, since
stdout is the protocol channel and rename prints. Bad arguments and server failures are tool
results with `isError`, not protocol errors, so the agent reads the reason. `codeos mcp
install` registers it the way ComOS does: each agent's own `mcp add` for claude, codex and
agy, and a JSON entry (the rest of the file kept) for opencode and pi.

Built: **color themes** (`src/themefile.rs`). Color Theme (`Space C`, Preferences: Color
Theme) lists auto, the bundled themes and the files in `<config>/themes`; moving through
the list sets the theme (it is a global the renderer reads every frame), Enter saves
`theme = "<name>"`, Esc restores the theme it opened with. A theme file names a bundled
`base` and sets only the keys it changes; unknown keys and bad colors are errors naming the
key. File themes are leaked into `&'static Theme` once per read (a handful, read when Color
Theme opens), so `theme()` stays a cheap lookup. `codeos theme new` writes every key with a
comment on what it colors, `check` adds WCAG contrast warnings (text 4.5:1, syntax 3:1,
comments 2:1; the bundled themes pass), and the `codeos-theme-creator` skill teaches an
agent the format.

Built: **debug snapshots** (`src/snapshot.rs`): the debugger for agents. An agent cannot
hold an interactive session (one call, one answer), so `codeos debug` runs a test or the
program to its breakpoints and returns what a person would look at: the stack (frames inside
the project, the rest counted) and the top project frame's locals, one level into each
structure. It reuses `debug::plan` (which test, which build, which launch) and `dap::Client`,
driven synchronously: `Session::call` sends a request and waits for its answer, keeping
events that arrive meanwhile for the main loop. Breakpoints take `--when` as a DAP
condition. Crashes are hits: in Rust a function breakpoint on `rust_panic` and
`__rustc::rust_panic` (v0 mangling, which Apple's lldb only resolves by its demangled name),
named by matching the stop's `hitBreakpointIds`; in Python debugpy's `userUnhandled`
exception filter (a failing assert inside pytest); Go's dlv stops on panics itself. After
`--hits` hits the client is dropped, which disconnects and ends the program. Verified live
with lldb-dap, dlv 1.x and debugpy 1.8. The `debug_snapshot` MCP tool runs it in the MCP
process (the adapter's output goes through DAP, never to stdout). Writing it found a bug in
F5 too: a Rust test was launched as `<name> --exact`, which matches nothing for a test in a
module (its name is `tests::<name>`); it now filters by name as the test runner does.

Built: **review comments** (`src/comments.rs`): the way back from Review Agent Work to the
agent. `c` on a hunk saves a comment with the file, the hunk's new-side line, the hunk's
lines and its `hunk_key`, in `<git common dir>/codeos/review/<branch>.json`: the one folder
every worktree of the repository shares, so neither checkout gets a stray file and nothing
shows in a diff. The review renders a comment under its hunk while the key matches, and in
the heading once the agent's change made a new hunk (with the reply). Comment lines start
with `#`, which no diff line can, so `split` skips them and accepting stays a clean patch.
The agent's side is `codeos review comments|done` and the `review_comments`/`review_done`
MCP tools, which find the branch from the working folder (or the worktree's folder name
when detached, the label Review Agent Work uses). Writes go through a temp file and a
rename, since the editor and the agent may write the same file.

Built: **skills as plain files** (`skills/`, `.claude-plugin/`). The skills were first
compiled into the binary (`include_str!`, `codeos skill install`) so they always matched it,
but then a wording fix needed a rebuild and agents could not update a skill without a new
binary. Now the repository is a Claude Code plugin marketplace whose one plugin is the
repository root (skills in `skills/` load with no manifest entry), with no `version`, so
the plugin's version is the git commit and every push to main is an update. For the other
agents each release archive carries `skills/` next to the binary, and `install.sh` copies
it into `~/.agents/skills`, so those skills match the binary they came with.
`tests/skills.rs` checks each skill's front matter.

Built: **`codeos test`** (`src/testcli.rs`) and the `test` MCP tool. It reuses
`testrun::command`, so "the test at this line" means what Run Test means in the editor, and
reads each tool's failure format (Rust `panicked at`, Go `file.go:line:`, pytest
`file.py:line: Error` with its `E` lines, the first JS stack frame outside `node_modules`)
into `path:line` plus message. A filter that matched nothing counts as a failure, since
`cargo test nosuchname` exits 0. The run is its own process group, so `--timeout` kills
cargo's test binary or node's workers too, not only the shell.

Built: **document highlight** (setting `highlight_references`, on by default). When the
cursor rests on a word for 200 ms, `src/highlight.rs` asks `textDocument/documentHighlight`
(advertised in initialize) and `render_line` draws every returned range of the visible text
with the theme's `reference` background: a second tint for writes (kind 3), so assignments
stand out from reads. The request carries the file, its revision and the cursor; the answer
is dropped unless all three still match. Highlights clear when the cursor leaves them (moving
inside one keeps them), on any edit or reload (the revision changes), and when the tab loses
focus. Without a server, or one without `documentHighlightProvider`, nothing is drawn; there
is no word-match fallback. `reference = [read, write]` is a theme key (every bundled theme
sets it, theme files that leave it out keep the base theme's).

Built: **sticky scroll** (`src/sticky.rs`, `sticky_scroll` setting, on by default). When the
top visible line is inside a function, impl, trait, module, class or similar scope whose first
line has scrolled out of view, that line is pinned at the top of the editor with its real line
number, the normal syntax colors and a subtle background. The scopes are the ancestors of the
syntax node at the top line (the tree `File::tree` already keeps) whose kind is in a short
per-language list (Rust, Go, Python, JS, TS, TSX, Bend; Java and Swift have no grammar here, so
they pin nothing). They stack outermost first, at most 3 and at most a third of the editor
height; past the cap the innermost are kept. The headers overwrite the first screen rows at
draw time, so no scroll math changes: after `reveal_cursor`, `pinned_headers` in `src/ui.rs`
scrolls up until the cursor row is below the pinned rows (a few rounds, then it pins fewer).
`Layout::rows` maps a pinned row to its header line and `Layout::sticky` marks the area, so a
click there moves the cursor to the header (and the view follows, which unpins it). Each split
computes its own, from its own scroll.

Built: **Markdown reading view** (`src/markdown.rs`). Space m on a Markdown file uses the
doc-comment reading mode's switch (`read_docs`) and its rule: every line maps to one screen
line, so `markdown::render` only replaces the visible lines' look (through `docs::inline` for
emphasis, code and links) and the cursor's line stays raw. Tables are measured over the
whole table so a scrolled view keeps its columns; fences opened above the view are counted.

Built: **Markdown Preview** (`src/preview/`). Space v opens a tab whose text is the rendered
document (`File.preview` holds the source path, what it was drawn from and a `Doc`: styled
lines and the source line of each), in the split right of the text. `preview::tab::sync`
runs before the tab is drawn: it renders again when the source tab's revision, the file on
disk (when not open) or the split's width changed, or when something was typed into the
preview, and while the text has the focus it moves the preview to the line of the text's
cursor. Drawing reuses the editor path with the preview's lines as the rendered lines, no
gutter and no wrap, cut at the scroll column for wide diagrams. Blocks may take more rows than
their source, unlike the reading view: `preview::render` parses blocks itself (fences,
headings, setext, rules, tables, quotes and alerts, nested lists, paragraphs) and wraps text
to the width. Diagrams are text on `canvas::Canvas`, whose cells keep line directions so
lines that meet become the right box character. Sequence diagrams lay out their own columns;
the graph kinds (flowchart, state, class, ER, C4, architecture) go through `graph::draw`, a
layered layout: cycles turned, longest-path ranks, long edges cut into dummies, barycenter
ordering with clusters kept between their frame sides in declared order, positions pulled to
neighbors, frames straightened and hugging, and a track row per bending edge in each gap,
with labels on the track or beside the line into the target. This text is what a terminal
without kitty graphics shows, and what `codeos preview` prints.

Built: **Pictures** (`src/graphics.rs`, `src/pictures.rs`, `specs/pictures.md`; both started as
copies of AgentOS's until one crate serves both). An image is uploaded once and shown by
placeholder characters: ordinary text cells holding the picture's row and column, with its id
as their color. So scrolling, splits and pop-ups need nothing, and only `preview::cut` knows
that such a cell is kept whole. A preview asks `Pictures::show` for a picture while it is
rendered; one thread draws (merman for Mermaid, resvg for SVG, image for the rest) and reports
over a channel the main loop drains. Until it is ready, or when the text is broken, the
picture that was in its place stays, else the text. Uploads and deletions are written between
frames, never inside `term.draw`; a picture no tab shows is deleted after the frame. The
terminal is asked for graphics in the same question as its background color, so starting has
no extra wait. An image file is a preview tab with no text tab beside it. `pictures = false`
turns it all off.

Built: **CSV and TSV** (`src/csv.rs`). `Language::Csv`/`Tsv` have no grammar: `highlight`
hands them to `csv::spans`, which colors field i with the i-th of six theme colors, quotes,
`""` and newlines inside quotes understood. Space m on such a file sets `App.csv_table` to the
path and revision; `ui::draw_table` draws `csv::render` instead of the text while the revision
is unchanged and vim is not in Insert, so moving uses the ordinary cursor (its record is
`Table::row_of`, its field `csv::column_at`) and any edit falls back to the text. The parsed
table is cached per path and revision.

Built: **Markdown colors**. tree-sitter-md is two grammars: the block grammar is Markdown's
slot, and the highlighter's injection callback (`syntax::injected`) gives each `inline` node
the inline grammar (`MARKDOWN_INLINE`) and each code fence the grammar its info string names.
Our own `MARKDOWN_INJECTIONS` adds `injection.include-children`, without which the inline
layer gets no ranges and colors nothing, and the block query loses its `(fenced_code_block)
@text.literal`, because the `@none` that undoes it inside the fence is not a highlight here.
The `text.*` names map to theme colors in `syntax::style`.

Built: **Makefiles**. tree-sitter-make gives colors and, through `MAKE_TAGS`, targets for Go to
Symbol. `syntax::make_rules` lists each runnable rule (first target; special, pattern and
`$(...)` targets left out) with its lines, blank lines after the recipe trimmed. Run Test
treats a target as a test: `testrun::command` gives `make -C <dir> [-f <file>] <target>`, so the
lens (`▶ Run` only, nothing to debug), Space t and `codeos test Makefile:<line>` share it.

Built: **test lenses** (`src/lens.rs`, setting `test_lens`, on by default). A dim
`▶ Run  ⏵ Debug` follows the header of each test, and `✓ passed` or `✗ failed` after a run
of that test until the file is edited. Tests are found by the Run Test detectors
(`rust_test`, `go_test`, `python_test`, `js_test`), one per `fn`/`func`/`def`/`it(` line,
cached per file revision; the lens of a Rust test sits on its `#[test]` attribute line. It is
drawn at the end of that line, not as a virtual line of its own: a row with no buffer line
would break the screen row to line mapping that scrolling, clicks, folds, wrapping and
reveal-cursor all share. A click puts the cursor on the test's declaration and runs the same
`run_test(Scope::Here)` or `start_debugging` as Space t and F5, so there is one path. The
buttons' areas are in `Layout.lens`; a result belongs to the `TestRun` that records the file
and revision it ran at, matched to the test by name.

Built: **snippets** (`src/snippet.rs`). Completion now tells servers it takes snippets,
and a snippet item goes in with its placeholders' text: `$1`, `${1:default}`, `${1|a,b|}`
(the first choice), nested placeholders, `\$` escapes, and the common `TM_` variables
(file name, directory, line; others are empty, and regex transforms keep the value as it is).
Lines after the first get the current line's indent and a tab becomes the file's indent
unit. The first tabstop is selected so typing replaces it (vim stays in Insert mode); `Tab`
and `⇧Tab` move between tabstops, and `$0` (or the end) is last and ends the snippet. A
tabstop used twice is a mirror: each copy gets a cursor, so the existing multi-cursor typing
edits both. The session lives on the Editor and every edit through `Editor::replace` moves
its ranges; text typed at a boundary two tabstops share belongs to the one being edited.
`Esc`, the cursor leaving the snippet, or a change the session did not see (undo, a
server's edits: the text length no longer matches) ends it. While the completion list is
open `Tab` still accepts. User snippets come from `snippets/<language id>.toml` in the
config folder (`[name]` with `prefix` and `body`), offered in completion as kind snippet,
also in files without a language server.

Built: **call hierarchy** (`src/calls.rs`). Show Call Hierarchy (`⇧⌥H`, vim `Space I`)
asks `textDocument/prepareCallHierarchy` at the cursor and shows the answer as a tree in the
picker (`Mode::CallHierarchy`), so it gets the preview pane, the picker's Normal mode and
its filter for free; the filter only hides rows and keeps the tree's order. Each row is the
caller (or callee) with the place of the call, so Enter lands on the call, not on the
function. A row's calls are asked for (`callHierarchy/incomingCalls` or `outgoingCalls`)
the first time it is expanded and kept after; Tab switches direction, keeps the roots and
drops the rest, and a generation number drops answers that arrive for the old tree. For
agents `codeos calls` walks the same answers to `--depth` (at most 3, each level one request
per row), through the per-project daemon like `refs`, and stops at a function already on
the path to the root, marked `(recursive)`; the `calls` MCP tool maps to it.

Fixed: **rust-analyzer and nested worktrees.** An agent's worktree inside the project
(`.claude/worktrees/x`, with its own `target/`) was read by rust-analyzer as part of the
project, so its "Roots Scanned" progress never ended. CodeOS waits for loading to end before
asking, so hover and the CLI queries answered nothing or hung. Starting rust-analyzer, CodeOS
now lists the repository's worktrees inside the project (`git worktree list`) and passes them
as `files.exclude`, in the initialize options and in its answer to `workspace/configuration`.

Built: **moves that keep imports working** (`src/mv.rs`). Rename / Move asks a running
server whose `fileOperations.willRename` filters match the path (an LSP glob, matched by
`mv::glob`) for `workspace/willRenameFiles`, applies the edits, moves the file, then sends
`didRenameFiles`. A server error still moves the file. rust-analyzer (files and folders) and
TypeScript 7's `tsc --lsp` offer it; gopls does not, and Go needs none. `codeos mv` does the
same from a `Session`, waiting for the server to load first (its capabilities arrive with
initialize), and the `move` MCP tool runs it in process, since it prints nothing.

Later for the debugger: expanding nested variables, watch expressions, conditional
breakpoints, breakpoints that follow inserted lines, attach to a running process.

### Python environment (`src/python.rs`, `src/pyenv.rs`)

One place answers "which Python runs in this project": `python::project_env(root)`. Order:
`[python] interpreter` in config.toml (applied at start by `config::apply_python`, for the
editor and every CLI command), the interpreter picked with Python: Select Interpreter (kept
per project in state.json under `python`), `$VIRTUAL_ENV`, `.venv`, `venv`, `python3`. A uv
project runs through `uv run` unless an interpreter was chosen. Tests, the debugger, the
language server, formatters, linters and the terminal ask it instead of guessing. The status
bar shows `Python 3.12.4 (.venv)`, or `Python (uv)` before `.venv` exists. The version is
asked from the interpreter once per path and cached in `App`, and the text is rebuilt at most
every 2 seconds, so drawing never runs a process. Choosing an interpreter stops the Python
language server (`restart_language_server`); `lsp_sync` starts it again and reopens its files.

### Later
- Split Editor: below as well as right, own cursor per split on the same tab
- Git: fetch on a timer, credentials prompts

## 6. Distribution

Same shape as terminal-files: a single binary installed by `install.sh` (prebuilt download
with SHA-256 check, or `--build` from source).

## 7. Decided

- Binary name: `codeos`
- Repo: public `feryadialoi/codeos` under MIT

Built: **semantic highlighting** (`src/semantic.rs`, setting `semantic_highlighting`, on by
default). initialize advertises `textDocument.semanticTokens` (full requests, relative format,
the standard type and modifier lists) and `Server::initialized` keeps the server's legend. For
the files on screen, `semantic_sync` asks `textDocument/semanticTokens/full` once the server has
the current revision and at most every 400 ms per file; `workspace/semanticTokens/refresh` asks
again. `decode` turns the relative integer array into char ranges (UTF-8 or UTF-16 units as the
server agreed), and `overlay` keeps only the kinds that add to the grammar: parameter
(`variable.parameter`), readonly variable and enumMember (`constant`), property, typeParameter
(`type`), namespace (`module`), macro (`function.macro`), plus an underline for the `mutable`
modifier. Functions, types and the rest stay tree-sitter's. The result lives in
`File::semantic` with the revision it was asked at; `render_line` applies it over the grammar's
style only while that revision is the current one, so an edit drops it until the next answer.
Turning the setting off clears it. A server without a legend (no `full` support) is never asked.

Built: **JS test runners by config, nested repositories, a short outline** (2026-12-06, from
a field report by an agent working in a pnpm project with vitest and Playwright). A JS/TS
test file goes to the runner whose config includes it (src/jsrunner.rs): vitest's
`include`/`exclude`, Playwright's `testDir`/`testMatch`; a file no config takes is skipped
rather than run with the wrong tool. The run goes through the project's package.json script
for that runner (`pnpm run test <file>`, `pnpm run test:e2e <file>`) when there is one, so an
env file loaded by dotenv or a build step comes along. vitest's "No test files found" counts
as no test ran, not a failure. MCP `verify` and `test` take `root`, a folder in the git
repository to use, for a session started above a nested repository or in a worktree; the
language-server half of verify finds the repository from the changed files. `codeos symbols`
prints an outline by default: declarations and the members of types and modules, with line
ranges, without import bindings, locals or object-literal keys (302 lines to 31 on a 735-line
TypeScript service); `--all` (MCP `all`) lists everything as before.

Built: **verify --related, and language server failures not counted** (2026-12-06, the same
field report's second round). `codeos verify --related` (MCP `related`) also runs the JS/TS
test files that import a changed source file, directly or through other source files
(src/related.rs: import, export from, import() and require() read from the text, resolved
relative to the importer or through tsconfig.json `paths` aliases, with `.js` imports of
`.ts` files). The files they reach the change through count as run, so their callers leave
the untested list. JS/TS test files of one runner now run in one command, so a project
script's build step (vite build before Playwright) happens once: in praja-ai a change to a
shared data module plans 2 runs for 36 related test files instead of 36 runs. A diagnostic
that is the language server failing (postgres-language-server's "Error decoding result:
failed to decode Protobuf message" on a valid ALTER TABLE, a panic, an internal error)
is listed as not checked instead of failing verify.

Tests that reach the code over HTTP import nothing from it, so `--related` also links a test
to the file routes its URL strings name ("/api/cases", `/api/subjek-pantauan/${id}/photos`):
files under a `routes` folder (TanStack `$param`, `index`, `route`, flat `a.b.ts`, `_pathless`;
SvelteKit `+page`/`+server`) or a Next.js `app`/`pages` folder (`[id]`, `[...rest]`, `page`,
`route`, `(group)`), the match with the fewest parameters winning. The import walk goes on
from the route file. In praja-ai a change to subjek-service.ts went from no related tests to
12 (subjek-pantauan, cases and praja-lapor integration tests, three e2e specs), run as 2
commands. Related tests are only those a runner's config includes.

The walk goes up the importers breadth first, each file once, up to 5 imports from the changed
file (it was one file between at first): a shared helper such as praja-ai's active.ts, used by
about ten services that routes import, is 3 imports from its tests. A change to it alone now
finds 46 related test files, run as 2 commands.

Built: **code an e2e test reaches is not untested, tests' writes listed, runs stopped whole**
(2026-12-06, the field report's third round). The same walk now runs on every verify, not only
with `--related`: without the flag only the changed test files count as tests, so nothing new
runs, but the page route a changed e2e spec opens and the changed files that route imports
count as run. In praja-ai a kartu-kuning change listed 6 untested callers (the page and its
download button) that the changed spec clicks. A function calling itself (a retry) is not
listed as its own untested caller. verify notes the tracked files the test run modified
(Playwright screenshots under docs/), so an agent checks them before `git add`; JSON
`written_by_tests`. A test run is stopped as a tree (src/proctree.rs): the processes under it
are found by parent links first, since Playwright starts its web servers in their own session,
outside the run's process group; then SIGTERM, 5 s, SIGKILL. The run is in its own group, so a
Ctrl-C or a closed terminal reaches codeos only: codeos catches SIGINT, SIGTERM and SIGHUP while
a run goes, stops the tree, then exits. Before, a SIGHUP to `codeos test` left the test and a
detached child running. The editor's test runs are stopped the same way.

Built: **diffs for reading** (2026-12-06, asked for as "like hunk.dev": red and green for
changes). Every diff CodeOS shows (Source Control, a commit, Compare with Branch, file
history, Review Agent Work, a pull request, the git picker previews, Space i) is drawn by
src/diffview.rs: a removed line on a red background, an added one on green, the code in its
file's syntax colors (each hunk's old side and new side highlighted as code), the words that
changed in a stronger shade (similar's diff over words and single punctuation; none when the
lines share too little), and old and new line numbers. At 160 columns or wider (hunk.dev's
default) the old code is on the left and the new on the right, a removed line beside the
added line it became, an empty side where a line has no partner; narrower, one column. `t`
in a diff tab (View: Diff Side by Side or One Column) switches. The tab's text stays the
unified diff, so staging, accepting, comments and Enter read it as before; side by side the
cursor rests on one line per row (the added one of a pair), so j and k move a row at a time.
A .patch file opened from disk is still edited as text.

Changed (2026-12-29, "i dont like to see so many symbol there", with JetBrains' diff as the
model; `specs/diff-view.md`): git's symbols are gone from every diff. A file's header lines are
one row (path, what happened in words, the change the cursor is in), `@@` is "7 unchanged
lines, in fn draw", and colors say the rest: green came, blue changed, gray went. `+` and `-`
show only where `COLORTERM` does not promise true color. The tab's text is still git's diff;
`src/diffview.rs` maps its lines to rows, so a `@@` line at a file's top, or with nothing left
out before it, has no row. Enter on unchanged lines puts them into the hunk below as context,
read from the old file's blob, so the text stays a patch and `s` still stages one hunk. A
review does not open them: its hunks are known by their lines, and it leaves decided hunks out.
F7 and Shift+F7 go between changes, not hunks. Lists of files use words for M, A and U.

Built: **worktrees** (2026-12-29, JetBrains' Worktrees tab as the model; `specs/worktrees.md`,
`src/worktrees.rs`). A picker lists them at once; what each holds takes a `git status`, so it
follows from a thread. Opening one replaces the process (`exec` after the editor has shut
down) rather than changing the folder of a running editor, whose language servers, watcher,
terminals and git state all belong to one folder. Deleting runs `git worktree remove` without
`--force` and is refused for whatever git could not bring back.

Built: **Source Control as a tree** (2026-12-06). The changed files show under their folders
in each section (MERGE CHANGES, STAGED, CHANGES), folders before files, by name; a folder
holding only one folder shares its row (`src/git`). `h`/`l` and Enter close and open a
folder, `h` on a file goes to its folder, a click on a folder opens or closes it, and `s`
on a folder stages or unstages every file in it (`git add` or `git restore --staged` of the
folder; a folder with files in a merge is refused, those are resolved one by one). "Source
Control: View as Tree or List" switches to the flat list; that choice and the diff layout
picked with `t` are kept in state.json. Commit and Stage All read the whole list, so a closed
folder hides nothing from them. Enter in a Source Control diff opens the file at the line
under the cursor, as it does in a commit diff.

Fixed (2026-12-06): Source Control follows changes made outside the editor, from the file
watcher as the Explorer does, not on a timer: a change in the project's folders, or to git's
index (staging, a commit or a checkout in a terminal; the index's folder is watched too, and
only the index file counts there), reads Source Control again. Status is read with
`--no-optional-locks`, so reading it does not rewrite the index and start another read.
Before, the list changed only when opened or acted on. It also
asks git for each file of a new folder (`-uall`, as VS Code does), so the tree shows them
instead of the folder as one row. The same watcher events now drive all of git's status (the
gutter marks and the Explorer's letters too, Source Control open or not), counting HEAD as
well as the index inside .git; the 2 second status timer and its after-save nudge are gone,
so CodeOS runs no git command while nothing changes.

Built (2026-12-06, from the praja-ai session's second field report): **verify output for a
shared component**. Untested callers are grouped by changed function: `PageHeader (path:line):
24 not reached, 12 reached`, then the first 5 callers and `... 19 more`. The reached count comes
from the server half, which now counts each function's callers in files the tests ran. When the
20 function cap is hit, the functions not examined are named. The Tests section names each test
run on its own line; the source files the tests reached (imported, or a page an e2e test opens)
are counted as run for the callers but kept out of that list, as a count. `--verbose` (MCP
`verbose`) lists the changed files counted, the reached files and every caller. JSON adds
`reached_files`, `reached_callers` and `not_examined`.
