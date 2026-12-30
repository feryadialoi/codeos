# 1. Getting started

In this tutorial you install CodeOS, open a project, learn the two key modes, and change a setting.

## 1. Install CodeOS

Run the install script in a terminal (macOS or Linux):

```sh
curl -fsSL https://raw.githubusercontent.com/feryadialoi/codeos/main/install.sh | sh
```

The script puts a prebuilt binary in `~/.local/bin/codeos` and checks it against its SHA-256 sum. It also writes `~/.config/codeos/config.toml` with every setting commented out at its default.

Some options for the script (pass them after `sh -s --`):

| Option | Does |
|---|---|
| `--build` | Build from source with cargo |
| `--dir DIR` | Install into DIR (or set `CODEOS_INSTALL_DIR`) |
| `--no-skill` | Leave out the agent skills |
| `--no-mcp` | Do not register the MCP server |

Check the install:

```sh
codeos --version
```

You see a line such as `codeos 0.4.51`.

## 2. Open a project or a file

```sh
codeos              # the current folder as the project
codeos ~/work/api   # another folder
codeos src/main.rs  # open a file
```

With no file open you see the welcome screen. It lists one-letter commands: `p` Go to File, `c` All Commands, `n` New File, `e` Focus Explorer, `b` Toggle Explorer, `?` the keys overlay, `q` Quit.

Press `p` and type part of a file name. Press `Enter` to open it.

## 3. Choose a key mode

CodeOS has two key modes. Vim mode is the default.

**Vim mode** (`mode = "vim"`): vim's Normal, Insert and Visual modes. Every command is also on `Space` (the leader key), `g` or `z`, so no `Cmd` or `Ctrl` key is needed. This matters in terminals such as Rex and iTerm2, which keep `Cmd` and some `Ctrl` keys for themselves. The tutorials show these plain keys for vim mode.

1. Press `i` and type some text.
2. Press `Esc` to go back to Normal mode.
3. Press `Space w` to save.
4. Press `Space q` to close the editor. `:w`, `:q` and `:wq` also work. `Space Q` quits CodeOS. If files have unsaved changes it asks once for all of them: press it again to quit without saving, or type `:wqa` to save them all and quit.

**Default mode** (`mode = "default"`): VS Code style keys, no modes. You type at once.

1. Type some text.
2. Press `Cmd+S` (or `Ctrl+S`) to save.
3. Press `Cmd+W` (or `Ctrl+W`) to close the editor.

`Cmd` keys need a terminal that sends them with the kitty keyboard protocol (kitty, Ghostty, WezTerm). Every `Cmd` key also works with `Ctrl`. On a Mac, `Alt` in these tutorials is the `Option` key.

To switch modes:

- Open All Commands and run **Vim Mode: Toggle**, or
- set `mode` in `config.toml` (see section 6), or
- change Keys in Settings (see section 5).

In vim mode, Insert mode is the ordinary editor, so `Cmd+C`, `Cmd+V` and `Cmd+D` work there too.

## 4. Use All Commands

All Commands lists every command with its key.

1. Press `Space Space` (vim) or `Cmd+Shift+P` / `Ctrl+Shift+P` / `F1` (default).
2. Type part of a command name, for example `theme`.
3. Use `↑` `↓` to choose and `Enter` to run it.

When you do not know a key, look for the command here. The tutorials name commands in **bold** so you can find them in All Commands.

## 5. See every key with the keys overlay

1. Press `?` in vim Normal mode (or `Space ?`). In default mode press `F10`.
2. You see every key. The sections for where you are (editor, Explorer, a picker) come first.
3. Type to filter the list. Press `Esc` or `F10` to close it.

`Space K` (**Help: Keymaps...**) opens the same keys as a picker. `Enter` runs the selected one.

## 6. Change settings

Settings live in `~/.config/codeos` (or `$XDG_CONFIG_HOME/codeos`).

**From inside CodeOS:**

1. Press `Space ,` (vim) or `Cmd+,` / `Ctrl+,` (default), or run **Preferences: Settings** in All Commands.
2. Move to a setting (theme, keys, format on save, word wrap, inlay hints, sticky scroll, test lenses, icons).
3. Press `Enter` to change it. CodeOS saves the line to `config.toml` for you.

**By editing `config.toml`:**

Open `~/.config/codeos/config.toml`. Each setting is commented out at its default, with a line on what it does. Remove the `# ` in front of a setting and change its value:

```toml
mode = "default"        # VS Code style keys
theme = "one-dark"      # a bundled theme or your own theme's name
wrap = true             # long lines wrap
relative_numbers = true # line numbers count from the cursor's line
format_on_save = true   # Save formats the file first
icons = "none"          # when the terminal font has no Nerd Font glyphs
```

Changes in the file apply the next time CodeOS starts. Settings changed from inside CodeOS (most of them) apply while it runs.

Two commands help with the file:

```sh
codeos config check     # reports a mistake in config.toml (and init.lua) with its line
codeos config default   # prints config.toml as CodeOS ships it
```

Other files in the same folder: `keybindings.toml` for your own keys, `init.lua` for Lua scripting, `themes/<name>.toml` for your own themes, and `snippets/<language>.toml` for your own snippets. See [Windows, terminal and look](04-windows-terminal-and-look.md) and [Editing](02-editing.md).

## 7. Install language servers

Language servers give completion, Go to Definition and diagnostics.

```sh
codeos lsp install rust   # install one
codeos lsp status         # see which are there
```

See [Code intelligence](05-code-intelligence.md) for what they do.

## 8. Update CodeOS

```sh
codeos update --check   # only says whether a newer release exists
codeos update           # installs the latest release when it is newer than yours
```

`codeos update` also brings an older `config.toml` up to the current file. Your settings stay, and the old file is kept as `config.toml.bak`.

To remove CodeOS, run `codeos uninstall`. It lists what it removes and asks first. Your settings stay unless you add `--purge`.

## Next

- [Editing](02-editing.md): multi-cursor, selections, surround, snippets, undo.
- [Navigation and search](03-navigation-and-search.md): files, symbols, find, jumps, scrolling.
- [Windows, terminal and look](04-windows-terminal-and-look.md): splits, Explorer, terminal, themes.

## Keys in this tutorial

| Does | Vim mode | Default mode |
|---|---|---|
| Go to File | `Space p` | `Cmd+P` / `Ctrl+P` |
| All Commands | `Space Space` | `Cmd+Shift+P` / `Ctrl+Shift+P`, `F1` |
| Keys overlay | `?`, `Space ?` | `F10` |
| Keymaps picker | `Space K` | All Commands: **Help: Keymaps...** |
| Type, back to Normal | `i`, `Esc` | (always typing) |
| Save | `Space w`, `:w` | `Cmd+S` / `Ctrl+S` |
| Close Editor | `Space q`, `:q` | `Cmd+W` / `Ctrl+W` |
| Settings | `Space ,` | `Cmd+,` / `Ctrl+,` |
| Switch key mode | All Commands: **Vim Mode: Toggle** | All Commands: **Vim Mode: Toggle** |
