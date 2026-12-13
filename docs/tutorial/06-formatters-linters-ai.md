# 6. Formatters, linters and AI completion

In this tutorial you learn how to format a file, format it on every save, pick your own formatter and linter, and turn on AI inline completion.

All settings here go in `config.toml`. `codeos config default` prints the file as CodeOS ships it, with every setting commented out.

## 1. Format Document

1. Open a Go, Rust, Python or TypeScript file with uneven indentation.
2. Press `Space =` (vim) or `Shift+Alt+F` (default).
3. You see the file formatted. Only the lines that changed are replaced, and the change is one undo step: `u` (vim) or `Cmd+Z` (default) takes it back.

If the formatter reports an error (for example a syntax error in the file), the text stays as it was.

## 2. Built-in formatters

CodeOS runs the language's own formatter when it is installed. If none is installed, the language server formats.

| Language | Formatter |
|---|---|
| Go | `goimports` then `gofumpt` (else `gofmt`) |
| Rust | `rustfmt`, with the crate's edition |
| Python | `ruff format` |
| JavaScript, TypeScript, TSX, JSON, CSS, HTML, Markdown, YAML | `prettier` (the project's `node_modules` first) |
| TOML | `taplo fmt` |
| Shell | `shfmt` |

## 3. Format on save

1. Open Settings with `Space ,` (vim) or `Cmd+,` / `Ctrl+,` (default).
2. Find format on save, press `Enter` to turn it on. CodeOS writes the line to `config.toml` for you.

Or write it yourself:

```toml
format_on_save = true
```

Now `Space w` (vim) or `Cmd+S` (default) formats the file first, then saves it.

## 4. Use your own formatter

Add a `[format.<language>]` table. `commands` is a list of commands. Each one reads the file on stdin and prints it formatted. The first one that is installed runs.

```toml
[format.python]
commands = [["black", "-q", "-"]]

[format.go]
commands = [["gofumpt"], ["gofmt"]]
```

In a command, `{path}` is the file, `{dir}` its folder, and `{edition}` the Rust edition from `Cargo.toml`. Add `chain = true` to run every installed command in turn instead of only the first.

Save `config.toml` and start CodeOS again. Run `codeos config check` to see a mistake in the file.

## 5. Linters

A linter runs in the background when a file is opened or saved. What it finds shows with the language server's diagnostics.

| Language | Linter |
|---|---|
| Go | `golangci-lint` (1.x and 2.x) |
| Python | `ruff check` |
| JavaScript, TypeScript, TSX | `eslint` (only when the project has an eslint config) |
| Shell | `shellcheck` |

1. Install the linter, for example `ruff` for Python.
2. Open a Python file with an unused import and save it.
3. You see the warning at the end of the line.
4. Press `gl` (vim) on that line. The popup names the linter that found it.
5. Press `Space x` (vim) or `F8` (default) to see it in Problems.

See [5. Code intelligence](05-code-intelligence.md) for moving between diagnostics.

## 6. Use your own linter

Add a `[lint.<language>]` table:

```toml
[lint.go]
commands = [["golangci-lint", "run", "--out-format", "json", "{dir}"]]
```

CodeOS reads the output of `golangci-lint`, `ruff`, `eslint` and `shellcheck` as JSON. Any other linter should print lines like `path:line:col: message`.

## 7. AI inline completion

AI completion is off by default. When it is off, nothing is sent.

1. Set your API key in the shell that starts CodeOS:

   ```sh
   export ANTHROPIC_API_KEY=...
   ```

2. Add this to `config.toml`:

   ```toml
   ai_completion = "claude"
   ```

3. Start CodeOS and open a source file. Enter Insert mode with `i` (vim) and type part of a line.
4. Stop typing for a moment. You see the suggested text after the cursor, dim.
5. Press `Tab` to take all of it, or `Alt+Right` / `Ctrl+Right` to take one word.
6. Press `Esc`, or keep typing, to drop it.

When it is on, the text of the file around the cursor is sent to the Anthropic API. The model is set with `ai_model`; the default is the newest Haiku.

## Keys in this tutorial

| Action | Vim | Default |
|---|---|---|
| Format Document | `Space =` | `Shift+Alt+F` |
| Save (formats first with `format_on_save`) | `Space w` | `Cmd+S` |
| Settings | `Space ,` | `Cmd+,` / `Ctrl+,` |
| Line diagnostics (names the linter) | `gl` | Command Palette |
| Problems | `Space x` | `F8` |
| Take AI suggestion | `Tab` | `Tab` |
| Take one word of it | `Alt+Right` / `Ctrl+Right` | `Alt+Right` / `Ctrl+Right` |
| Drop it | `Esc` | `Esc` |
