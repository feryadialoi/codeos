# 3. Navigation and search

In this tutorial you open files and symbols by name, search a file and the project, replace text, move through jumps and folds, and scroll up, down and sideways.

## 1. Open a file with Go to File

1. Press `Space p` (vim) or `Cmd+P` / `Ctrl+P` (default).
2. Type part of the file's name. The match is fuzzy and files in `.gitignore` are left out.
3. Move with `↑` `↓` (or `Ctrl+j` `Ctrl+k`, also `Ctrl+n` `Ctrl+p`). The preview shows the file.
4. Press `Enter` to open it.

Two shortcuts inside Go to File:

| Type | Does |
|---|---|
| `@` then a name | Jump to a symbol in the current file |
| `:` then a number | Go to that line (`12`, or `12:5` for a column) |

In vim mode, press `Esc` in a picker to give it a Normal mode: `j` `k` `gg` `G` move, `Enter` opens, `i` types again, `Esc` or `q` closes.

Related pickers:

| Picker | Vim mode | Default mode |
|---|---|---|
| Go to Open Editor | `Space b` | All Commands: **Go to Open Editor...** |
| Open Recent (files from any project) | `Space O` | `Ctrl+R` |

## 2. Go to a symbol in the file

1. Press `Space s` (vim) or `Cmd+Shift+O` / `Ctrl+Shift+O` (default).
2. Type part of a function, type or method name.
3. Press `Enter` to jump. `Esc` closes the picker and puts the cursor back.

## 3. Go to a line

- Vim: type `:` then the line number, then `Enter`. Or `Space g`.
- Default: press `Ctrl+G` and type the number.

## 4. Find in the file

1. Press `Space f` or `/` (vim), or `Cmd+F` / `Ctrl+F` (default).
2. Type the text. Matches are marked.
3. Press `Enter` for the next match, `Shift+Enter` for the one before.
4. After the search closes, `n` and `N` (vim) or `Cmd+G` / `F3` and `Shift+F3` (default) move to the next and previous match.

In vim, `*` and `#` find the word under the cursor, forward and back.

## 5. Replace in the file

1. Press `Space R` (vim) or `Cmd+Alt+F` / `Ctrl+Alt+F` (default).
2. Type what to find and press `Enter`.
3. Type the replacement.
4. Press `Enter` to replace one match, or `Alt+Enter` to replace all.

Vim users can also use `:s/old/new/` and `:%s/old/new/g`.

## 6. Find in the project

1. Press `Space F` (vim) or `Cmd+Shift+F` / `Ctrl+Shift+F` (default).
2. Type the text. You see the matches grouped under each file (name, folder, count), with line numbers.
3. Press `Enter` on a match to open the file there.

Press `Ctrl+Q` in this picker to send its places to the quickfix list. Step through it with `]q` and `[q`.

## 7. Replace in the project

1. Press `Space H` (vim) or `Cmd+Shift+H` / `Ctrl+Shift+H` (default).
2. Type the search text and press `Enter`.
3. Type the replacement and press `Enter`. You see how many matches will change.
4. Press `Enter` again to replace them.

## 8. Resume the last picker

Press `Space ;` (vim), or run **Resume Last Picker** in All Commands. The last picker opens again with its query and selection as you left them. This is useful after you open one result of Find in Project and want the next one.

## 9. Show the Outline

1. Press `Space E` (vim), or run **View: Outline** in All Commands.
2. You see the file's symbols beside the editor. The one at the cursor is marked, and the Outline follows the cursor.
3. In the Outline:

| Key | Does |
|---|---|
| `j` `k` `g` `G` | Move |
| `Enter`, click | Go to the symbol |
| `za` `h` `l` | Fold or unfold a symbol's children |
| `Esc` | Back to the file |
| `q` | Hide the Outline |

## 10. Use the breadcrumbs

The bar over the text shows the path and the symbols around the cursor, for example `api › api.go › Handler › POST /tasks`.

1. Click a folder part. You see the files in that folder.
2. Click a symbol part. You see the symbols beside it.
3. Choose one to open it.

Turn the bar off with `breadcrumbs = false` in `config.toml`.

## 11. Sticky scroll

Scroll down inside a long function. Its header (and the impl or class it is in) stays pinned at the top of the editor. Turn this off with `sticky_scroll = false` in `config.toml` or in Settings.

## 12. Fold code

| Does | Vim mode | Default mode |
|---|---|---|
| Toggle the fold at the cursor | `za` | |
| Fold, unfold | `zc`, `zo` | `Cmd+Alt+[`, `Cmd+Alt+]` (`Ctrl+Shift+[`, `Ctrl+Shift+]`) |
| Fold all, unfold all | `zM`, `zR` | All Commands: **Fold All**, **Unfold All** |

With the mouse: the gutter has, from left to right, the fold arrow, the line number, the sign (`●` a breakpoint, `▶` the line the debugger stopped on) and the git bar. A line that opens a region shows a dim `▾`. Click it to fold the region; the line then shows `▸`, and a click on it unfolds. A click on the number sets or clears a breakpoint, so a folded line can have one too.

## 13. Go back with the jump list

Big moves (`G`, `%`, `n`, marks, `H` `M` `L` and more) are saved in a jump list, across files. These keys are vim mode keys.

1. Press `gg` to go to the top of the file, then `G` to go to the bottom.
2. Press `Shift+Tab`. You are back at the top.
3. Press `Tab`. You are at the bottom again.

`Ctrl+o` and `Ctrl+i` do the same, as in vim.

Other ways back:

| Keys | Does |
|---|---|
| ``` `` ``` | Back to the spot before the last jump |
| `g;` `g,` | Previous / next change |
| `]]` `[[` | Next / previous function or type |
| All Commands: **Go to Jump List...** | The jump list as a picker with a preview |

## 14. Scroll up and down

| Keys (vim) | Does |
|---|---|
| `zj` `zk` | Half a page down / up (a count goes further: `2zj` is a page) |
| `zz` `zt` `zb` | Put the cursor's line in the middle / at the top / at the bottom |

vim's `Ctrl+d` `Ctrl+u`, `Ctrl+f` (a page down) and `Ctrl+e` `Ctrl+y` (one line) work too. In default mode use `PgUp` `PgDn` and the mouse wheel.

## 15. Scroll sideways

When word wrap is off, long lines go past the right edge. You can scroll the view sideways without moving the cursor.

1. Open a file with a long line. Make sure word wrap is off (`Space z` or `Alt+Z` toggles it).
2. Press `zl` (vim). The view moves right by half its width.
3. Press `zh`. The view moves back left. `zL` and `zH` do the same as `zl` and `zh`.
4. With the mouse: swipe sideways on a trackpad, or hold `Shift` and turn the wheel. The view moves 4 columns at a time. This works in both key modes, over any split.

The view stops at the end of the longest line on screen. The cursor stays where it is. With word wrap on, nothing scrolls sideways.

The Explorer scrolls sideways in the same way. See [Windows, terminal and look](04-windows-terminal-and-look.md).

## Keys in this tutorial

| Does | Vim mode | Default mode |
|---|---|---|
| Go to File | `Space p` | `Cmd+P` / `Ctrl+P` |
| Go to Symbol in File | `Space s`, `@` in Go to File | `Cmd+Shift+O` / `Ctrl+Shift+O` |
| Go to Line | `:` number, `Space g` | `Ctrl+G` |
| Go to Open Editor | `Space b` | **Go to Open Editor...** |
| Open Recent | `Space O` | `Ctrl+R` |
| Find in File | `Space f`, `/` | `Cmd+F` / `Ctrl+F` |
| Next, previous match | `n`, `N` | `Cmd+G` / `F3`, `Shift+F3` |
| Replace in File | `Space R` | `Cmd+Alt+F` / `Ctrl+Alt+F` |
| Find in Project | `Space F` | `Cmd+Shift+F` / `Ctrl+Shift+F` |
| Replace in Project | `Space H` | `Cmd+Shift+H` / `Ctrl+Shift+H` |
| Resume Last Picker | `Space ;` | **Resume Last Picker** |
| Outline | `Space E` | **View: Outline** |
| Fold, unfold | `zc`, `zo`, `za` | `Cmd+Alt+[`, `Cmd+Alt+]` |
| Fold all, unfold all | `zM`, `zR` | **Fold All**, **Unfold All** |
| Jump back, forward | `Shift+Tab`, `Tab` | **Go to Jump List...** |
| Scroll half a page | `zj`, `zk` | `PgDn`, `PgUp` (a full page) |
| Scroll sideways | `zh` `zl` (`zH` `zL`), sideways swipe, `Shift`+wheel | sideways swipe, `Shift`+wheel |
