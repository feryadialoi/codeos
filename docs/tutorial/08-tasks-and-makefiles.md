# 8. Tasks and Makefiles

In this tutorial you learn how to list and run the project's tasks, add your own, run a task again, and run Makefile targets from the editor.

## 1. List the project's tasks

1. Open a project that has a `package.json`, `Cargo.toml`, `go.mod`, `Makefile`, `justfile` or `Taskfile.yml`.
2. Press `Space .` (vim). In the default keys, run **Task: Run Task...** from the Command Palette (`Cmd+Shift+P` or `F1`).
3. You see a list of every task CodeOS found in the project.
4. Type part of a name to filter the list.

Where the tasks come from:

| Source | Tasks |
|---|---|
| `package.json` | each script, run with `pnpm`, `bun`, `yarn` or `npm` by the lockfile the project has |
| `Cargo.toml` | `cargo build`, `cargo test`, `cargo run`, `cargo clippy`, and `cargo run --bin <name>` for each `[[bin]]` |
| `go.mod` | Go build and test, and `go run` of each main package (the root and `cmd/*`) |
| `Makefile` | each target |
| `justfile` | each recipe |
| `Taskfile.yml` | each task |
| `config.toml` | your own `[[task]]` entries (see section 3) |

## 2. Run a task

1. In the task list, move to a task and press `Enter`.
2. A new tab opens in the Terminal panel, named after the task, and the command runs there.
3. The status bar shows the task while it runs, then its exit code and how long it took.
4. Press `Esc` to go back to the editor. The terminal tab stays open with the output.

See [4. Windows, terminal and look](04-windows-terminal-and-look.md) for the Terminal panel.

## 3. Add your own task

Add a `[[task]]` table to `config.toml` for each task. `cwd` is relative to the project and may be left out.

```toml
[[task]]
name = "serve docs"
cmd = "mdbook serve"
cwd = "docs"
```

Start CodeOS again and press `Space .`. You see `serve docs` in the list, next to the tasks from the project's files.

## 4. Run the last task again

1. Run a task as in section 2.
2. Change some code.
3. Open the Command Palette (`Space Space` in vim, `Cmd+Shift+P` or `F1` in the default keys) and run **Task: Rerun Last**.
4. The same task runs again.

## 5. Run a Makefile target

1. Open a `Makefile`.
2. You see a dim `▶ Run` after each target. Makefile targets have no `⏵ Debug`.
3. Click `▶ Run` on a target. CodeOS runs `make <target>` in the file's folder, and the output shows in the Test Results panel.
4. Or put the cursor on a target and press `Space t` (vim) or `F7` (default). This does the same.
5. Press `Space !` (vim) or `Ctrl+F7` (default) to run it again.

Targets also show in Go to Symbol: press `Space s` (vim) or `Cmd+Shift+O` (default) and type part of a target name to jump to it.

See [7. Run and debug](07-run-and-debug.md) for the Test Results panel.

## Keys in this tutorial

| Action | Vim | Default |
|---|---|---|
| Task list | `Space .` | Command Palette: **Task: Run Task...** |
| Run the selected task | `Enter` | `Enter` |
| Run the last task again | Command Palette: **Task: Rerun Last** | Command Palette: **Task: Rerun Last** |
| Command Palette | `Space Space` | `Cmd+Shift+P`, `F1` |
| Run the Makefile target at the cursor | `Space t` | `F7` |
| Run it again | `Space !` | `Ctrl+F7` |
| Go to Symbol (targets) | `Space s` | `Cmd+Shift+O` |
