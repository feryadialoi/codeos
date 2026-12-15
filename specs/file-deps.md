# File dependencies for agents

`codeos deps <file>` and the MCP tool `deps` answer which project files a file imports, which
packages outside the project it uses, and which project files import it. An agent asks it
before moving, splitting or deleting a file, to see what depends on it. Asked by 兴来大人 on
2026-12-15.

It reads source text only, with no language server and no daemon, so it answers at once. Paths
are printed relative to the project folder (the nearest folder with `Cargo.toml`, `go.mod`,
`package.json`, `pyproject.toml` or `.git`).

The import resolver for TypeScript and JavaScript is the one `src/related.rs` (`codeos verify
--related`) already used; it moved to `src/deps/js.rs` and `related.rs` calls it.

## Requirements

- R-001: `codeos deps <file>` prints three sections, `imports` (project files the file
  imports, as paths), `external` (packages outside the project) and `imported by` (project
  files that import it); each is sorted, with no repeats, and an empty section prints `none`.
  `--json` prints `{"ok": true, "file": ..., "imports": [...], "external": [...],
  "imported_by": [...]}`.
  - AC-001: Given a TypeScript file that imports one project file and one package, and is
    imported by one file, when `codeos deps` is run on it, then each section lists exactly
    those, and `--json` has the same lists.
  - AC-002: Given a file nothing imports and that imports nothing, then each section prints
    `none`.
- R-002: Rust: `mod name;` declarations (also `#[path = "..."]`), and `use` paths and paths
  written out in code (`crate::calls::query(..)`) starting with `crate::`, `super::`,
  `self::`, the crate's own name, or (in `use`) the name of a child module are
  resolved to the file that holds the module (`name.rs` or `name/mod.rs`, found from the
  importing file the way rustc does). A path into an inline module, a type or a function
  resolves to the file of the deepest module in it. `use` lists (`use crate::{a, b::c}`),
  `as` renames and globs are read. Crates named in the `Cargo.toml` dependencies, and `std`,
  `core` and `alloc`, are external.
  - AC-003: Given a crate with `mod b;` in `main.rs`, a file `b/mod.rs` and `b/c.rs` with
    `use super::d::Thing;` and `use crate::{e, f::g};`, when `codeos deps` is run on each
    file, then the imports and the imported-by lists match the module tree.
  - AC-004: Given `use serde::Serialize;` and `use std::fmt;` in a file, then `serde` and `std`
    are listed as external when `serde` is in `Cargo.toml`.
- R-003: Go: an import path inside the module named in `go.mod` resolves to the files of that
  package (its `.go` files without `_test.go`), listed as imports; every other import path is
  external. Imported by is every file, tests included, of a package that imports this file's
  package.
  - AC-005: Given a Go module with packages `a` and `b`, where `b` imports `a` and the
    standard library, when `codeos deps` is run on a file of `a` and a file of `b`, then `b`'s
    imports are the files of `a` with `fmt` external, and `a`'s file is imported by `b`'s
    files.
- R-004: TypeScript and JavaScript: relative imports with the extension tried and index files
  (`./x` for `x.ts`, `./x.js` for `x.ts`, `./dir` for `dir/index.ts`), and `tsconfig.json`
  `paths` aliases, are resolved to files; `import`, `export ... from`, `import()` and
  `require()` are read; any other specifier is an external package named by its first path
  part (`@scope/name` keeps both parts).
  - AC-006: Given `./x`, `./y.js`, `./dir`, `@/lib/z`, `lodash/fp` and `@scope/pkg/deep`
    imports, then the first four are project files and the last two are external `lodash` and
    `@scope/pkg`.
- R-005: Python: relative imports (`from . import x`, `from ..pkg import y`) resolve from the
  file's package, and absolute imports resolve under the project folder, its `src` folder or
  the folder above the file's top package, to `name.py` or `name/__init__.py`; `import a.b.c`
  and `from a.b import c` (a submodule `c` too) are read. An import that resolves to no
  project file is external, named by its first part.
  - AC-007: Given a package with `from .util import f`, `from . import models`,
    `import app.core.db` and `import os`, then `util.py`, `models.py` and `app/core/db.py` are
    imports and `os` is external; the imported-by list of `util.py` has the importing file.
- R-006: A file of a language this command does not read, a missing file, or a file outside any
  project is an error that says so, with exit code 1; bad usage exits with 2. Folders that are
  git-ignored (`node_modules`, `target`) are not searched for importers.
  - AC-008: Given a `.md` file, when `codeos deps` is run on it, then it fails with a message
    naming the supported languages, and a file under a git-ignored folder is never reported as
    an importer.
- R-007: The MCP tool `deps` takes `file` and answers as `codeos deps`.
  - AC-009: Given the tool call `deps {file}`, then it answers with the command's text, and
    the tool is in the tool list.
- R-008: End to end, `codeos deps` run as the built binary prints the three sections on a
  temporary project, and on this repository it finds that `src/query.rs` is imported by
  `src/main.rs`.
  - AC-010: Given the built binary and a temporary Go module, when `codeos deps <file> --json`
    is run, then the JSON lists match; and on this repository `src/query.rs` has `src/main.rs`
    in imported by and `src/cli.rs` in imports.
- R-009: `src/related.rs` and `codeos deps` share one JavaScript and TypeScript resolver.
  - AC-011: Given the source of `src/related.rs`, then it defines no import resolver of its
    own and calls `crate::deps::js`.
- R-010: `docs/agents.md`, the agent tutorial, `README.md` and the `codeos-code-intel` skill
  list the command and the tool.
  - AC-012: Given those four files, then each names `codeos deps` (the tool `deps` in the
    tutorial and the skill).
