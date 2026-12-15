# 5. Code intelligence

In this tutorial you learn how CodeOS uses language servers to complete code, show errors, jump between symbols, rename them and fix problems.

CodeOS has two key sets. Vim mode is the default; the other set is called "default" here (`mode = "default"` in `config.toml`). Most code keys below exist in both. See [1. Getting started](01-getting-started.md) for how to switch.

## 1. Install a language server

A language server is a separate program. CodeOS knows one server for each language and starts the one it finds on your PATH.

1. In a shell, run `codeos lsp status`. You see one line per language: its name, the files it serves, `ready` or not, and the command.
2. Install the servers you need by name, for example:

   ```sh
   codeos lsp install python typescript html
   ```

3. Run `codeos lsp status` again. The installed ones now say `ready`.

The built-in servers:

| Name | Language | Server |
|---|---|---|
| `rust` | Rust | rust-analyzer |
| `go` | Go | gopls |
| `python` | Python | basedpyright |
| `typescript` | JavaScript, TypeScript, TSX | typescript-language-server |
| `html` | HTML | vscode-html-language-server |
| `json` | JSON | vscode-json-language-server |
| `yaml` | YAML | yaml-language-server |
| `toml` | TOML | taplo |
| `java` | Java | jdtls |
| `swift` | Swift | sourcekit-lsp |
| `bend` | Bend | bend-language-server (with Bend 2, `bend --check-only` instead) |
| `markdown` | Markdown | marksman |
| `sql` | SQL (PostgreSQL) | postgres-language-server |
| `robot` | Robot Framework | RobotCode |
| `karate` | Karate `.feature` files | built into codeos |

To use another server for a language, or to add a language CodeOS does not ship, add it to `config.toml`:

```toml
[lsp.python]
command = ["pylsp"]

[lsp.elixir]
command = ["elixir-ls"]
files = ["ex", "exs"]
install = "brew install elixir-ls"   # what `codeos lsp install elixir` runs
```

An added server works like a built-in one. Syntax colors are only for the languages CodeOS ships a grammar for.

## 2. Complete code

1. Open a source file, for example a `.rs` or `.py` file, and enter Insert mode with `i` (vim mode).
2. Type the start of a name. A completion list opens.
3. Move with `↑` and `↓`. Press `Enter` or `Tab` to accept.
4. To open the list without typing, press `Ctrl+Space`.

Some items are snippets with tabstops. After you accept one, `Tab` and `Shift+Tab` move between its fields.

## 3. See parameter hints

1. In Insert mode, type the name of a function and `(`.
2. You see the function's parameters, with the current one marked.
3. Type `,` to move to the next argument. The hint follows.
4. To show the hint again inside a call, press `Shift+Ctrl+Space`.

## 4. Read diagnostics

Errors and warnings from the language server (and from linters, see [6. Formatters, linters and AI completion](06-formatters-linters-ai.md)) show in three places.

1. Inline: the message is shown at the end of its line. Turn this off with `inline_diagnostics = false` in `config.toml`.
2. On the cursor's line: press `gl` (vim) to see all of the line's diagnostics in a popup. In the default keys, run **Show Line Diagnostics** from the Command Palette.
3. In Problems: press `Space x` (vim) or `F8` (default; `Cmd+Shift+M` also works). You see every diagnostic of the open files.

To move between them in the file:

- `]d` and `[d` (vim): next and previous diagnostic. They wrap and take a count (`3]d`).
- `]e` and `[e` (vim): next and previous error only.
- In the default keys, use **Go to Next Problem** and **Go to Previous Problem** in the Command Palette.

For the whole workspace, press `Space X` (vim). A picker lists every diagnostic with a preview. `Tab` filters by severity. `Ctrl+Q` sends the list to the quickfix list, and `:cdiag` does the same from the `:` prompt.

## 5. Go to Definition, Implementation and Type Definition

1. Put the cursor on a name that is used, for example a function call.
2. Press `gd` (vim) or `F12` (default). The file of the definition opens at that line.
3. Press `Shift+Tab` (vim) to go back to where you were. `Tab` goes forward again.
4. On an interface or trait method, press `gi` (vim) or `Cmd+F12` / `Ctrl+F12` (default) for Go to Implementation.
5. On a variable, press `gy` (vim) for Go to Type Definition. In the default keys, run **Go to Type Definition** from the Command Palette.

## 6. Find References

1. Put the cursor on a function or a type.
2. Press `gr` (vim) or `Shift+F12` (default).
3. You see a list of every place that uses it. Pick one to open it.

## 7. Call Hierarchy

1. Put the cursor on a function name.
2. Press `Space I` (vim) or `Shift+Alt+H` (default).
3. You see the callers of the function as a tree.
4. Press `l` or `→` to expand a node, `h` or `←` to collapse it.
5. Press `Tab` to switch between incoming calls (callers) and outgoing calls (callees).
6. Press `Enter` or `o` to jump to the selected call.

## 8. Hover

1. Put the cursor on a name.
2. Press `K` (vim) or `F9` (default). `Space k` (vim) does the same.
3. You see the type and the documentation of the symbol in a popup.

## 9. Inlay hints and highlighted references

These two work without a key.

- Inlay hints: the types and parameter names the server infers are shown in the code, dim. Turn them off with `inlay_hints = false` in `config.toml`, in Settings (`Space ,` in vim, `Cmd+,` / `Ctrl+,` in default mode), or for now with **View: Toggle Inlay Hints** in the Command Palette.
- Highlight references: when the cursor is on a symbol, its other uses in the view are highlighted. Turn this off with `highlight_references = false`.

Semantic highlighting (`semantic_highlighting = true`, the default) draws the server's colors (type, parameter, macro) over the grammar's colors.

## 10. Rename Symbol

1. Put the cursor on a name you want to change, for example a function.
2. Press `Space r` (vim) or `F2` (default).
3. Type the new name and press `Enter`.
4. You see every use of the name change, in every file that uses it.

## 11. Quick Fix and refactors

1. Put the cursor on a line with an error or warning.
2. Press `Space a` (vim), or `Cmd+.`, `Ctrl+.` or `Alt+Enter` (default).
3. You see a list of fixes and refactors from the language server, for example "import this name". In Go, Java and Rust, CodeOS's own edits come first: arguments on one line or separate lines, move an argument or a statement, surround lines or remove what surrounds them (see [Editing](02-editing.md#11-rearrange-code-arguments-statements-and-surroundings)).
4. Pick one with `Enter`. The change is applied.

## 12. TODO comments

CodeOS marks these words inside a comment: `TODO:`, `FIXME:`, `HACK:`, `WARN:`, `PERF:`, `NOTE:` and `TEST:`. The form `TODO(name):` works too.

1. Type a comment such as `// TODO: check the limit` in a source file.
2. You see `TODO` in its own color, and the rest of the comment tinted to match.
3. Press `]t` and `[t` (vim) to move to the next and previous one in the file. In the default keys, use **Go to Next TODO Comment** and **Go to Previous TODO Comment** in the Command Palette.
4. Press `Space Y` (vim) to list every one in the project (files git does not ignore), with a preview. In the default keys, run **Find: TODO Comments**.
5. In that list, type a kind such as `fixme` or `note` to see only those.

## 13. Colors in code

1. Open a file with a color value, for example a CSS file with `#3366ff` or `rgb(51, 102, 255)`.
2. You see the value drawn on its own color.

`#rrggbb` and `#rrggbbaa` work in every file. `#rgb`, `rgb()` and `hsl()` work in CSS, HTML, JS and TS. Turn this off with `color_swatches = false` in `config.toml`.

To color brackets by how deep they nest, set `rainbow_brackets = true`. `()`, `[]` and `{}` then take six theme colors in turn, in code only (not in strings or comments).

## Keys in this tutorial

| Action | Vim | Default |
|---|---|---|
| Completion | typing (Insert mode) | typing, `Ctrl+Space` |
| Parameter hints | `(` or `,` (Insert mode) | `(` or `,`, `Shift+Ctrl+Space` |
| Line diagnostics | `gl` | Command Palette |
| Next / previous diagnostic | `]d` `[d` | Command Palette |
| Next / previous error | `]e` `[e` | |
| Problems | `Space x` | `F8`, `Cmd+Shift+M` |
| Workspace diagnostics picker | `Space X` | |
| Go to Definition | `gd`, `Space d` | `F12` |
| Go to Implementation | `gi` | `Cmd+F12` / `Ctrl+F12` |
| Go to Type Definition | `gy` | Command Palette |
| Find References | `gr` | `Shift+F12` |
| Call Hierarchy | `Space I` | `Shift+Alt+H` |
| Hover | `K`, `Space k` | `F9` |
| Rename Symbol | `Space r` | `F2` |
| Quick Fix | `Space a` | `Cmd+.`, `Ctrl+.`, `Alt+Enter` |
| Next / previous TODO | `]t` `[t` | Command Palette |
| TODO list | `Space Y` | Command Palette |
| Back / forward | `Shift+Tab` `Tab` | |
