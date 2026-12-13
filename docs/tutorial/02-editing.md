# 2. Editing

In this tutorial you edit with several cursors, grow a selection by syntax, wrap text in brackets and quotes, use snippets, and walk the undo history.

Open any source file to follow along. See [Getting started](01-getting-started.md) for the two key modes. The vim keys here need no Cmd or Ctrl. On a Mac, `Alt` is the `Option` key.

## 1. Add a cursor at the next match

1. Put the cursor on a word, for example a variable name.
2. Press `gn` (vim Normal mode). The word is selected.
3. Press `gn` again. The next match of the word gets a selection and a cursor too.
4. Press `c`, type a new name, press `Esc`. You see the text change at every cursor.

In default mode the key is `Cmd+D` or `Ctrl+D`, and you type the new name straight away.

## 2. Add a cursor above or below

1. Press `gj` (vim Normal mode). A second cursor appears on the line below.
2. Press `gj` again for more lines, or put a count first: `3gj` adds three. `gk` adds one above.
3. Press `A`, type `;`, press `Esc`. Every line with a cursor ends in `;`.

In default mode the keys are `Ctrl+Alt+↓` and `Ctrl+Alt+↑`. `Cmd+Alt+↓` and `Cmd+Alt+↑` work too, but Rex keeps them for itself.

## 3. Use several cursors in vim Normal mode

With several cursors (from `gn`, `gj` or `gk`), vim Normal mode keys act at every cursor:

| Keys | At every cursor |
|---|---|
| `i` `a` `I` `A` | Start typing |
| `c` `s` | Change the selection |
| `d` `x` | Delete |
| `y` | Copy |
| `p` `P` | Paste |
| `h` `j` `k` `l` `w` `b` `0` `^` `$` | Move |

Try it:

1. Press `gn` three times on a word that appears three times.
2. Press `c`, type a new word, press `Esc`. The cursors stay after `Esc`.
3. Press `A`, type `;`, press `Esc`. Every line with a cursor ends in `;`.
4. Press `Esc` again. You are back to one cursor.

Any other key first goes back to one cursor and then runs as usual. `gn`, `gj` and `gk` keep the cursors you have and add one more.

## 4. Copy and paste with one part per cursor

When you copy with several cursors or a block, each cursor keeps its own part.

1. Press `gj` twice for a cursor on each of three lines, then `v`. The cursors become one Visual Block. Press `e` to grow it to the end of the word.
2. Press `y`. The clipboard holds one word per line.
3. Press `gj` twice again, then `A` and `Esc`. You now have a cursor at the end of each of the three lines.
4. Press `p`. Each line gets its own word back.

The rule: when the pasted text has as many lines as there are cursors, each cursor gets one line. Otherwise every cursor gets all of it. A terminal paste over several selections follows the same rule.

## 5. Select a block of columns

**With keys (vim):** add a cursor on each line with `gj` or `gk` (`3gj` adds three), press `v` to turn the cursors into one block, move to cover the columns (`e`, `w`, `$`), then:

| Key | Does |
|---|---|
| `d` `c` `y` | Delete, change, copy the same columns of every line |
| `I` `A` | Type before or after the block on every line |
| `~` `>` `<` | Switch case, indent, outdent |

`Esc` leaves the block. vim's `Ctrl+v` also starts a block.

**With the mouse:** hold `Alt` and drag. You get one selection per line, in the same columns. In vim mode this is a Visual Block, so `y`, `d` and `c` work on it. A plain drag (no `Alt`) gives an ordinary selection, which is Visual mode in vim.

## 6. Expand and shrink a selection by syntax

**Default mode:**

1. Put the cursor inside an expression.
2. Press `Alt+↑`. The selection grows to the next larger syntax node (a word, then the call, then the statement, then the block).
3. Press `Alt+↓` to shrink it back.

The commands are **Selection: Expand Selection** and **Selection: Shrink Selection** in the Command Palette.

**Vim mode:** use text objects from the syntax tree.

| Keys | Selects |
|---|---|
| `vaf` / `vif` | A function / its body |
| `vac` / `vic` | A class, struct, impl, interface or type / its body |
| `vaa` / `via` | An argument, with / without its comma |

Press `af` again in Visual mode (or give a count, `v2af`) to take the one around it. The same objects work after operators: `daf`, `cia`, `yic`.

## 7. Surround text (vim)

| Keys | Does | Example |
|---|---|---|
| `ys{move}{c}` | Wrap the text of a move | `ysiw"` wraps the word in `"` |
| `yss{c}` | Wrap the whole line | `yss)` |
| `cs{old}{new}` | Change the surrounding | `cs"'` turns `"x"` into `'x'` |
| `ds{c}` | Delete the surrounding | `ds(` |
| Visual `S{c}` | Wrap the selection | select, then `S]` |

The characters are `( [ { < " '` and `` ` ``. In `ys` and `S` you can also use `b` (`(`), `r` (`[`), `B` (`{`) and `a` (`<`). An opening bracket adds spaces: `ysiw(` gives `( word )`, `ysiw)` gives `(word)`. `t` works in `cs` and `ds` for HTML tags.

Try it:

1. Put the cursor on a word.
2. Type `ysiw"`. You see `"word"`.
3. Type `cs"'`. You see `'word'`.
4. Type `ds'`. You see `word`.

## 8. Use snippets

Snippets come from the language server and from your own TOML files. They show in the completion list.

1. In Insert mode (or default mode), type the start of a snippet's prefix. The completion list opens. In default mode `Ctrl+Space` also opens it by hand.
2. Choose with `↑` `↓`, accept with `Enter` or `Tab`.
3. The cursor goes to the first tabstop. Type, then press `Tab` for the next one and `Shift+Tab` for the one before. `Esc` ends the snippet.

To add your own, create `~/.config/codeos/snippets/<language>.toml`, for example `snippets/rust.toml`:

```toml
[function]
prefix = "fn"
body = "fn ${1:name}(${2}) {\n\t$0\n}"
```

`${1:name}` is the first tabstop with `name` as its text, `${2}` the second, and `$0` is where the cursor ends.

## 9. Undo, redo and the undo tree

| Does | Vim mode | Default mode |
|---|---|---|
| Undo | `u` | `Cmd+Z` / `Ctrl+Z` |
| Redo | `U` | `Cmd+Shift+Z` / `Ctrl+Shift+Z`, `Ctrl+Y` |

Undo is a tree. If you undo and then make a new edit, the old branch is kept.

1. Type a line, undo it with `u`, then type a different line.
2. Press `g-`. You step back through the states by time, across branches, so the first line comes back.
3. Press `g+` to move forward again.
4. Press `Space u` (or run **View: Undo Tree**). The Undo Tree panel lists each state with its age and change. `j` `k` preview a state, `Enter` keeps it, `Esc` goes back.

**Persistent undo:** with `persistent_undo = true` (the default), the history is saved (in `undo/` next to `config.toml`) when you save or close a file. It comes back when the file opens again with the same text. Set `persistent_undo = false` in `config.toml` to turn it off.

## 10. Format on save

Format Document is `Space =` (vim) or `Shift+Alt+F` (default). With `format_on_save = true` in `config.toml`, Save formats the file first. See [Formatters, linters and AI](06-formatters-linters-ai.md) for which formatter runs.

## Keys in this tutorial

| Does | Vim mode | Default mode |
|---|---|---|
| Add next match | `gn` | `Cmd+D` / `Ctrl+D` |
| Add cursor below, above | `gj`, `gk` (`3gj`: three) | `Ctrl+Alt+↓`, `Ctrl+Alt+↑` |
| Back to one cursor | `Esc` (twice after typing) | |
| Visual Block | `gj` or `gk`, then `v` | |
| Block selection with the mouse | `Alt`+drag | `Alt`+drag |
| Expand, shrink selection | `af` `ic` `aa` text objects in Visual | `Alt+↑`, `Alt+↓` |
| Surround | `ys` `yss` `cs` `ds`, Visual `S` | |
| Completion | opens as you type in Insert mode | opens as you type, `Ctrl+Space` |
| Next, previous tabstop | `Tab`, `Shift+Tab` | `Tab`, `Shift+Tab` |
| Undo, redo | `u`, `U` | `Cmd+Z`, `Cmd+Shift+Z` |
| Older, newer text state | `g-`, `g+` | |
| Undo Tree | `Space u` | **View: Undo Tree** |
| Format Document | `Space =` | `Shift+Alt+F` |
