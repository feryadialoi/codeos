# 4. Windows, terminal and look

In this tutorial you split the editor, work in the Explorer and the terminal panel, focus on one file, change the theme and other parts of the look, and add your own keys and Lua.

## 1. Split the editor

1. Open a file.
2. Press `Space \` (vim) or `Ctrl+\` / `Cmd+\` (default). You see a second split to the right.
3. Move between splits with `Space l` and `Space h` (vim) or `F6` and `Shift+F6` (default).
4. `Ctrl+H` and `Ctrl+L` move left and right across the Explorer and each split, in both modes. In vim mode `Space o` goes to the Explorer and back.
5. Close the current split with `Space c` (vim), or run **View: Close Split**.

To split and open a file in one step (vim), type `:vs src/lib.rs` or `:sp src/lib.rs`. The path is from the project folder.

## 2. Use vim's window commands

Split, move and close have Space keys (section 1). For the other window commands, press `gw` and then one key. vim's `Ctrl+W` and all its keys work too.

| Keys | Does |
|---|---|
| `gw w` | Next window, wrapping (the Explorer when shown) |
| `gw o` | Close the other splits |
| `gw m` | Maximize the split; again restores the others |
| `gw j` | Into the test results panel below (`Esc` comes back) |

## 3. Work in the Explorer

1. Press `Space e` (vim) or `Cmd+B` / `Ctrl+B` (default) to show or hide the Explorer.
2. Press `Space o` (vim) or `Cmd+Shift+E` / `Ctrl+Shift+E` (default) to move the focus to the Explorer. `Space o` again goes back to the file.
3. Move and open files:

| Key | Does |
|---|---|
| `j` `k`, `↑` `↓` | Move |
| `h` `l`, `←` `→` | Collapse / expand a folder (`l` opens a file) |
| `Enter` | Open the file, or open / close the folder |
| `g` `G`, `Home` `End` | First / last entry |
| `a` | New file (end the name with `/` for a folder) |
| `r` | Rename or move (updates Rust `mod` lines and TS/JS imports) |
| `d` | Move to Trash (press `d` twice) |
| `Esc` | Back to the editor |

To resize the Explorer, drag its right border, or run **View: Widen Explorer** and **View: Narrow Explorer**. The width is remembered.

## 4. Scroll the Explorer sideways

Deep folders and long file names can be cut off at the Explorer's right edge.

1. Focus the Explorer and select a row with a long name. The panel scrolls on its own so the selected name shows whole.
2. Press `zl` to move the panel right by half its width, and `zh` to move it back.
3. With the mouse over the Explorer, swipe sideways on a trackpad or hold `Shift` and turn the wheel.

The editor scrolls sideways in the same way. See [Navigation and search](03-navigation-and-search.md).

## 5. Use the terminal panel

1. Press `Space j` (vim) or ``Ctrl+` `` / `Cmd+J` (default). The terminal panel opens at the bottom and takes the focus.
2. Run a command, for example `ls`.
3. Press `Esc` to go back to the editor. The panel stays open. (While a program such as vim or fzf runs in the terminal, `Esc` goes to that program.)
4. Press `Space j` (or ``Ctrl+` ``) again to hide the panel. The shell keeps running.

Tabs in the panel:

| Does | Key |
|---|---|
| New terminal in a new tab | ``Ctrl+Shift+` ``, or click `+` |
| Switch tab | `Ctrl+PgDn`, `Ctrl+PgUp`, or a click |
| Close a tab | type `exit`, or run **Terminal: Kill the Active Terminal** |

## 6. Focus on one file: Zen and maximize

**Zen mode:**

1. Press `Space Z` (vim), or run **View: Zen Mode**.
2. You see the file alone: no Explorer, tabs, status bar, line numbers or breadcrumbs. The text is centered at `zen_width` columns (100 by default).
3. Press `Space Z` again to leave. Opening a panel also ends Zen mode.

**Maximize a split:**

1. With two or more splits open, press `gw m` (vim), or run **View: Maximize Split**.
2. The focused split fills the editor area.
3. Run it again to bring the other splits back as they were.

## 7. Change the color theme

1. Press `Space C` (vim), or run **Preferences: Color Theme...**.
2. Move through the list. Each theme shows at once.
3. Press `Enter` to keep it, or `Esc` to go back.

Bundled themes: `dark` and `light` (they follow the terminal's own colors), `one-dark`, `gruvbox-dark`, `gruvbox-light`, `jetbrains-dark`, `jetbrains-light`, `darcula`. `auto` (the default) picks dark or light from the terminal's background. Set one in `config.toml` with `theme = "one-dark"`. With `transparent = true`, the bundled themes leave the background to the terminal.

### The rich UI

CodeOS has two UI styles. `simple` (the default) is the lightweight one: panels are cards with a border. `rich` has no borders: a panel is a slightly different shade of the background, and a pop-up is a stronger shade that ends in a line of the accent color.

1. Open All Commands (`Space Space` in vim) and run **View: Toggle Rich UI**. It switches at once and is saved.
2. Run it again to go back.

It is also **UI style** in Preferences: Settings, and `ui = "rich"` in `config.toml`. The rich UI needs a true color terminal that tells its background color, or a theme with its own background such as `one-dark`; otherwise the cards stay and CodeOS says why.

## 8. Make your own theme

1. Create a theme file with every key filled in:

   ```sh
   codeos theme new ocean --from one-dark
   ```

2. Edit `~/.config/codeos/themes/ocean.toml`. It starts from a base theme, and you change only what you set:

   ```toml
   base = "one-dark"
   accent = "#00d7ff"

   [syntax]
   keyword = "#c678dd"
   comment = "#7f848e"
   ```

3. Check it for mistakes and colors that are hard to read:

   ```sh
   codeos theme check ocean
   codeos theme list
   ```

4. Open Color Theme (`Space C`). Your theme is in the list.

An agent can make a theme for you with the `codeos-theme-creator` skill.

## 9. Word wrap

Press `Space z` (vim) or `Alt+Z` (default) to wrap long lines at the edge of the editor. Press it again to turn wrap off. To start with wrap on, set `wrap = true` in `config.toml`.

## 10. Icons

The Explorer and tabs show file icons from Nerd Fonts. If you see boxes or question marks instead, your terminal font has no Nerd Font glyphs. Set this in `config.toml`, or change Icons in Settings:

```toml
icons = "none"
```

## 11. Change keys with keybindings.toml

Create `~/.config/codeos/keybindings.toml`. Each line binds a key to an action id. The action ids are in [src/keymap.rs](../../src/keymap.rs).

```toml
[bindings]
"cmd+k" = "file.save"
"ctrl+e" = "explorer.focus"
"cmd+d" = "none"          # unbind a key
```

Key names use `cmd`, `ctrl`, `alt` and `shift` joined with `+`. `"none"` removes a binding. To map vim keys such as `<leader>tt`, use `init.lua` (next section).

## 12. Script CodeOS with init.lua

Create `~/.config/codeos/init.lua`:

```lua
codeos.keymap("n", "<leader>tt", "view.toggleTerminal", { desc = "Terminal" })
codeos.keymap("n", "gh", function() codeos.notify(codeos.buf.path() or "no file") end)
codeos.keymap("i", "<C-d>", function() codeos.insert(os.date("%Y-%m-%d")) end)
codeos.command("Make", function(args) codeos.run("make " .. args) end)
codeos.on("save", function(path) codeos.notify("saved " .. path) end)
codeos.opt.relative_numbers = true
```

What each part does:

| Call | Does |
|---|---|
| `codeos.keymap(mode, keys, target, {desc=})` | Mode `"n"`, `"i"`, `"v"`, or `""` for default keys. Keys in vim notation (`<leader>` is Space). Target is an action id, a `":command"`, or a function |
| `codeos.command(Name, fn)` | `:Name args` calls `fn(args)` |
| `codeos.on("save" \| "open" \| "start", fn)` | Run `fn` on that event |
| `codeos.run(cmd)` | Run a shell command; its output shows in Test Results |
| `codeos.insert`, `codeos.notify`, `codeos.action(id)` | Insert text, show a message, run an action |
| `codeos.buf.path()`, `.text()`, `.line(n)`, `.cursor()` | Read the current file |
| `codeos.opt.theme`, `.wrap`, `.relative_numbers`, `.format_on_save`, `.transparent`, `.inlay_hints` | Settings |

After you edit the file:

1. Type `:source` to load it again.
2. Type `:lua codeos.notify("hi")` to run one line.
3. Run `codeos config check` in a shell. It reports errors with their line.

## Keys in this tutorial

| Does | Vim mode | Default mode |
|---|---|---|
| Split Editor | `Space \` | `Ctrl+\` / `Cmd+\` |
| Next, previous split | `Space l`, `Space h` | `F6`, `Shift+F6` |
| Focus left, right | `Ctrl+H`, `Ctrl+L` | `Ctrl+H`, `Ctrl+L` |
| Close Split | `Space c` | **View: Close Split** |
| Close other splits | `gw o` | |
| Show/Hide Explorer | `Space e` | `Cmd+B` / `Ctrl+B` |
| Focus Explorer | `Space o` | `Cmd+Shift+E` / `Ctrl+Shift+E` |
| Explorer sideways | `zh`, `zl`, sideways swipe, `Shift`+wheel | same |
| Terminal panel | `Space j` | ``Ctrl+` `` / `Cmd+J` |
| New terminal tab | ``Ctrl+Shift+` `` | ``Ctrl+Shift+` `` |
| Switch terminal tab | `Ctrl+PgDn`, `Ctrl+PgUp` | same |
| Zen Mode | `Space Z` | **View: Zen Mode** |
| Maximize Split | `gw m` | **View: Maximize Split** |
| Color Theme | `Space C` | **Preferences: Color Theme...** |
| Word wrap | `Space z` | `Alt+Z` |
| Reload init.lua, run a line of Lua | `:source`, `:lua <code>` | |
