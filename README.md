# CodeOS

A code editor for the terminal, written in Rust.

CodeOS works the way VS Code and IntelliJ do: typing types, `⌘C` copies, `⌘P` finds a file,
`⌘⇧P` finds any command. It runs in any terminal and over SSH.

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
- Syntax highlighting with tree-sitter: Rust, Go, Python, JavaScript, TypeScript, TSX, JSON, Shell
- File icons from Nerd Fonts, colored per language
- Go to File (fuzzy, respects `.gitignore`), Go to Symbol, Command Palette, Go to Line,
  Find in File
- Multi-cursor editing and syntax-aware Expand Selection
- Copy, Cut and Paste on the system clipboard (OSC 52 over SSH); with nothing selected they
  take the whole line
- Undo and Redo, Move Line, Duplicate Line, Delete Line, Toggle Comment, Indent and Outdent
- Auto-indent on Enter, indent guides, mouse clicks, drag to select and wheel scrolling
- Every key can be remapped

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

`⌘` keys need a terminal that sends them to programs through the kitty keyboard protocol
(kitty, Ghostty, WezTerm). Every `⌘` key also works with `Ctrl` (`Ctrl+P`, `Ctrl+S`, ...),
and the Command Palette shows the keys that work in your terminal.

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
```

## Design

See [DESIGN.md](DESIGN.md) for the principles, naming and the plan.

## License

MIT
