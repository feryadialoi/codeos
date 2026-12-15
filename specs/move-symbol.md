# Move symbol

Move a function, type or constant to another file and keep the project compiling, like
IntelliJ's Move. `codeos edit move-symbol <file> <symbol> <to-file> [--dry-run]` and the MCP
tool `move_symbol`. For Rust and Go. Asked by 兴来大人 on 2026-12-15.

The symbol is found as in `codeos edit replace` (a name path, `name@LINE` to pick one) and
leaves its file with its doc comments and attributes. It is added to the end of the target
file, which is created when it does not exist. Then the references are fixed, and the
command ends with the diagnostics of every file it touched.

## Requirements

- R-001: The symbol, with the doc comments and attributes directly above it, leaves its file
  and is appended to the target file after one blank line. A target that does not exist is
  created (Go: with the `package` clause of the source file). The source keeps no extra
  blank line where the symbol was.
  - AC-001: Given a Go function with a doc comment in `a.go` and a new `b.go` beside it, when
    it is moved, then `b.go` holds `package` and the function with its comment, `a.go` no
    longer has it, and `go build` passes.
  - AC-002: Given the same, when `--dry-run` is given, then no file changes and the output
    says what would move and where.
- R-002: Go, same package: nothing else needs fixing except imports. The imports the moved
  code needs are added to the target and the ones the source no longer uses are dropped, by
  the language server's organize imports.
  - AC-003: Given a Go function that uses `strings` and a target file with no imports, when
    it is moved, then the target imports `strings` and `go build` passes.
- R-003: Rust: the target is a module of the same crate. A `mod name;` line is added to the
  parent module's file when it is missing, and the module file is created when it does not
  exist. A private symbol that is used outside its own body becomes `pub(crate)`.
  - AC-004: Given `fn helper` in `src/lib.rs` used by `fn run` in the same file, when it is
    moved to a new `src/util.rs`, then `src/lib.rs` has `mod util;`, `helper` is
    `pub(crate)` in `src/util.rs`, and `cargo check` passes.
- R-004: Rust references that name a path are rewritten to the new module: a path in an
  expression or type (`crate::a::helper()`, `super::a::helper`), a `use` declaration, and an
  item in a `use` group, which leaves the group and gets its own `use` line.
  - AC-005: Given `use crate::a::helper;`, a call `crate::a::helper()` and `use
    crate::a::{helper, other};` in other files, when `helper` moves to module `c`, then they
    read `use crate::c::helper;`, `crate::c::helper()`, and `use crate::a::other;` plus `use
    crate::c::helper;`, and `cargo check` passes.
- R-005: Rust references with no path (the same module, or a glob import) get an import
  through the language server's quick fix, at each new error, until none is left or none can
  be fixed.
  - AC-006: Given `helper` used unqualified in the module it leaves, when it is moved to
    module `util`, then that file gets `use` for `helper` from `util` and `cargo check`
    passes.
- R-006: The command ends with the diagnostics of the source, the target and every file with
  a reference. When an error remains it lists them under "Not fixed", each as
  `path:line:column`, and the exit code is still 0 since the move was made.
  - AC-007: Given a moved Go function that calls a function that does not exist, when it is
    moved, then the output lists that call under "Not fixed" and the JSON `unfixed` has it.
- R-007: What cannot work reliably is refused with a message, and nothing changes: a
  language other than Rust and Go, a Go target in another package, a Rust target in another
  crate or with no parent module, the same file as target, a symbol inside another (a
  method in an `impl`, a field), a Go constant that depends on `iota`, and a symbol name
  that matches several (the candidates are listed, as in `codeos edit replace`).
  - AC-008: Given a Go target in another folder, a Rust method in an `impl`, a Python file
    and the same file as target, when each is moved, then each is refused with its reason
    and no file changes.
- R-008: The MCP tool `move_symbol` takes `file`, `symbol`, `to` and `dry_run`, and runs the
  same command; the docs, the tutorial, the README and the codeos-code-intel skill list the
  command and the tool.
  - AC-009: Given the tool name `move_symbol` with `file`, `symbol`, `to` and `dry_run`, when
    its command line is built, then it is `edit move-symbol <file> <symbol> <to>
    --dry-run`.
  - AC-010: Given the docs, the tutorial, the README and the skill, when they are read, then
    each lists `move-symbol` and `move_symbol`.
