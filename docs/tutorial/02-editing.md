# 2. Editing

In this tutorial you edit with several cursors, grow a selection by syntax, wrap text in brackets and quotes, use snippets, and walk the undo history.

Open any source file to follow along. See [Getting started](01-getting-started.md) for the two key modes.

## 1. Add a cursor at the next match

1. Put the cursor on a word, for example a variable name.
2. Press `Cmd+D` (default mode: `Cmd+D` or `Ctrl+D`). The word is selected.
3. Press it again. The next match of the word gets a selection and a cursor too.
4. Type a new name. You see the text change at every cursor.

In vim mode, `Cmd+D` works in Normal and Insert mode. `Ctrl+D` in vim Normal mode scrolls half a page instead, so use `Cmd+D` (it needs a terminal with the kitty keyboard protocol).

## 2. Add a cursor above or below

1. Press `Cmd+Alt+↓` or `Ctrl+Alt+↓`. A second cursor appears on the line below.
2. Press it again for more lines. `Cmd+Alt+↑` or `Ctrl+Alt+↑` adds one above.
3. Type. The text goes in at every cursor.

These keys work in both modes.

## 3. Use several cursors in vim Normal mode

With several cursors (from `Cmd+D` or add cursor above and below), vim Normal mode keys act at every cursor:

| Keys | At every cursor |
|---|---|
| `i` `a` `I` `A` | Start typing |
| `c` `s` | Change the selection |
| `d` `x` | Delete |
| `y` | Copy |
| `p` `P` | Paste |
| `h` `j` `k` `l` `w` `b` `0` `^` `$` | Move |

Try it:

1. Press `Cmd+D` three times on a word that appears three times.
2. Press `c`, type a new word, press `Esc`. The cursors stay after `Esc`.
3. Press `A`, type `;`, press `Esc`. Every line with a cursor ends in `;`.
4. Press `Esc` again. You are back to one cursor.

Any other key first goes back to one cursor and then runs as usual.

## 4. Copy and paste with one part per cursor

When you copy with several cursors or a block, each cursor keeps its own part.

1. Press `Ctrl+v` to start Visual Block, `jj` to cover three lines, `e` to the end of the word.
2. Press `y`. The clipboard holds one word per line.
3. Press `Ctrl+v`, `jj`, `$`, then `A` and `Esc`. You now have a cursor at the end of each of the three lines.
4. Press `p`. Each line gets its own word back.

The rule: when the pasted text has as many lines as there are cursors, each cursor gets one line. Otherwise every cursor gets all of it. A terminal paste (`Cmd+V`) over several selections follows the same rule.

## 5. Select a block of columns

**With keys (vim):** press `Ctrl+v`, move to cover the columns, then:

| Key | Does |
|---|---|
| `d` `c` `y` | Delete, change, copy the same columns of every line |
| `I` `A` | Type before or after the block on every line |
| `~` `>` `<` | Switch case, indent, outdent |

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

1. In Insert mode (or default mode), type the start of a snippet's prefix. The completion list opens. `Ctrl+Space` opens it by hand.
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
| Redo | `Ctrl+R` | `Cmd+Shift+Z` / `Ctrl+Shift+Z`, `Ctrl+Y` |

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
| Add next match | `Cmd+D` | `Cmd+D` / `Ctrl+D` |
| Add cursor above, below | `Cmd+Alt+↑` `Cmd+Alt+↓` (`Ctrl+Alt+↑` `Ctrl+Alt+↓`) | same |
| Back to one cursor | `Esc` (twice after typing) | |
| Visual Block | `Ctrl+v` | |
| Block selection with the mouse | `Alt`+drag | `Alt`+drag |
| Expand, shrink selection | `af` `ic` `aa` text objects in Visual | `Alt+↑`, `Alt+↓` |
| Surround | `ys` `yss` `cs` `ds`, Visual `S` | |
| Completion | `Ctrl+Space` (Insert) | `Ctrl+Space` |
| Next, previous tabstop | `Tab`, `Shift+Tab` | `Tab`, `Shift+Tab` |
| Undo, redo | `u`, `Ctrl+R` | `Cmd+Z`, `Cmd+Shift+Z` |
| Older, newer text state | `g-`, `g+` | |
| Undo Tree | `Space u` | **View: Undo Tree** |
| Format Document | `Space =` | `Shift+Alt+F` |
