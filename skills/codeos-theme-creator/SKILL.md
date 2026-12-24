---
name: codeos-theme-creator
description: Create or change a color theme for the CodeOS editor as a theme file (~/.config/codeos/themes/<name>.toml) with the codeos theme CLI. Use when someone asks for a CodeOS theme, wants CodeOS to match a color scheme, terminal theme or brand palette, or wants to adjust colors such as the selection, comments or background in CodeOS.
---

# Making a CodeOS color theme

A CodeOS theme is one TOML file in `~/.config/codeos/themes/` (or
`$XDG_CONFIG_HOME/codeos/themes/`). The file name is the theme's name. It shows up in
Color Theme next to the bundled themes, and that list reads the folder each time it opens,
so the person never needs to restart.

## Steps

1. **Start from a full file.** Write one with every key filled in from the bundled theme
   closest to what is wanted:
   ```sh
   codeos theme new <name> --from <base>
   ```
   The bundled bases are `one-dark` (the default), `gruvbox-dark`, `gruvbox-light`,
   `jetbrains-dark`, `jetbrains-light`, `darcula`, `dark` and `light`. Pick a dark or light base to match the target. `dark` and `light` have no
   palette or syntax colors of their own; they follow the terminal's. The command prints the
   file's path. Never overwrite an existing theme file without asking.
2. **Edit the colors** in that file. Change only values; keep the keys and the structure.
3. **Check it** after every edit, and fix whatever it reports:
   ```sh
   codeos theme check <name>
   ```
   It prints `<path>: ok` with exit code 0, or the key that is wrong and why (an unknown key,
   a value that is not a color, a list with the wrong length).
4. **Hand it over.** Tell the person to open Color Theme with `Space C` in vim mode (or
   "Preferences: Color Theme" in the Command Palette). Moving through the list shows each
   theme live, Enter keeps it and saves `theme = "<name>"` to config.toml, and Esc puts the
   old theme back. Don't edit their config.toml yourself unless they ask.

`codeos theme list` shows every theme and reports broken files. `codeos theme path` prints
the folder.

## The file

Colors are `"#rrggbb"`, a terminal color name (`black`, `red`, `green`, `yellow`, `blue`,
`magenta`, `cyan`, `gray`, `darkgray`, `lightred`, `lightgreen`, `lightyellow`,
`lightblue`, `lightmagenta`, `lightcyan`, `white`, `reset`), or a 256-color index `0` to
`255`. Use `#rrggbb` for a real theme. Any key left out keeps the `base` theme's color.

| Key | What it colors |
|---|---|
| `base` | the bundled theme to start from |
| `accent` | focus, links, the prompt marker |
| `selection` | selected text |
| `row` | the cursor's line, the picked row in lists |
| `strong` | titles, the active tab, the cursor's line number |
| `exec` | the line the debugger stopped on |
| `guides` | indent guides, 6 colors, one per depth |
| `conflict` | merge conflicts: 3 pairs `[plain, with the cursor]` for yours, the base, theirs |
| `[palette]` `background`, `foreground` | the editor's background and text |
| `[palette]` `ansi` | 16 colors: black red green yellow blue magenta cyan white, then the 8 bright ones |
| `[syntax]` | `keyword function macros types string escape comment number property attribute tag module parameter` |

Everything CodeOS draws with a named color (errors in red, git additions in green, the
file tree, the status line) goes through `[palette].ansi`, so those 16 colors set most of
the screen. `comment` is drawn italic.

## Getting it right

- **Contrast.** `codeos theme check` warns when a color is hard to read: `foreground` under
  4.5:1 on the background, the selection or the cursor row; a syntax color under 3:1;
  `comment` under 2:1. Fix every warning unless the person asked for that exact color (then
  say so). Aim higher than the minimum for `foreground`. `selection`, `row` and `exec` sit behind text,
  so keep them close to `background` (a small step in lightness), never so bright that text
  on them gets hard to read. `row` must differ from `background` but stay quieter than
  `selection`.
- **Light themes** need dark text and syntax colors, and `ansi` 0 (black) and 15 (white)
  still have to work as text: start from `gruvbox-light`.
- **Matching an existing scheme** (a terminal theme, an editor theme the person names, a
  brand palette): take its published hex values, map its 16 terminal colors to `ansi` in
  order, its background and foreground to `[palette]`, and its syntax roles to `[syntax]`.
  Say which values you could not find and what you chose instead.
- **Keep the guides and conflict colors muted**: they are background shades. Derive them
  from the palette's hues at low lightness for a dark theme, high for a light one.
- `transparent = true` in config.toml leaves the background to the terminal; the rest of
  the theme still applies.

## Reporting

Give the file's path, the `codeos theme check` result, and how to pick it (`Space C`). Name
any color you guessed rather than took from a source.
