# 7. Run and debug

In this tutorial you learn how to run tests from the editor, read their results, and debug a test or a program with breakpoints, stepping, the call stack and variables.

## 1. Test lenses

1. Open a file with tests, for example a Rust file with `#[test]` functions, a Go `_test.go` file, or a pytest file.
2. You see a dim `▶ Run  ⏵ Debug` after the first line of each test.
3. Click `▶ Run` to run that test. Click `⏵ Debug` to debug it.
4. After a run, the lens also shows the test's last result.

Turn the lenses off with `test_lens = false` in `config.toml`, or in Settings (`Space ,` in vim, `Cmd+,` / `Ctrl+,` in default mode).

Test runners CodeOS knows: cargo, go, pytest, jest, vitest, Playwright, `bun test` in Bun projects, Robot Framework and Karate. For Python projects see [15. Python](15-python.md), for Robot Framework [16. Robot Framework](16-robot-framework.md), and for Karate [17. Karate](17-karate.md).

## 2. Run the test at the cursor

1. Put the cursor anywhere inside one test.
2. Press `Space t` (vim) or `F7` (default).
3. The Test Results panel opens at the bottom and shows the command, then the output as it comes.

## 3. Run the tests of the file

1. Open the test file.
2. Press `Space T` (vim) or `Shift+F7` (default).
3. Every test in the file runs, and the output goes to the Test Results panel.

To run the last run again, press `Space !` (vim) or `Ctrl+F7` (default), or run **Test: Rerun Last Run** from the Command Palette.

## 4. Read the Test Results panel

The panel title shows `Test Results`, what ran, and a badge: `running`, `passed`, or `failed (exit N)`.

1. Click the panel to focus it.
2. Press `j` and `k` to scroll, `g` and `G` to go to the top and the bottom.
3. Press `Esc` to go back to the editor. The panel stays open.
4. Press `q` in the panel to close it. **Test: Close Test Results** in the Command Palette also closes it.

## 5. Install a debug adapter

The debugger talks to a debug adapter, a separate program for each language:

| Language | Adapter | Install |
|---|---|---|
| Rust, C, C++, Swift | `lldb-dap` | `xcode-select --install` (macOS), or LLVM's `lldb-dap` |
| Go | `dlv` | `go install github.com/go-delve/delve/cmd/dlv@latest` |
| Python | `debugpy` | in the project's Python environment (CodeOS shows the command when it is missing) |
| Robot Framework | RobotCode | `uv tool install --force 'robotcode[languageserver,debugger,runner]'` |

If the adapter is missing when you start debugging, CodeOS tells you how to install it.

## 6. Set breakpoints

1. Open the file you want to stop in.
2. Move the cursor to a line and press `Space B` (vim) or `Ctrl+F8` (default). You can also click the line number.
3. You see a breakpoint mark in the gutter.
4. Do the same again on that line to clear it.

In Robot Framework files, put breakpoints on keyword lines.

The editor sets plain line breakpoints. It does not set conditions on them. A breakpoint with a condition is available to agents through `codeos debug --break <file>:<line> --when EXPR`, see [11. AI agent CLI and MCP](11-ai-agent-cli-and-mcp.md).

## 7. Start debugging

1. Put the cursor inside a test.
2. Press `Space D` (vim) or `F5` (default).
3. The Debug panel opens. Its badge shows `building` (for a program that must be compiled first) or `starting`, then `running`.
4. When the program reaches a breakpoint, the badge shows `paused` and the reason, and the editor shows the line it stopped on.

With the cursor outside a test, `F5` debugs the program.

## 8. Step through the code

While the program is paused:

1. Press `F10` to step over the current line.
2. Press `F11` to step into the call on the current line.
3. Press `Shift+F11` to step out of the current function.
4. Press `F5` to continue to the next breakpoint.
5. Press `Shift+F5` to stop.

`F10` steps over only while the debugger is paused. At other times it opens the list of keys.

The Debug panel's title line shows these keys while a session runs.

## 9. Call stack and variables

The Debug panel shows three things while the program is paused:

1. The call stack: the functions that led to this line, the newest first.
2. The variables in scope at the selected frame. For Robot Framework, this is the `${variables}` in scope.
3. The program's output.

Click a frame in the call stack. Its file opens at that line, and the variables of that frame show.

When the session ends, the badge shows `ended` and why. Press `Esc` to close the panel, or `F5` to debug again.

## Keys in this tutorial

| Action | Vim | Default |
|---|---|---|
| Run the test at the cursor | `Space t` | `F7` |
| Run the file's tests | `Space T` | `Shift+F7` |
| Rerun the last run | `Space !` | `Ctrl+F7` |
| Toggle breakpoint | `Space B`, click a line number | `Ctrl+F8`, click a line number |
| Start debugging, continue | `Space D`, `F5` | `F5` |
| Step over | `F10` | `F10` |
| Step into | `F11` | `F11` |
| Step out | `Shift+F11` | `Shift+F11` |
| Stop | `Shift+F5` | `Shift+F5` |
| Test Results: scroll, top, bottom | `j` `k`, `g` `G` | `j` `k`, `g` `G` |
| Test Results: back to editor, close | `Esc`, `q` | `Esc`, `q` |
