# 16. Robot Framework

In this tutorial you will learn how to set up a Robot Framework project, get help from the RobotCode language server, and run and debug Robot tests in CodeOS.

## 1. Make an example project

This project tests a small HTTP API with RequestsLibrary. It uses uv, so the libraries go into the project's `.venv`.

1. Make this layout:

   ```text
   robot-demo/
   ├── pyproject.toml
   ├── resources/
   │   └── common.resource
   └── tests/
       └── login.robot
   ```

2. `pyproject.toml`:

   ```toml
   [project]
   name = "robot-demo"
   version = "0.1.0"
   requires-python = ">=3.10"
   dependencies = [
       "robotframework",
       "robotframework-requests",
   ]
   ```

   If you do not use uv, a `requirements.txt` with the same two lines works too: make `.venv` with `python3 -m venv .venv` and run `.venv/bin/pip install -r requirements.txt`.

3. `resources/common.resource`:

   ```robotframework
   *** Settings ***
   Library    RequestsLibrary

   *** Variables ***
   ${BASE_URL}    https://httpbin.org
   ${USER}        demo
   ${PASSWORD}    secret

   *** Keywords ***
   Open Api Session
       [Arguments]    ${user}=${USER}    ${password}=${PASSWORD}
       @{auth}=    Create List    ${user}    ${password}
       Create Session    api    ${BASE_URL}    auth=${auth}
   ```

4. `tests/login.robot`:

   ```robotframework
   *** Settings ***
   Resource          ../resources/common.resource
   Suite Setup       Open Api Session
   Suite Teardown    Delete All Sessions

   *** Test Cases ***
   Login With Correct Password
       ${response}=    GET On Session    api    /basic-auth/${USER}/${PASSWORD}
       Status Should Be    200    ${response}
       Should Be True    ${response.json()}[authenticated]

   Login With Wrong Password
       Open Api Session    password=wrong
       ${response}=    GET On Session    api    /basic-auth/${USER}/${PASSWORD}    expected_status=401
       Status Should Be    401    ${response}
   ```

5. Install the libraries into `.venv`:

   ```sh
   cd robot-demo
   uv sync
   ```

6. Open the project:

   ```sh
   codeos .
   ```

The tests call `https://httpbin.org`, so they need a network connection.

## 2. Look at the file

Open `tests/login.robot` with `Space p` (vim) or `Cmd+P` (default). You see:

- Section headers (`*** Test Cases ***`), test and keyword names, settings, keyword calls, arguments and `${variables}` in their own colors.
- `▶ Run` and `⏵ Debug` after each test case name.

Press `Space s` (vim) or `Cmd+Shift+O` (default) to go to a symbol. The sections, tests, keywords and variables are listed. `.resource` files get the same colors and symbols.

## 3. Install the RobotCode language server

Run one of these in a terminal:

```sh
uv tool install --force 'robotcode[languageserver,debugger,runner]'
```

```sh
codeos lsp install robot
```

Both install RobotCode with its debugger and runner, so debugging works from the same install. If the older `robotframework_ls` server is installed and RobotCode is not, CodeOS uses that one.

RobotCode runs from its own tool environment, where your project's libraries are not installed. CodeOS adds the site-packages folder of the project's `.venv` to `PYTHONPATH` when it starts RobotCode. So keywords from `RequestsLibrary` (and other libraries in `.venv`, such as Browser or SeleniumLibrary) are found, and not reported as missing. You do not have to set anything.

## 4. Use the language server

In `tests/login.robot`:

1. Put the cursor on `Open Api Session` and press `gd` (vim) or `F12` (default). `resources/common.resource` opens at the keyword.
2. Go back with `Shift+Tab` (vim).
3. Put the cursor on `GET On Session` and press `K` (vim) or `F9` (default). You see the keyword's documentation from RequestsLibrary.
4. Put the cursor on `${BASE_URL}` in the resource file and press `gr` (vim) or `Shift+F12` (default). You see every use of the variable.
5. Start typing a keyword name (in Insert mode). The completion list opens; in default mode `Ctrl+Space` also opens it. You see keywords from the libraries and resources the file imports.
6. Change `Status Should Be` to `Status Should Bee` and save. You see an error under the line. Press `gl` (vim) to read it, `]d` and `[d` to move between problems, or `Space x` (vim) / `F8` (default) to see all problems. Change it back.

See [Code intelligence](05-code-intelligence.md) for more about these keys.

## 5. Run a test

1. Put the cursor in `Login With Correct Password`.
2. Press `Space t` (vim) or `F7` (default). You can also click `▶ Run`.
3. The Test Results panel opens below. CodeOS runs Robot with the project's Python:

   ```sh
   python -m robot --consolecolors off --console verbose --outputdir "${TMPDIR:-/tmp}/codeos-robot" --test 'Login With Correct Password' 'tests/login.robot'
   ```

   In a uv project, `python` is `uv run python`.
4. The result shows next to the test's lens.
5. Press `Space T` (vim) or `Shift+F7` (default) to run every test in the file. Press `Space !` (vim) or `Ctrl+F7` (default) to run the last run again.

Robot writes `output.xml`, `log.html` and `report.html` to `$TMPDIR/codeos-robot`, not to your project. Open `log.html` from there in a browser to read the full log.

From a shell, `codeos test tests/login.robot` runs the file's tests and prints PASSED or FAILED, with each failure as `path:line`. `codeos test tests/login.robot:8` runs the test at line 8.

## 6. Debug a test

Debugging goes through RobotCode's debugger, so install RobotCode as in step 3 first.

1. Put the cursor on the line `Status Should Be    200    ${response}`.
2. Press `Space B` (vim) or `Ctrl+F8` (default) to set a breakpoint. You can also click the line number. Breakpoints go on keyword lines.
3. Put the cursor in `Login With Correct Password` and press `Space D` (vim) or `F5` (default). You can also click `⏵ Debug`.
4. The test runs and stops at the breakpoint. You see the call stack and the `${variables}` in scope, such as `${response}`, `${BASE_URL}` and `${USER}`.
5. Press `F10` to step over the keyword, `F11` to step into it, `Shift+F11` to step out.
6. Press `F5` to continue, or `Shift+F5` to stop.

With the cursor outside a test, `F5` (or `Space D`) debugs the whole file. Reports from a debug run also go to `$TMPDIR/codeos-robot`.

See [Run and debug](07-run-and-debug.md) for more about the debugger.

## Keys in this tutorial

| Vim key | Default key | Action |
|---|---|---|
| `Space p` | `Cmd+P` | Go to File |
| `Space s` | `Cmd+Shift+O` | Go to Symbol in File |
| `gd` | `F12` | Go to Definition |
| `Shift+Tab` | | Back to where you were |
| `K` | `F9` | Hover |
| `gr` | `Shift+F12` | Find All References |
| typing (Insert mode) | typing, `Ctrl+Space` | Completion |
| `gl`, `]d`, `[d` | | Line diagnostics, next and previous problem |
| `Space x` | `F8` | Problems |
| `Space t` | `F7` | Run the test at the cursor |
| `Space T` | `Shift+F7` | Run the file's tests |
| `Space !` | `Ctrl+F7` | Rerun the last run |
| `Space B` | `Ctrl+F8` | Set or clear a breakpoint |
| `Space D` | `F5` | Debug the test at the cursor; continue |
| | `F10`, `F11`, `Shift+F11` | Step over, into, out |
| | `Shift+F5` | Stop debugging |
