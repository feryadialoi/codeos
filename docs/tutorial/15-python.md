# 15. Python

In this tutorial you will learn how CodeOS finds your project's Python, how to set up a project with uv, and how to get the language server, run pytest tests and debug with debugpy.

## 1. Know which Python CodeOS uses

CodeOS uses one Python per project. Tests, the debugger, the language server, ruff, black, mypy and the terminal all use it. It is found in this order:

1. `[python] interpreter` in `~/.config/codeos/config.toml`, or the one you picked with **Python: Select Interpreter...** for this project.
2. `$VIRTUAL_ENV`, an environment activated in the shell you started CodeOS from.
3. The project's `.venv` folder, then its `venv` folder.
4. `python3` on your PATH.

A uv project (one with `uv.lock`, or a `[tool.uv]` table in `pyproject.toml`) runs Python through `uv run`, which creates `.venv` the first time.

## 2. Set up a project with uv

1. Make a folder and a `pyproject.toml`:

   ```toml
   [project]
   name = "shop"
   version = "0.1.0"
   requires-python = ">=3.10"
   dependencies = []

   [dependency-groups]
   dev = ["pytest", "debugpy"]
   ```

2. In a terminal, in that folder, run:

   ```sh
   uv sync
   ```

   uv makes `.venv` and `uv.lock` and installs pytest and debugpy into `.venv`.

3. Open the folder in CodeOS:

   ```sh
   codeos .
   ```

4. Open any `.py` file. You see the Python in the status bar, for example `Python 3.12.4 (.venv)`. Before `.venv` exists, a uv project shows `Python (uv)`.

## 3. Pick another interpreter

1. Open the Command Palette (`Space Space` in vim, `Cmd+Shift+P` or `F1` with default keys).
2. Run **Python: Select Interpreter...**.
3. You see the project's environments and the Pythons found on the machine. The current one is marked.
4. Choose one and press `Enter`. CodeOS remembers it for this project, and the Python language server restarts to use it.
5. To go back to finding the Python by the order in step 1, choose **Automatic**.

To use one interpreter for every project, set it in config.toml. The value is a path to an interpreter or to a virtual environment folder, absolute or relative to the project:

```toml
[python]
interpreter = ".venv"
```

## 4. Install the language server

```sh
codeos lsp install python
```

This installs basedpyright (`uv tool install basedpyright`, or pipx). CodeOS tells it where the project's Python is, so imports from `.venv` resolve. Now you get completion, hover (`K` or `F9`), Go to Definition (`gd` or `F12`), references (`gr` or `Shift+F12`) and errors as you type. See [Code intelligence](05-code-intelligence.md).

Formatting with ruff or black, and linting with ruff, use the same Python. See [Formatters, linters and AI](06-formatters-linters-ai.md).

## 5. Run pytest tests

1. Make `tests/test_cart.py`:

   ```python
   def add(a, b):
       return a + b


   def test_add():
       assert add(2, 3) == 5


   class TestCart:
       def test_empty(self):
           assert [] == []

       def test_wrong(self):
           assert add(1, 1) == 3
   ```

2. You see `▶ Run` and `⏵ Debug` after each test.
3. Put the cursor in `test_add` and press `Space t` (vim) or `F7` (default). You can also click `▶ Run`.
4. The Test Results panel opens below with the output. CodeOS runs `python -m pytest -q 'tests/test_cart.py::test_add'` with the project's Python (through `uv run python` in a uv project).
5. Put the cursor in `test_wrong` and press `Space t` again. The test inside a class runs as `tests/test_cart.py::TestCart::test_wrong`, and it fails.
6. Press `Space T` (vim) or `Shift+F7` (default) to run every test in the file.
7. Press `Space !` (vim) or `Ctrl+F7` (default) to run the last run again.

The last result shows next to each test's lens. If pytest is not installed in the environment, the Test Results panel says how to install it: `uv add --dev pytest` in a uv project, or the environment's `python -m pip install pytest`.

## 6. Debug with debugpy

1. Make sure debugpy is installed in the project's environment (it is, if you used the `pyproject.toml` in step 2). CodeOS uses the project's Python when it has debugpy, else the system `python3`.
2. Put the cursor on the line `assert add(1, 1) == 3`.
3. Press `Space B` (vim) or `Ctrl+F8` (default) to set a breakpoint. You can also click the line number.
4. Put the cursor in `test_wrong` and press `Space D` (vim) or `F5` (default). You can also click `⏵ Debug`.
5. The test runs under pytest in the debugger and stops at the breakpoint. You see the call stack and the variables.
6. Step with `F10` (over), `F11` (into) and `Shift+F11` (out). Press `F5` to continue. Press `Shift+F5` to stop.

When the cursor is not in a test, `F5` (or `Space D`) debugs the file as a program.

In a uv project whose `.venv` does not exist yet, CodeOS runs `uv sync` before it starts the debugger, so there is a Python to debug with.

See [Run and debug](07-run-and-debug.md) for more about the debugger.

## 7. Use the terminal with the same Python

Press `Space j` (vim) or ``Ctrl+` `` (default) to open the terminal panel. The project's environment is active there, so `python` and `pytest` are the ones from `.venv`.

## Keys in this tutorial

| Vim key | Default key | Action |
|---|---|---|
| `Space Space` | `Cmd+Shift+P`, `F1` | Command Palette (Python: Select Interpreter...) |
| `Space t` | `F7` | Run the test at the cursor |
| `Space T` | `Shift+F7` | Run the file's tests |
| `Space !` | `Ctrl+F7` | Rerun the last run |
| `Space B` | `Ctrl+F8` | Set or clear a breakpoint |
| `Space D` | `F5` | Debug the test at the cursor or the file; continue |
| | `F10`, `F11`, `Shift+F11` | Step over, into, out |
| | `Shift+F5` | Stop debugging |
| `K` | `F9` | Hover |
| `gd` | `F12` | Go to Definition |
| `gr` | `Shift+F12` | Find All References |
| `Space j` | ``Ctrl+` `` | Terminal panel |
