# Structural edits

Code editing actions like IntelliJ's, for Go, Java and Rust, which their language servers
(gopls, jdtls, rust-analyzer) do not offer: put a list's items on one line or on separate
lines, move an item left or right, move a statement up or down, and surround lines with `if`,
`for` and the like or remove what surrounds them. Asked by 兴来大人 on 2026-12-15.

They work on the tree-sitter syntax tree (`src/structural.rs`) and are listed in Refactor /
Quick Fix (`Space a`) above the language server's actions, only where they apply at the
cursor. Each is also a Command Palette action that can be bound in `keybindings.toml`; there
are no new default keys.

## Requirements

- R-001: Put Arguments on Separate Lines puts each item of a one-line list on its own line,
  one indent unit deeper than the line the list opens on, with the closing bracket on its own
  line; Put Arguments on One Line joins a list written over several lines back, items
  separated by `, `. The lists are arguments, parameters, array, tuple and struct literals and
  Rust `use` lists. Each is one undo step and the cursor stays in the item it was in.
  - AC-001: Given `total(width, height, depth)` in Rust, when it is put on separate lines and
    then on one line, then the text is the same as before and the cursor is in `height` both
    times.
- R-002: A list put on separate lines ends with a trailing comma where the language needs or
  wants one: Go always (not in an import list), Rust always except after `..base`, Java only in
  array initializers. The file's indent is used (tabs in Go).
  - AC-002: Given a Go call, a Java call, a Java array initializer and a Rust struct literal
    with `..base`, when each is put on separate lines, then the commas follow the rules above.
- R-003: The edits act on the innermost list at the cursor. A list with a comment inside is
  not joined. A one-item Rust tuple keeps its comma.
  - AC-003: Given `a(1, b(2, 3))` with the cursor at `2`, when it is put on separate lines,
    then only `b`'s arguments move.
- R-004: Inside a Rust macro call (`println!`, `vec!`, `format!`), whose contents the parser
  sees only as tokens, the runs of tokens between top-level commas are the items; they get no
  trailing comma, since a macro decides its own syntax.
  - AC-004: Given `println!("{}", total(a, b + 1, 3))` with the cursor at `a`, when its
    arguments are put on separate lines, moved and joined, then the results are correct.
- R-005: Move Argument Left and Right swap the item at the cursor with its neighbor, keeping
  separators and line layout. At either end there is nothing to swap with and the action is
  not offered.
  - AC-005: Given `g(alpha, beta, gamma)` with the cursor in `beta`, when it moves right, then
    the call is `g(alpha, gamma, beta)` with the cursor still in `beta`.
- R-006: Move Statement Up and Down swap the statement, declaration, struct field, match arm
  or class member at the cursor with its neighbor in the same block. Doc comments and
  attributes (`///`, `#[...]`, Javadoc, `@Override`) directly above it move with it; blank
  lines between stay where they are.
  - AC-006: Given a Rust function with a doc comment and `#[inline]`, when it moves down past
    the next function, then its doc comment and attribute move with it.
- R-007: A Rust match arm with no comma gets one when another arm comes after it.
  - AC-007: Given a match whose last arm has no comma, when that arm moves up, then it ends
    with a comma.
- R-008: Remove Surrounding deletes the `if` (with no else), `for`, `while`, `loop`, bare
  block, or Java `try` (with empty catches) around the cursor and keeps its body one indent
  unit out. It is not offered where code would be lost: an `if` with an else, Go's
  `if x := f(); ...`, a `try` whose catch does something.
  - AC-008: Given the cursor inside an `if` body in Rust and a `for` body in Go, when the
    surrounding is removed, then the body stays, one level out; for an `if` with an else it is
    not offered.
- R-009: Surround With wraps the selected lines (any selection, also vim Visual and Visual
  Line) in a template chosen from a list titled Surround With: Rust `if`, `if let`, `for`,
  `while`, `loop`, block; Go `if`, `if err != nil`, `for`, `for range`, block; Java `if`,
  `for`, `while`, `try / catch`, block. The lines are indented one unit, vim goes to Insert on
  the first placeholder and Tab moves to the next; one undo takes back the wrap with what was
  typed into it.
  - AC-009: Given two Rust lines, when they are surrounded with `if`, then they sit indented in
    `if condition { }` with `condition` the first placeholder, and Remove Surrounding gives the
    lines back.
- R-010: Refactor / Quick Fix lists the structural edits that apply at the cursor first, then
  the language server's actions; with no server, or when the server answers with an error,
  the structural edits are listed alone.
  - AC-010: Given a Rust file with no language server running, when Refactor / Quick Fix
    opens at a call's argument, then it lists Put Arguments on Separate Lines and Move Argument
    Right, and choosing the first applies it.
