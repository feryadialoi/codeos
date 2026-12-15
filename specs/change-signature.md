# Change signature

Add or remove a function parameter and update every call site, from the command line and
as MCP tools, like IntelliJ's Change Signature. Asked by 兴来大人 on 2026-12-15.

`codeos edit add-param <file> <symbol> <param-text> --at <index> --value <expression>` and
`codeos edit remove-param <file> <symbol> <param-name>`. The symbol is a name path as in
`codeos edit replace`. The call sites come from the language server's references; the
parameter list and each argument list are edited on the tree-sitter syntax tree (the list
code of `src/structural.rs`, which also reads Rust macro token trees). The parameter is found
in the signature the way `rename-param` finds it.

## Requirements

- R-001: `add-param` inserts the parameter text into the declaration at index `--at` and the
  expression `--value` as the argument at the same index in every call, in every file, method
  calls (`x.f(a)`) included. The index counts parameters without the receiver (`self`, `cls`),
  so it is the same in the declaration and in a method call; a call written `Type::f(&x, a)`
  gets its argument one place later. An index equal to the parameter count appends. It then
  prints each file changed with the number of edits, then the diagnostics of those files.
  - AC-001: Given a Rust crate where `fn area(&self, w: u32)` is called as `s.area(2)` in
    `lib.rs` and in `other.rs` and as `Shape::area(&s, 3)`, when `add-param ... "h: u32" --at 1
    --value 5` runs, then the declaration is `area(&self, w: u32, h: u32)`, the calls are
    `s.area(2, 5)` and `Shape::area(&s, 3, 5)`, both files are listed, and the crate has no
    errors afterwards.
  - AC-002: Given a Go module where `func Sum(a int, b int) int` is called in two files, when
    `add-param Sum "c int" --at 0 --value 7` runs, then the declaration is
    `Sum(c int, a int, b int)`, every call starts with `7, `, and the module has no errors
    afterwards.
  - AC-003: Given a Go method `func (c Counter) Add(n int)` called as `c.Add(1)` in a second
    file, when `add-param Add "by int" --at 1 --value 2` runs, then the method and the call
    both get the new item last, and the module has no errors afterwards.
- R-002: `remove-param` removes the named parameter from the declaration and the argument at
  its index from every call. The parameter is found by name in the signature (`find_param`).
  Grouped Go parameters (`a, b int`) lose only the name.
  - AC-004: Given the Rust crate of AC-001, when `remove-param ... w` runs, then the
    declaration is `area(&self, ...)` without `w`, every call loses its first argument, and
    the crate has no errors afterwards.
  - AC-005: Given the Go module of AC-002, when `remove-param Sum b` runs, then the declaration
    is `Sum(a int)`, every call keeps only its first argument, and the module has no errors
    afterwards.
  - AC-006: Given a Go function `func Pair(a, b int)`, when `b` is removed, then it is
    `func Pair(a int)`, and when `a` is removed from it, it is `func Pair(b int)`.
- R-003: The edit refuses and changes nothing when a reference is not a call it can parse: a
  function used as a value (`apply(area)`), a call with fewer arguments than the index, or
  another declaration of the same name (a trait method's implementation). Each such place is
  listed as `path:line:column  why`. References inside `use` and `import` lines are not calls
  and are left alone.
  - AC-007: Given a Rust crate where `area` is also passed as a value, when `add-param` runs,
    then it fails, lists that place, and every file is byte for byte as before.
  - AC-008: Given a `remove-param` or `add-param` for a parameter or index that does not exist
    (`--at` past the count, a name the signature lacks), then it fails with a message and
    changes nothing.
- R-004: Calls inside a Rust macro (`println!("{}", f(a, b))`, `vec![f(a)]`), whose contents the
  parser sees only as tokens, are edited like any other call.
  - AC-009: Given `println!("{}", total(1, 2))` in a crate, when a parameter is added to
    `total` and then removed, then the macro's text is `total(1, 2, 9)` and then `total(1, 2)`
    again.
- R-005: Arguments written over several lines keep their layout: an added argument goes on its
  own line with the indent of its neighbors (and a trailing comma where the list has one), and
  a removed one takes its line with it.
  - AC-010: Given a call with one argument per line and a trailing comma, when a parameter is
    added last and then removed, then the text is as before.
- R-006: The edits understand the call and declaration syntax of Rust, Go, Java, TypeScript,
  JavaScript and Python: Rust `call_expression` with paths, fields and turbofish, Go
  `call_expression` with selectors, Java `method_invocation`, TypeScript and JavaScript
  `call_expression` with member access, Python `call` with attributes and a leading `self`
  or `cls`.
  - AC-011: Given a small source in each of the six languages, when the parameter list of the
    declaration and the argument list of a call are found for a name, then the list is the
    right one, a method call skips the receiver, and the item ranges are the text of the items.
- R-007: `--json` prints `{"ok", "op", "symbol", "path", "files": [{"path", "edits"}], "edits",
  "errors", "warnings", "diagnostics"}`; the command exits 0 when the edit was made, and 1 with
  the reason on stderr when it refused.
  - AC-012: Given AC-001 run with `--json`, then `files` lists both files with their number of
    edits and `errors` is 0.
- R-008: The MCP tools `add_param` (`file`, `symbol`, `param`, `at`, `value`) and `remove_param`
  (`file`, `symbol`, `param`) run the commands.
  - AC-013: Given the tool list and `command_for`, then `add_param` and `remove_param` are
    listed, write files, and map to `edit add-param` and `edit remove-param` with their flags.
- R-009: `docs/agents.md`, the tutorial `11-ai-agent-cli-and-mcp.md`, the skill
  `codeos-code-intel`, the README and the MCP instructions list the commands and the tools.
  - AC-014: Given those files, then each names `add-param`, `remove-param`, `add_param` and
    `remove_param` (the README names the commands).
