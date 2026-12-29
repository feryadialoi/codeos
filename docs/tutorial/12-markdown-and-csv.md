# 12. Markdown and CSV

In this tutorial you will learn how to read and write Markdown files, open the Markdown Preview with diagrams, and look at CSV and TSV files as tables.

## 1. Open a Markdown file

1. Make a file `notes.md` in your project with this text:

   ````markdown
   # Release notes

   Some **bold** text, some *italic* text, and `inline code`.

   - [x] Write the parser
   - [ ] Write the tests

   > [!NOTE]
   > The API is not stable yet.

   | Name  | Count |
   |-------|-------|
   | alpha | 3     |
   | beta  | 12    |

   ```rust
   fn main() {
       println!("hello");
   }
   ```

   See the [README](README.md).
   ````

2. Open it with `Space p` (vim mode) or `Cmd+P` (default keys).

You see headings, bold and italic, link text and URLs, and `code` in their own colors. The code block is colored as Rust, because it starts with ```` ```rust ````. Code blocks in other languages (```` ```go ````, ```` ```sh ````) get their own colors too.

## 2. Use the Markdown language server

Links and headings work through the marksman language server. Install it once:

```sh
codeos lsp install markdown
```

Then put the cursor on the link `README.md` and press `gd` (vim) or `F12` (default) to open that file. See [Code intelligence](05-code-intelligence.md) for more about language servers.

## 3. Read the file in reading mode

1. Press `Space m` (vim) or `Ctrl+Alt+Q` (default).
2. You see the file rendered in place: headings without `#`, bullets and task boxes, links as their text without the URL, quotes, rules and aligned tables.
3. Move the cursor. The line with the cursor shows its raw text, so you can still edit it. Each line stays one line.
4. Press `Space m` or `Ctrl+Alt+Q` again to go back to the plain text.

## 4. Open the Markdown Preview

1. Press `Space v` (vim) or `Ctrl+Alt+V` (default). All Commands name is "Markdown: Open Preview to the Side".
2. You see the file rendered in a split to the right. It works in any terminal and over SSH.
3. In the preview:
   - Paragraphs wrap to the width of the split.
   - Tables are drawn in boxes, and long cells wrap.
   - Code blocks sit in a box, colored as their language.
   - GitHub alerts such as `> [!NOTE]` show their kind.
4. Move the cursor in the text. The preview follows the cursor.
5. Type in the text. The preview redraws as you type.

## 5. Draw diagrams in the preview

Fenced diagram blocks are drawn in the preview. Add this to `notes.md`:

````markdown
```mermaid
flowchart LR
    A[Client] --> B[API]
    B --> C[(Database)]
```
````

Press `Space v` (or `Ctrl+Alt+V`). You see the flowchart drawn with boxes and arrows.

The preview draws these kinds of blocks:

| Block | What is drawn |
|---|---|
| ```` ```mermaid ```` | Mermaid flowchart, sequence, class, state, ER, C4 (Context, Container, Component, Dynamic, Deployment) and architecture diagrams |
| ```` ```c4 ```` and C4-PlantUML blocks | C4 diagrams |
| ```` ```openapi ```` | An OpenAPI or Swagger spec (JSON or YAML) as an index of operations, parameter tables and schema trees |

A wide diagram scrolls sideways in the preview.

### Real pictures

In a terminal with kitty graphics (Rex, kitty, Ghostty), these are real pictures instead of text:

| What | How to see it |
|---|---|
| A ```` ```mermaid ```` or ```` ```svg ```` block | `Space v` on the Markdown file |
| A local image, `![Logo](logo.png)`, on a line of its own | `Space v` on the Markdown file |
| An `.svg` file | `Space v`: its picture beside the text, drawn again as you type |
| A `.png`, `.jpg`, `.gif` or `.webp` file | Open it as any file |

- While you type a line the diagram cannot read yet, the last good picture stays, and the line under it says what is wrong.
- Images on the web are never downloaded. They stay as `▣` and their text.
- For text diagrams everywhere, set `pictures = false` in `config.toml`.

## 6. Print the preview in a terminal

You can print the same preview without opening the editor:

```sh
codeos preview notes.md
```

Options:

| Option | What it does |
|---|---|
| `--width N` | Fit the output to `N` columns (default: the terminal's width, or 100) |
| `--plain` | No colors |

A `.mmd` file is read as one Mermaid diagram:

```sh
codeos preview flow.mmd --width 80
```

## 7. Use your own Markdown viewer

You can make `Space v` run another Markdown viewer instead of the built-in preview. Add this to `~/.config/codeos/config.toml`:

```toml
[markdown]
viewer = "glow -p"
```

Now `Space v` (or `Ctrl+Alt+V`) runs `glow -p` on the file. The file name goes after the command.

- A terminal viewer (`glow -p`, or `mdos --term` for MarkdownOS in the terminal) gets the whole screen, kitty images included. When you quit it, CodeOS comes back.
- An app (`mdos` opens the MarkdownOS window) just opens.

Remove the `[markdown]` lines to use the built-in preview again.

## 8. Spell check

Spell check is on for Markdown by default. Misspelled words are underlined.

| Key | Action |
|---|---|
| `]s`, `[s` | Next or previous misspelled word |
| `z=` | Suggestions for the word |
| `zg` | Add the word to `spell.txt` |
| `zw` | Mark the word wrong |

The `spell` setting in config.toml changes this: `"markdown"` (the default) checks Markdown and git commit messages, `"comments"` also checks comments and strings in code, `"off"` checks nothing.

## 9. Open a CSV file

1. Make a file `sales.csv`:

   ```csv
   region,product,units,price
   north,widget,120,2.50
   south,widget,80,2.50
   north,gadget,15,19.99
   ```

2. Open it. You see each column in its own color, so you can follow a column down the file.

A `.tsv` file (columns split by tabs) gets the same colors.

## 10. Show a CSV file as a table

1. Press `Space m` (vim) or `Ctrl+Alt+Q` (default).
2. You see the file as a table:
   - Columns are aligned.
   - Numbers are aligned to the right.
   - The header row is pinned at the top when you scroll.
   - The cursor's row and cell are marked.
3. Move with the usual keys (`h j k l`, arrows). Moving works as it does in the text.
4. Press `i`, or make any edit, to see the text again. You can also press `Space m` (or `Ctrl+Alt+Q`) again.

Query results from the database client open in the same table view. See [Databases](14-databases.md).

## Keys in this tutorial

| Vim key | Default key | Action |
|---|---|---|
| `Space p` | `Cmd+P` | Go to File |
| `gd` | `F12` | Go to Definition (follow a Markdown link) |
| `Space m` | `Ctrl+Alt+Q` | Markdown reading mode; CSV and TSV table view |
| `Space v` | `Ctrl+Alt+V` | Markdown: Open Preview to the Side |
| `]s` `[s` `z=` `zg` `zw` | | Spell check: move, suggest, add, mark wrong |
| `i` | any edit | Leave the CSV table view |
