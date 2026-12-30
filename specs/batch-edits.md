# Batch edits

One tool, `codeos edit files` on the command line and `edit_files` over MCP, that takes a
list of edits over one or more files and applies all of them or none. It exists so an agent
has no reason to write a Python script, a `sed -i` or a chain of Edit calls to change code.
Asked by 兴来大人 on 2026-12-30.

## Why agents write Python today (checked)

In the FleetOS session `08aad72a` (922 Bash calls, 223 Edit, 17 Write, 2 CodeOS tool calls and
none of them edits) 207 Bash calls edit files with a Python script, 89 use `sed`. Of the 207:
146 call `.count(`, 171 `.replace(`, 88 cut by marker with `.index` or `.find`, 14 use
`re.sub` or `re.search`, 105 run `cargo check`, `build` or `test` in the same command, and the
files touched are Rust (140 mentions), JS (92), Markdown (80), shell (71), CSS (49), TOML
(36), JSON (22), HTML (15). So the requirements are real: many edits over many files in one
call, an exact count for each, small edits inside a function, files without a language
server, ranges and regex, and the check in the same step.

What the brief assumed and the transcript corrected: it counted 130 scripts, 115 of them with
more than one file, and 103 Edit calls. Counting Python that writes a file after `.replace` or
`re.sub` gives 165 scripts, 160 of them naming more than one file (an upper bound: the
command's other file names count too); counting every Bash call that runs Python to write
gives 207; Edit calls are 223. The conclusion holds, the numbers were low. "0 CodeOS edit
tools" holds: the CodeOS calls were two `symbols`.

## Systems

```mermaid
C4Context
  Person(agent, "Agent", "Sends the edits, reads the diff")
  System(codeos, "codeos edit files", "Applies all edits or none, answers with a diff and diagnostics")
  System_Ext(lsp, "Language server", "Diagnostics of the changed files, symbol ranges")
  System_Ext(editor, "CodeOS editor", "Reloads a file that changed on disk")
  Rel(agent, codeos, "edits as JSON", "CLI, MCP, run_code")
  Rel(codeos, lsp, "symbols, diagnostics", "LSP")
  Rel(codeos, editor, "writes files", "file system, file watcher")
```

## Flows

```mermaid
sequenceDiagram
  %% FL-001: edit_files from the request to the answer
  participant A as Agent
  participant T as edit_files
  participant D as Disk
  participant L as Language server
  A->>T: edits, dry_run, check
  T->>D: read each file once
  T->>T: apply every edit in order, in memory
  alt an edit fails
    T-->>A: the edit, why, nearest text; nothing was written
  else dry_run
    T-->>A: the diff; nothing was written
  else all apply
    T->>D: read again, compare with the first read
    T->>D: write temporary files, then rename each over its file
    alt a rename fails
      T->>D: put the files back
      T-->>A: the failure; nothing changed
    else all renamed
      opt check
        T->>L: diagnostics of the changed files
      end
      T-->>A: the diff and diagnostics
    end
  end
```

## Decisions

```mermaid
flowchart TD
  e["one edit"] --> k{"which key?"}
  k -->|old| o["find old (text or regex): count must match"]
  k -->|from and to| r["find from once, to after it: replace the range"]
  k -->|symbol| s["resolve the symbol by the language server"]
  k -->|create| c["file must not exist"]
  k -->|append| p["add to the end of the file"]
  o --> m{"count as asked?"}
  m -->|yes| ok["text changed in memory"]
  m -->|no| bad["whole call fails, edit named, nearest text shown"]
```

## Requirements

- R-001: `edit_files {edits, dry_run?, check?}` (CLI: `codeos edit files`, the JSON on stdin
  or `--edits-file F`; `--dry-run`, `--check`, `--json`) applies a list of edits over one or
  more files, in order, all or none. An edit is one of:
  `{file, old, new, count?}` (exact text; `count` is how many times `old` must occur, default
  1, or `"all"` for one or more, and every occurrence is replaced; `regex: true` makes `old`
  a regex and `new` may use `$1` or `${name}`),
  `{file, from, to, new}` (from the start of `from`, which must occur once, to the end of the
  first `to` after it, both included, so `new` names the markers it keeps),
  `{file, symbol, new}` (like `codeos edit replace`: the symbol's text, with its doc comments,
  becomes `new`),
  `{file, create}` (a new file with that text; it must not exist; missing folders are made) and
  `{file, append}` (text added to the end of the file, after a line end if the file lacks one).
  `file` may be a list of paths with `old`, `from` or `append`: the same edit for each file.
  Later edits see the result of earlier ones, also in the same file.
  - AC-001: Given three files and edits that replace in each, cut a range, create a file and
    append to another, when applied, then every file holds the expected text.
  - AC-002: Given an `old` that occurs 3 times, when `count` is 3 or `"all"`, then all 3 are
    replaced; when `count` is 1 or 2, then the call fails.
  - AC-003: Given `regex: true` with a group, when `new` uses `$1`, then the group is put back.
  - AC-004: Given `from` and `to` markers, when applied, then the text from the start of
    `from` to the end of `to` is replaced; a `to` before `from`, a missing marker or a `from`
    that occurs twice fails the call.
  - AC-021: Given an edit whose `file` is a list of three files, when applied, then each file
    has the change; when it fails in two, then both are named and nothing is written.
  - AC-005: Given two edits on one file where the second matches text the first wrote, then
    it applies.
- R-002: A failing edit fails the whole call before any file is written. The answer names the
  edit (its number and file) and why: for `old` not found, the nearest text with its line, or
  the same lines when only whitespace differs; for `old` found too often, the number of
  matches and the first five lines. The answer says that no file was changed. Exit code 1 on
  the command line, a tool error over MCP, a thrown error in `run_code`.
  - AC-006: Given an `old` that is not in the file but a line of it differs by one word, then
    the error names edit and file and shows that line.
  - AC-007: Given an `old` with different indentation, then the error says it matches when
    whitespace is ignored and shows the lines.
  - AC-008: Given an `old` that occurs 4 times and `count` 1, then the error gives 4 and the
    lines of the first matches.
  - AC-009: Given a batch whose last edit fails, then no file changed, no file was created
    and no temporary file is left.
- R-003: The answer is a short diff per file (changed lines with two lines of context, at most
  120 lines and 6000 bytes in all, each line cut at 200 characters) and one line per edit (number, kind, replacements); `--json` and run_code
  give `ok`, `files` (`path`, `created`, `edits`, `added`, `removed`, `diff`) and `diagnostics`.
  `dry_run` does everything but write, and says so.
  - AC-010: Given a dry run, when it finishes, then it names the diff and every file is as it
    was.
- R-004: With `check`, the diagnostics of the changed files that have a language server follow
  the diff, as after `codeos edit replace`. Files without one (Markdown, TOML, JS without a
  server) are named as not checked.
  - AC-011: Given a Rust edit that breaks the code and `check`, then the answer has the error;
    given a TOML file, then it is listed as not checked.
- R-005: Writes are safe. Every file is read once, compared with the disk again just before
  the write (a file changed in between fails the call), written as a temporary file in its
  folder with its permissions, and renamed over it; if a rename fails the files already
  renamed are put back and created files removed. A symlink is written through: its target
  changes and the link stays. Line endings are kept: a file with CRLF only is matched and
  written with CRLF, `old` and `new` given with `\n`. A missing final newline stays missing.
  A file that is not UTF-8 fails the call. Hard links are not kept (the file becomes a new
  file); this is a known limit.
  - AC-012: Given a batch where the second rename fails, then the first file holds its old
    bytes again and a created file is gone.
  - AC-013: Given a file changed on disk after the read, then the call fails and writes
    nothing.
  - AC-014: Given a symlink to a file, then the target changes and the link is still a link;
    given a mode 0755 file, then it is still 0755.
  - AC-015: Given a CRLF file, a file with no final newline and a non-UTF-8 file, then CRLF is
    kept, the missing newline stays, and the non-UTF-8 file fails the call with its name.
- R-006: Paths are limited to the project folder (the nearest folder with `.git` above the
  working folder, else the working folder), after symlinks are resolved. Another path fails the
  call, unless `allow_outside: true` is given (not in `run_code`).
  - AC-016: Given `../x`, an absolute path elsewhere and a symlink pointing out of the
    project, then each fails, and with `allow_outside` the first two are written.
- R-007: `run_code` reads project files with `tools.read_file({file})` (`text`, `path`) and
  lists them with `tools.list_files({pattern?})` (project files that are not ignored by git,
  matching a glob, at most 2000), and writes only through `tools.edit_files`, with the same
  all-or-none rule, so an edit computed from the text of files is one call. They are
  limited to the project folder. No other way to write files exists.
  - AC-017: Given a script that lists `*.md` files, reads each and sends one `edit_files` with
    a computed `new`, then all files change; when one edit of the script's list fails, none.
  - AC-018: Given `tools.read_file` of a path outside the project, then it throws.
- R-008: `edit_files` is in the MCP tool list with a description of 300 characters or fewer
  that says when to use it instead of a script or `sed`, and `tools/list` with the
  instructions stays at most 20 KiB.
  - AC-019: Given the tool list, then `edit_files` is there with `edits` required, and the
    size test of mcp-code-mode.AC-001 passes.
- R-009: The tool is promoted: the MCP server instructions, docs/agents.md, the agent
  tutorial, README.md, `codeos --help` and the codeos-code-intel skill name `edit files` or
  `edit_files`; docs/agents.md, the tutorial and the skill show a Python script beside the
  same call and give the reasons.
  - AC-020: Given those files and the server instructions, then each names `edit files` or
    `edit_files`, and the three that show an example hold `python3` and `codeos edit files`.

## Success criteria

- SC-001: Redoing a 5-file Python edit from the transcript takes one call of fewer bytes
  than the script.

## Assumptions

- AS-001: An editor that has the file open reloads it, or warns when it has unsaved edits
  (`App::check_disk`); the tool does not know about open buffers.
- AS-002: The window between the second read and the rename is small enough that a writer
  inside it is not guarded against.
