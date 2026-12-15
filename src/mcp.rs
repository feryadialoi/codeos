//! `codeos mcp`: the language server answers as MCP tools, over stdio, for agents that call
//! tools rather than run commands (Claude Code, Codex, agy, opencode, pi). The tools answer
//! like the `codeos refs/def/hover/calls/impact/context/symbols/diagnostics/rename` commands and go through the
//! same per-project daemon, so warm servers answer at once.
//!
//! `codeos mcp install` registers the server with each of those agents that is installed.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use crate::cli::Sessions;
use crate::query;

const PROTOCOL: &str = "2025-06-18";

const INSTRUCTIONS: &str = "Language server answers for the code in this project: where a symbol is defined (definition), where the type of a variable or expression is defined (type_definition), \
every use of it (refs), the types that implement an interface or trait and the interfaces a type implements (implementations), its type and docs (hover), who calls a function or what it calls (calls), what depends on a function before you change it (impact), the neighborhood of a symbol as a graph (graph), everything about a symbol before editing it in one call (context), a file's outline or a project-wide symbol search (symbols), the files a file imports and the files that import it (deps), \
compile errors and warnings after an edit (diagnostics), every error and warning in the whole project (problems), whether a change is OK in one call (verify), a safe rename across files (rename), formatting only the lines you changed (format with changed: true), the language server's quick fixes and refactors (code_actions lists them, apply_code_action runs one), and edits aimed at a symbol by name (replace_symbol, insert_after_symbol, insert_before_symbol, rename_param, add_param, remove_param), moving a symbol to another file with its references fixed (move_symbol), deleting a symbol only when nothing uses it (safe_delete), unused imports removed and the rest sorted after an edit (organize_imports), and structural edits at a position (structural_edit); find searches code by its syntax tree (patterns like `$A.unwrap()`, no server needed) and syntax shows the nodes at a position. Prefer them to grep \
for code questions in Rust, Go, Python, TypeScript/JavaScript, Java, Swift, HTML, Robot Framework and Karate feature files. Lines and columns count from 1, \
columns in characters; paths may be relative to the project. The first call in a project waits for its server to \
start; later calls answer at once.";

fn position_schema(extra: Value) -> Value {
    let mut props = json!({
        "file": { "type": "string", "description": "The file, absolute or relative to the working directory" },
        "line": { "type": "integer", "minimum": 1, "description": "Line, from 1" },
        "column": { "type": "integer", "minimum": 1, "description": "Column, from 1, in characters, on the symbol's name" },
    });
    let mut required = vec![json!("file"), json!("line"), json!("column")];
    if let Some(e) = extra.as_object() {
        for (k, v) in e {
            props[k] = v["schema"].clone();
            if v["required"] == true {
                required.push(json!(k));
            }
        }
    }
    json!({ "type": "object", "properties": props, "required": required })
}

/// The extra arguments of the code action tools: the end of a range, and with `action` the
/// action to apply.
fn range_end_schema(action: bool) -> Value {
    let mut extra = json!({
        "end_line": { "schema": { "type": "integer", "minimum": 1, "description": "Line the selection ends on, from 1 (with end_column)" } },
        "end_column": { "schema": { "type": "integer", "minimum": 1, "description": "Column the selection ends on, from 1, in characters" } },
    });
    if action {
        extra["action"] = json!({ "schema": { "type": ["integer", "string"], "description": "The action's number in the listing, or its exact title" }, "required": true });
    }
    extra
}

fn symbol_schema(extra: Value) -> Value {
    let mut props = json!({
        "file": { "type": "string", "description": "The file, absolute or relative to the working directory" },
        "symbol": { "type": "string", "description": "The symbol's name path: parse, Table::row_of, \"impl Table/row_of\", tests::parse_works; name@LINE picks one of several with the same path" },
    });
    let mut required = vec![json!("file"), json!("symbol")];
    if let Some(e) = extra.as_object() {
        for (k, v) in e {
            props[k] = v["schema"].clone();
            if v["required"] == true {
                required.push(json!(k));
            }
        }
    }
    json!({ "type": "object", "properties": props, "required": required })
}

fn tools() -> Value {
    let read_only = json!({ "readOnlyHint": true, "openWorldHint": false });
    json!([
        {
            "name": "definition",
            "description": "Where the symbol at a position is defined: path:line:column and the line's text.",
            "inputSchema": position_schema(json!({})),
            "annotations": read_only,
        },
        {
            "name": "type_definition",
            "description": "From a variable, parameter or expression at a position to where its type is defined: path:line:column and the line's text. Use it when definition only reaches the variable's own declaration.",
            "inputSchema": position_schema(json!({})),
            "annotations": read_only,
        },
        {
            "name": "refs",
            "description": "Every reference to the symbol at a position, across the project, one path:line:column per line. Unlike grep it skips other symbols with the same name.",
            "inputSchema": position_schema(json!({})),
            "annotations": read_only,
        },
        {
            "name": "implementations",
            "description": "On an interface, trait or abstract method: the types and methods that implement it, across the project, path:line:column and the line's text. On a concrete type: the interfaces it implements (gopls) or its impl blocks (rust-analyzer). Use instead of refs to find implementations, since Go types implement interfaces without naming them.",
            "inputSchema": position_schema(json!({})),
            "annotations": read_only,
        },
        {
            "name": "hover",
            "description": "The type, signature and docs of the symbol at a position.",
            "inputSchema": position_schema(json!({})),
            "annotations": read_only,
        },
        {
            "name": "calls",
            "description": "The call hierarchy of the function at a position: who calls it (default), or with outgoing what it calls, as a tree depth levels deep. One path:line:column  name per call site, indented by depth. Unlike refs it lists only calls, each under the function they are in.",
            "inputSchema": position_schema(json!({
                "outgoing": { "schema": { "type": "boolean", "description": "What the function calls instead of who calls it" } },
                "depth": { "schema": { "type": "integer", "minimum": 1, "maximum": 3, "description": "Levels of calls to follow (default 1, at most 3)" } },
            })),
            "annotations": read_only,
        },
        {
            "name": "impact",
            "description": "Before changing a function: what depends on the symbol at a position. Its callers as a tree depth levels deep, the tests that reach it (any reference or caller inside a test function) with the command that runs each, and the files that use it with a reference count.",
            "inputSchema": position_schema(json!({
                "depth": { "schema": { "type": "integer", "minimum": 1, "maximum": 3, "description": "Levels of callers to follow (default 2, at most 3)" } },
            })),
            "annotations": read_only,
        },
        {
            "name": "graph",
            "description": "The neighborhood of the symbol at a position as a graph, never the whole project: the symbol, its callers and callees (depth levels of calls), and the types that implement it or the interfaces and impl blocks of a type. Nodes are path:line places; edges are calls (caller to callee) and implements (implementer to interface). format text (default) is an indented tree in sections, mermaid a flowchart LR, json {nodes, edges}.",
            "inputSchema": position_schema(json!({
                "depth": { "schema": { "type": "integer", "minimum": 1, "maximum": 3, "description": "Levels of calls to follow (default 1, at most 3)" } },
                "format": { "schema": { "type": "string", "enum": ["text", "mermaid", "json"], "description": "How the graph is printed (default text)" } },
            })),
            "annotations": read_only,
        },
        {
            "name": "context",
            "description": "Everything to know about the symbol at a position before editing it, in one call: where it is defined, signature and docs, the full source of the definition, the types it uses, its callers (one level, with the calling line) and the tests that reach it with the command that runs each. Fitted to a token budget; what did not fit is listed at the end so you can ask for it. Use instead of several definition, hover, refs and calls calls.",
            "inputSchema": position_schema(json!({
                "budget": { "schema": { "type": "integer", "minimum": 1, "description": "Tokens the answer may take, estimated as characters / 4 (default 4000)" } },
            })),
            "annotations": read_only,
        },
        {
            "name": "symbols",
            "description": "A file's outline: its declarations and the members of its types, nested, with their line ranges (no imports, locals or object-literal keys; all: true lists those too). With query, symbols matching it in the whole project instead.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": { "type": "string", "description": "A file; with query, any file of the project (it picks the language server)" },
                    "query": { "type": "string", "description": "Search the whole project for symbols matching this text" },
                    "all": { "type": "boolean", "description": "Every symbol the language server lists, imports and locals included" },
                },
                "required": ["file"],
            },
            "annotations": read_only,
        },
        {
            "name": "deps",
            "description": "The project files a file imports, the packages outside the project it uses, and the project files that import it (Rust, Go, TypeScript, JavaScript, Python). Read from the source, no language server: use it before moving, splitting or deleting a file to see what depends on it. Paths are relative to the project folder.",
            "inputSchema": {
                "type": "object",
                "properties": { "file": { "type": "string", "description": "The file, absolute or relative to the working directory" } },
                "required": ["file"],
            },
            "annotations": read_only,
        },
        {
            "name": "diagnostics",
            "description": "Errors and warnings in files, after the language server has checked them (it waits for a check to finish). Use after editing to see whether the code compiles.",
            "inputSchema": {
                "type": "object",
                "properties": { "files": { "type": "array", "items": { "type": "string" }, "minItems": 1, "description": "The files to check" } },
                "required": ["files"],
            },
            "annotations": read_only,
        },
        {
            "name": "problems",
            "description": "Every error and warning in the whole project, files nobody opened included (rust-analyzer's cargo check results too), sorted by file then line, then a count line (N errors, M warnings in K files); the first 500, and it says when there are more. Use to see what is broken across the project, where diagnostics needs the files named.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "dir": { "type": "string", "description": "The folder to check, absolute or relative to the working directory (default: the working directory); paths in the answer are relative to it" },
                    "severity": { "type": "string", "enum": ["error", "warning"], "description": "List only errors, or only warnings" },
                },
            },
            "annotations": read_only,
        },
        {
            "name": "debug_snapshot",
            "description": "Runs a test or the program under the debugger and, at each breakpoint hit, returns the call stack and the local variables (one level into structures), then continues, up to `hits` hits. In Rust a panic stops it too, so a failing test shows where it panicked and with what values. Use instead of adding prints and rerunning. Rust, C, C++, Swift (lldb-dap), Go (dlv), Python (debugpy).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "breakpoints": { "type": "array", "minItems": 1, "items": { "type": "string" }, "description": "Places to stop, each \"<file>:<line>\" with lines from 1" },
                    "when": { "type": "string", "description": "Stop only when this expression is true, in the debugger's language" },
                    "run": { "type": "string", "description": "\"<file>:<line>\" of the test to run, or of the program's code when the line is in no test. Default: the first breakpoint" },
                    "hits": { "type": "integer", "minimum": 1, "description": "Hits to record before stopping (default 3)" },
                    "timeout": { "type": "integer", "minimum": 1, "description": "Seconds to give the run, the build not counted (default 120)" },
                },
                "required": ["breakpoints"],
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": false },
        },
        {
            "name": "test",
            "description": "Runs the test at a line, every test in a file, or (changed: true) the tests of the files changed in git, with the project's own tool (cargo test, go test, pytest, jest, vitest, bun test) and returns PASSED or FAILED, each failure as path:line with its message (the assertion and its values), and the output's tail when something failed. Use instead of running the test tool yourself: no filter syntax to know and no long output to search. On a failure, debug_snapshot on the same test shows the values on the way there.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": { "type": "string", "description": "The test file, relative to the project or absolute; not needed with changed" },
                    "line": { "type": "integer", "minimum": 1, "description": "A line inside the test to run; leave it out to run every test in the file" },
                    "changed": { "type": "boolean", "description": "Run the tests of the files changed in git (uncommitted, staged, untracked) instead of one file: a test file runs its tests, a Rust source file its module's tests, a Go file its package" },
                    "base": { "type": "string", "description": "With changed: also the files changed since the merge base of this git ref and HEAD" },
                    "root": { "type": "string", "description": "With changed: a folder in the git repository to work on, when it is not the session's folder (a repository nested below it, a worktree). Default: the session's folder" },
                    "timeout": { "type": "integer", "minimum": 1, "description": "Seconds before each run is stopped, the build counted (default 600)" },
                },
                "required": [],
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": false },
        },
        {
            "name": "verify",
            "description": "Is my change OK? Run after editing. For the files changed in git it returns VERIFY PASSED or VERIFY FAILED with counts, then the compile errors and warnings (path:line:column), the tests of the changed files (as the test tool with changed: true runs them, each failure with its message), and the changed functions that have a caller in a file the tests did not run. Use instead of running diagnostics, test and calls yourself.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "base": { "type": "string", "description": "Also count the files changed since the merge base of this git ref and HEAD" },
                    "related": { "type": "boolean", "description": "Also run the JS/TS test files that import a changed file, directly or through other files (up to 5 imports away), so its callers are tested" },
                    "root": { "type": "string", "description": "A folder in the git repository to work on, when it is not the session's folder (a repository nested below it, a worktree). Default: the session's folder" },
                    "timeout": { "type": "integer", "minimum": 1, "description": "Seconds before each test run is stopped, the build counted (default 600)" },
                    "verbose": { "type": "boolean", "description": "Also list the changed files counted, the source files the tests reached, and every untested caller (by default a function's callers past the first 5 are counted)" },
                },
                "required": [],
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": false },
        },
        {
            "name": "shape_check",
            "description": "The person's wanted outputs (shapes): each is a command and the output they edited it to print (codeos shape new, then their edit). Returns SHAPE PASSED, or for each that differs the lines to add (+) and to drop (-), with the line in the wanted output. That difference is your task: change the code, never the .out file, until this passes. {{any}} in a wanted line matches any text.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "dir": { "type": "string", "description": "A folder or file of the project (default: this one)" },
                    "names": { "type": "array", "items": { "type": "string" }, "description": "Only these shapes (default: all)" },
                },
                "required": [],
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": true },
        },
        {
            "name": "review_comments",
            "description": "The person's review comments on this branch's work: those written on a hunk in CodeOS's Review Agent Work, and annotations written on lines of any file in the editor (listed as file:first-last). Each has its number, place, the comment, and the hunk or lines it is about. Check after reporting work for review, when the person says they left comments or annotations, and before starting work in a checkout they edit in CodeOS. Do each, then mark it with review_done.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "all": { "type": "boolean", "description": "Done comments too" },
                    "branch": { "type": "string", "description": "Another branch than the one checked out here" },
                },
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": false },
        },
        {
            "name": "review_done",
            "description": "Marks a review comment or annotation done once its change is made, with an optional reply the person sees under it in the review, or after the annotated lines in the editor.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "minimum": 1, "description": "The comment's number" },
                    "reply": { "type": "string", "description": "What was changed, or why not" },
                    "branch": { "type": "string", "description": "Another branch than the one checked out here" },
                },
                "required": ["id"],
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
        },
        {
            "name": "code_actions",
            "description": "Lists the quick fixes and refactors the language server offers at a position or range (add a missing import, extract a variable, inline a function, ...), numbered, with kind, title and the diagnostic each fixes. Give end_line and end_column to cover a selection, which refactors like extract need. Apply one with apply_code_action.",
            "inputSchema": position_schema(range_end_schema(false)),
            "annotations": read_only,
        },
        {
            "name": "apply_code_action",
            "description": "Applies one code action from code_actions at the same position or range, by its number or exact title, and saves the files. Returns the files and lines changed and the diagnostics after. Positions must match the listing: the numbers follow it.",
            "inputSchema": position_schema(range_end_schema(true)),
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false },
        },
        {
            "name": "rename",
            "description": "Renames the symbol at a position everywhere the language server knows it is used, and saves the files. Reports the files changed and mentions it could not rename (comments, strings). Set dry_run to only see what would change.",
            "inputSchema": position_schema(json!({
                "new_name": { "schema": { "type": "string", "description": "The new name" }, "required": true },
                "dry_run": { "schema": { "type": "boolean", "description": "Only report what would change" } },
            })),
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
        },
        {
            "name": "replace_symbol",
            "description": "Replaces a whole symbol (function, method, struct, ...) with text, its doc comments and attributes directly above it included. The symbol is a name path (parse, Table::row_of, \"impl Table/row_of\", tests::parse_works) resolved through the language server, so no whitespace or duplicated line can make it fail. The text is re-indented to the symbol. Returns the lines changed and the file's diagnostics after the edit. Prefer it to text edits for whole functions.",
            "inputSchema": symbol_schema(json!({ "text": { "schema": { "type": "string", "description": "The new symbol, with its doc comments and attributes" }, "required": true } })),
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": true, "openWorldHint": false },
        },
        {
            "name": "insert_after_symbol",
            "description": "Inserts text as a sibling right after a symbol, one blank line between, indented like it. The symbol is a name path as in replace_symbol. Returns the lines written and the file's diagnostics after the edit.",
            "inputSchema": symbol_schema(json!({ "text": { "schema": { "type": "string", "description": "What to insert" }, "required": true } })),
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false },
        },
        {
            "name": "insert_before_symbol",
            "description": "Inserts text as a sibling right before a symbol (above its doc comments), one blank line between, indented like it. The symbol is a name path as in replace_symbol. Returns the lines written and the file's diagnostics after the edit.",
            "inputSchema": symbol_schema(json!({ "text": { "schema": { "type": "string", "description": "What to insert" }, "required": true } })),
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false },
        },
        {
            "name": "rename_param",
            "description": "Renames a parameter of a function, found by name in its signature, everywhere the language server knows it is used (through the same path as rename). The function is a name path as in replace_symbol. Returns the files changed and the file's diagnostics after the edit.",
            "inputSchema": symbol_schema(json!({
                "param": { "schema": { "type": "string", "description": "The parameter's current name" }, "required": true },
                "new_name": { "schema": { "type": "string", "description": "The new name" }, "required": true },
            })),
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false },
        },
        {
            "name": "add_param",
            "description": "Adds a parameter to a function and an argument to every call of it, found through the language server (method calls and calls inside Rust macros included). The function is a name path as in replace_symbol. at is the new parameter's index, not counting self or cls; value is the argument every call gets. Refuses and changes nothing, listing the places, when a use is not a call it can edit. Returns the files changed and their diagnostics after the edit.",
            "inputSchema": symbol_schema(json!({
                "param": { "schema": { "type": "string", "description": "The parameter as written in the declaration, e.g. \"limit: u32\"" }, "required": true },
                "at": { "schema": { "type": "integer", "minimum": 0, "description": "Index of the new parameter; the parameter count appends" }, "required": true },
                "value": { "schema": { "type": "string", "description": "The expression every call passes for it" }, "required": true },
            })),
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false },
        },
        {
            "name": "remove_param",
            "description": "Removes a parameter, found by name in the function's signature, and its argument from every call of the function. The function is a name path as in replace_symbol. Refuses and changes nothing, listing the places, when a use is not a call it can edit. Returns the files changed and their diagnostics after the edit.",
            "inputSchema": symbol_schema(json!({ "param": { "schema": { "type": "string", "description": "The parameter's name" }, "required": true } })),
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false },
        },
        {
            "name": "move_symbol",
            "description": "Moves a function, type or constant to another file and keeps the project compiling, like IntelliJ's Move: the symbol with its doc comments and attributes goes to the end of the target file (created if missing), then references are fixed. Rust: the target is a module of the same crate; mod lines, paths and use lines are updated and missing imports added by the language server's quick fix. Go: the target is a file of the same package; imports are organized. Other languages are refused. Returns what changed and the diagnostics, with any error left listed under Not fixed. Set dry_run to only see the plan.",
            "inputSchema": symbol_schema(json!({
                "to": { "schema": { "type": "string", "description": "The file the symbol goes to, relative to the working directory or absolute; it may not exist yet" }, "required": true },
                "dry_run": { "schema": { "type": "boolean", "description": "Only report what would change" }, "required": false },
            })),
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false },
        },
        {
            "name": "safe_delete",
            "description": "Deletes a symbol (with its doc comments and attributes) only when nothing uses it. The symbol is a name path as in replace_symbol. Uses come from the language server, without the symbol's own declaration and uses inside its own body (recursion). With uses, or implementations for a trait or interface, nothing is deleted and each is listed as path:line:column and the line's text (an error result). Set force to delete anyway: the places that now break are listed. Returns the lines removed and the file's diagnostics after the edit.",
            "inputSchema": symbol_schema(json!({ "force": { "schema": { "type": "boolean", "description": "Delete although the symbol is used" } } })),
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false },
        },
        {
            "name": "move",
            "description": "Moves or renames a file or folder and updates what refers to it through the language server: Rust mod declarations and paths (rust-analyzer), TypeScript and JavaScript import paths (tsc --lsp, typescript-language-server). Use instead of mv or git mv, which leave those references broken. Reports each reference changed. Set dry_run to only see them.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "from": { "type": "string", "description": "The file or folder, relative to the project or absolute" },
                    "to": { "type": "string", "description": "Where it goes; its folders are created" },
                    "dry_run": { "type": "boolean", "description": "Only report what would change" },
                },
                "required": ["from", "to"],
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false },
        },
        {
            "name": "structural_edit",
            "description": "Structural edits on the syntax tree of a Rust, Go or Java file, the ones the editor offers in Refactor / Quick Fix, at a position, no language server needed. action: split-args (put the arguments, parameters or literal items of the list at the position on separate lines), join-args (back on one line), arg-left, arg-right (swap the argument with its neighbor), statement-up, statement-down (swap the statement or member with its neighbor, doc comments and attributes with it), remove-surrounding (take the if, for, while, loop, block or try around the position away, keeping its body), surround (wrap line to end_line in the template named by with: Rust if, if let, for, while, loop, block; Go if, if err != nil, for, for range, block; Java if, for, while, try, block), or list (the actions that apply at the position). Saves the file and returns the lines changed; an action that does not apply is an error and changes nothing.",
            "inputSchema": position_schema(json!({
                "action": { "schema": { "type": "string", "description": "split-args, join-args, arg-left, arg-right, statement-up, statement-down, remove-surrounding, surround or list" }, "required": true },
                "with": { "schema": { "type": "string", "description": "For surround: the template, such as if, for, while, try or block" } },
                "end_line": { "schema": { "type": "integer", "minimum": 1, "description": "For surround: the last line to wrap; the default is the line of the position" } },
            })),
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false },
        },
        {
            "name": "find",
            "description": "Finds code by its syntax tree, with no language server. The pattern is code with metavariables: $X matches one node, $$$ any run of nodes, the same $X twice must match equal text; whitespace and comments never matter (`$A.unwrap()`, `if err != nil { return $ERR }`, `foo($A, $$$)`). A pattern that starts with ( is a tree-sitter query with @captures. One path:line:column and the line per match, with what each metavariable matched. Unlike grep it ignores formatting and never matches inside strings or comments.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "paths": { "type": "array", "items": { "type": "string" }, "description": "Files and folders to search (folders honor .gitignore); default the working directory" },
                    "pattern": { "type": "string", "description": "The code pattern, or a tree-sitter query" },
                    "lang": { "type": "string", "description": "rust, go, ts, tsx, js, python, java ...; needed when the files hold several languages" },
                },
                "required": ["pattern"],
            },
            "annotations": read_only,
        },
        {
            "name": "syntax",
            "description": "The syntax nodes around a position, innermost first: kind, line range and the first line of each. Shows what a tree-sitter query or find pattern must name.",
            "inputSchema": position_schema(json!({})),
            "annotations": read_only,
        },
        {
            "name": "format",
            "description": "Formats files and saves them. With changed: true only the lines changed against git (HEAD, uncommitted changes included, or the merge base with base) are formatted, through the language server's range formatting; the rest of the file is never touched. Use changed: true on files you edited, never format a whole file you only changed in part. A server that cannot format ranges is reported and the file left as it was. Returns each file with the lines formatted.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "files": { "type": "array", "items": { "type": "string" }, "description": "The files to format, relative to the project or absolute" },
                    "changed": { "type": "boolean", "description": "Only the lines changed against git" },
                    "base": { "type": "string", "description": "With changed: also the lines changed since the merge base of this git ref and HEAD" },
                },
                "required": ["files"],
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
        },
        {
            "name": "organize_imports",
            "description": "Removes the unused imports of files and sorts the rest through the language server (source.organizeImports), saves each file and lists the lines it removed and added, or says it is already organized. Use after an edit that added or dropped a use of an import. A server without it (rust-analyzer) is reported for that file only.",
            "inputSchema": {
                "type": "object",
                "properties": { "files": { "type": "array", "items": { "type": "string" }, "minItems": 1, "description": "The files to organize" } },
                "required": ["files"],
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
        },
    ])
}

fn text_result(text: String, error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": error })
}

fn string_arg(args: &Value, key: &str) -> Result<String, String> {
    args[key].as_str().filter(|s| !s.is_empty()).map(String::from).ok_or_else(|| format!("{key} is required"))
}

fn position_arg(args: &Value) -> Result<String, String> {
    let file = string_arg(args, "file")?;
    let n = |k: &str| args[k].as_u64().filter(|n| *n >= 1).ok_or_else(|| format!("{k} is required, from 1"));
    Ok(format!("{file}:{}:{}", n("line")?, n("column")?))
}

/// The command-line arguments a tool call stands for: the command and its list.
fn command_for(name: &str, args: &Value) -> Result<(&'static str, Vec<String>), String> {
    Ok(match name {
        "definition" => ("def", vec![position_arg(args)?]),
        "type_definition" => ("typedef", vec![position_arg(args)?]),
        "refs" => ("refs", vec![position_arg(args)?]),
        "implementations" => ("impl", vec![position_arg(args)?]),
        "hover" => ("hover", vec![position_arg(args)?]),
        "calls" => {
            let mut list = vec![position_arg(args)?];
            if args["outgoing"] == true {
                list.push("--outgoing".into());
            }
            if let Some(n) = args["depth"].as_u64() {
                list.extend(["--depth".to_string(), n.to_string()]);
            }
            ("calls", list)
        }
        "impact" => {
            let mut list = vec![position_arg(args)?];
            if let Some(n) = args["depth"].as_u64() {
                list.extend(["--depth".to_string(), n.to_string()]);
            }
            ("impact", list)
        }
        "graph" => {
            let mut list = vec![position_arg(args)?];
            if let Some(n) = args["depth"].as_u64() {
                list.extend(["--depth".to_string(), n.to_string()]);
            }
            if let Some(f) = args["format"].as_str().filter(|f| !f.is_empty()) {
                list.extend(["--format".to_string(), f.to_string()]);
            }
            ("graph", list)
        }
        "context" => {
            let mut list = vec![position_arg(args)?];
            if let Some(n) = args["budget"].as_u64() {
                list.extend(["--budget".to_string(), n.to_string()]);
            }
            ("context", list)
        }
        "symbols" => {
            let mut list = vec![string_arg(args, "file")?];
            if let Some(q) = args["query"].as_str().filter(|q| !q.is_empty()) {
                list.extend(["--query".to_string(), q.to_string()]);
            }
            if args["all"] == true {
                list.push("--all".to_string());
            }
            ("symbols", list)
        }
        "diagnostics" => {
            let files: Vec<String> = args["files"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(String::from)).collect();
            if files.is_empty() {
                return Err("files is required: a list of at least one file".into());
            }
            ("diagnostics", files)
        }
        "organize_imports" => {
            let files: Vec<String> = args["files"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(String::from)).collect();
            if files.is_empty() {
                return Err("files is required: a list of at least one file".into());
            }
            ("imports", files)
        }
        "problems" => {
            let mut list: Vec<String> = args["dir"].as_str().filter(|d| !d.is_empty()).map(String::from).into_iter().collect();
            if let Some(s) = args["severity"].as_str().filter(|s| !s.is_empty()) {
                list.extend(["--severity".to_string(), s.to_string()]);
            }
            ("problems", list)
        }
        "debug_snapshot" => {
            let breaks: Vec<String> = args["breakpoints"].as_array().into_iter().flatten().filter_map(|b| b.as_str().map(String::from)).collect();
            if breaks.is_empty() {
                return Err("breakpoints is required: a list of \"<file>:<line>\"".into());
            }
            let mut list: Vec<String> = breaks.into_iter().flat_map(|b| ["--break".to_string(), b]).collect();
            for (key, flag) in [("when", "--when"), ("run", "--run")] {
                if let Some(v) = args[key].as_str().filter(|v| !v.is_empty()) {
                    list.extend([flag.to_string(), v.to_string()]);
                }
            }
            for (key, flag) in [("hits", "--hits"), ("timeout", "--timeout")] {
                if let Some(n) = args[key].as_u64() {
                    list.extend([flag.to_string(), n.to_string()]);
                }
            }
            ("debug", list)
        }
        "replace_symbol" | "insert_after_symbol" | "insert_before_symbol" => {
            let op = match name {
                "replace_symbol" => "replace",
                "insert_after_symbol" => "insert-after",
                _ => "insert-before",
            };
            ("edit", vec![op.into(), string_arg(args, "file")?, string_arg(args, "symbol")?, "--text".into(), string_arg(args, "text")?])
        }
        "safe_delete" => {
            let mut list = vec!["safe-delete".to_string(), string_arg(args, "file")?, string_arg(args, "symbol")?];
            if args["force"] == true {
                list.push("--force".into());
            }
            ("edit", list)
        }
        "rename_param" => (
            "edit",
            vec!["rename-param".into(), string_arg(args, "file")?, string_arg(args, "symbol")?, string_arg(args, "param")?, string_arg(args, "new_name")?],
        ),
        "code_actions" | "apply_code_action" => {
            let mut list = vec![position_arg(args)?];
            match (args["end_line"].as_u64(), args["end_column"].as_u64()) {
                (Some(l), Some(c)) => list.extend(["--end".to_string(), format!("{l}:{c}")]),
                (None, None) => {}
                _ => return Err("end_line and end_column go together".into()),
            }
            if name == "apply_code_action" {
                let action = match &args["action"] {
                    Value::Number(n) => n.to_string(),
                    Value::String(s) if !s.is_empty() => s.clone(),
                    _ => return Err("action is required: a number from code_actions or an exact title".into()),
                };
                list.extend(["--apply".to_string(), action]);
            }
            ("fix", list)
        }
        "add_param" => {
            let at = args["at"].as_u64().ok_or("at is required, from 0")?;
            (
                "edit",
                vec!["add-param".into(), string_arg(args, "file")?, string_arg(args, "symbol")?, string_arg(args, "param")?, "--at".into(), at.to_string(), "--value".into(), string_arg(args, "value")?],
            )
        }
        "remove_param" => ("edit", vec!["remove-param".into(), string_arg(args, "file")?, string_arg(args, "symbol")?, string_arg(args, "param")?]),
        "move_symbol" => {
            let mut list = vec!["move-symbol".into(), string_arg(args, "file")?, string_arg(args, "symbol")?, string_arg(args, "to")?];
            if args["dry_run"] == true {
                list.push("--dry-run".into());
            }
            ("edit", list)
        }
        "rename" => {
            let mut list = vec![position_arg(args)?, string_arg(args, "new_name")?, "--json".into()];
            if args["dry_run"] == true {
                list.push("--dry-run".into());
            }
            ("rename", list)
        }
        "format" => {
            let mut list: Vec<String> = args["files"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(String::from)).collect();
            if list.is_empty() {
                return Err("files is required: a list of at least one file".into());
            }
            if args["changed"] == true {
                list.push("--changed".into());
                if let Some(b) = args["base"].as_str().filter(|b| !b.is_empty()) {
                    list.extend(["--base".to_string(), b.to_string()]);
                }
            }
            ("format", list)
        }
        other => return Err(format!("unknown tool {other}")),
    })
}

/// Runs one tool. Queries go through the project's daemon, else this process's own
/// servers (kept between calls); rename runs `codeos rename` as a child, since it prints.
fn call(name: &str, args: &Value, sessions: &mut Sessions) -> Value {
    if let Some(result) = review_tool(name, args) {
        return result;
    }
    if name == "test" {
        return test_tool(args);
    }
    if name == "verify" {
        let timeout = std::time::Duration::from_secs(args["timeout"].as_u64().unwrap_or(600));
        return match crate::verify::run(args["base"].as_str().filter(|b| !b.is_empty()), root_arg(args).as_deref(), args["related"] == true, timeout, false, sessions) {
            Ok(r) => text_result(crate::verify::text(&r, args["verbose"] == true), false),
            Err(e) => text_result(e, true),
        };
    }
    if name == "shape_check" {
        let top = crate::shape::top(args["dir"].as_str().filter(|d| !d.is_empty()).map(std::path::Path::new));
        let names: Vec<String> = args["names"].as_array().map(|a| a.iter().filter_map(|n| n.as_str().map(str::to_string)).collect()).unwrap_or_default();
        return match crate::shape::check(&top, &names) {
            Ok(c) => text_result(crate::shape::text(&c), false),
            Err(e) => text_result(e, true),
        };
    }
    if name == "structural_edit" {
        return match crate::structcli::tool(args) {
            Ok(out) => text_result(out.text, false),
            Err(e) => text_result(e, true),
        };
    }
    if name == "find" {
        return match crate::structfind::request_from(args).and_then(|r| crate::structfind::find(&r)) {
            Ok(report) => text_result(crate::structfind::text(&report), false),
            Err(e) => text_result(e, true),
        };
    }
    if name == "syntax" {
        return match crate::structfind::syntax_tool(args) {
            Ok(text) => text_result(text, false),
            Err(e) => text_result(e, true),
        };
    }
    if name == "deps" {
        return match string_arg(args, "file").and_then(|file| crate::deps::query(&file)) {
            Ok(out) => text_result(out.text, false),
            Err(e) => text_result(e, true),
        };
    }
    if name == "move" {
        return match (string_arg(args, "from"), string_arg(args, "to")) {
            (Ok(from), Ok(to)) => match crate::mv::run(&from, &to, args["dry_run"] == true) {
                Ok(report) => text_result(report.text, false),
                Err(e) => text_result(e, true),
            },
            (Err(e), _) | (_, Err(e)) => text_result(e, true),
        };
    }
    let (command, list) = match command_for(name, args) {
        Ok(c) => c,
        Err(e) => return text_result(e, true),
    };
    if command == "rename" {
        return rename(&list);
    }
    if command == "fix" {
        // In this process, so the servers it started stay warm for the next call.
        return match crate::codeaction::parse(&list).and_then(|o| crate::codeaction::query(sessions, &o)) {
            Ok(out) => text_result(out.text, false),
            Err(e) => text_result(e, true),
        };
    }
    if command == "debug" {
        return match crate::snapshot::options(&list).and_then(|o| crate::snapshot::run(&o)) {
            Ok(r) => text_result(crate::snapshot::text(&r), false),
            Err(e) => text_result(e, true),
        };
    }
    let result = match crate::daemon::ask(command, &list) {
        Some(answer) => answer,
        None => query::args(&list).and_then(|a| query::answer(command, &a, sessions)),
    };
    match result {
        Ok(out) if out.json["ok"] == false => text_result(out.text, true),
        Ok(out) if out.text.is_empty() => text_result("nothing found".into(), false),
        // `ok: false` is a refusal (safe_delete found uses): the text lists them.
        Ok(out) => text_result(out.text, out.json["ok"] == false),
        Err(e) => text_result(e, true),
    }
}

/// review_comments and review_done, answered here from the working folder's repository.
fn review_tool(name: &str, args: &Value) -> Option<Value> {
    let cwd = std::env::current_dir().unwrap_or_default();
    let branch = args["branch"].as_str().filter(|b| !b.is_empty());
    let result = match name {
        "review_comments" => crate::comments::list(&cwd, branch, args["all"] == true).map(|(text, _)| text),
        "review_done" => match args["id"].as_u64() {
            Some(id) => crate::comments::done(&cwd, branch, id as u32, args["reply"].as_str()),
            None => Err("id is required: the comment's number".into()),
        },
        _ => return None,
    };
    Some(match result {
        Ok(text) => text_result(text, false),
        Err(e) => text_result(e, true),
    })
}

/// The `root` argument of verify and test: a folder in the git repository to work on, for a
/// repository other than the session's folder (one nested below it, a worktree).
fn root_arg(args: &Value) -> Option<std::path::PathBuf> {
    args["root"].as_str().filter(|r| !r.is_empty()).map(std::path::PathBuf::from)
}

/// test: runs it here; a failing test is an answer, not a tool error.
fn test_tool(args: &Value) -> Value {
    if args["changed"].as_bool() == Some(true) {
        let timeout = std::time::Duration::from_secs(args["timeout"].as_u64().unwrap_or(600));
        return match crate::testcli::run_changed(args["base"].as_str().filter(|b| !b.is_empty()), root_arg(args).as_deref(), timeout) {
            Ok(c) => text_result(crate::testcli::changed_text(&c), false),
            Err(e) => text_result(e, true),
        };
    }
    let Some(file) = args["file"].as_str().filter(|f| !f.is_empty()) else {
        return text_result("file is required: the test file (or changed: true)".into(), true);
    };
    let line = args["line"].as_u64().map(|l| l as usize);
    let timeout = std::time::Duration::from_secs(args["timeout"].as_u64().unwrap_or(600));
    match crate::testcli::run(file, line, timeout) {
        Ok(o) => text_result(crate::testcli::text(&o), false),
        Err(e) => text_result(e, true),
    }
}

fn rename(list: &[String]) -> Value {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => return text_result(format!("can't find the codeos binary: {e}"), true),
    };
    match Command::new(exe).arg("rename").args(list).output() {
        Ok(out) => {
            let reply: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
            if reply["ok"] == true {
                text_result(rename_text(&reply), false)
            } else {
                let error = reply["error"].as_str().map(String::from).unwrap_or_else(|| String::from_utf8_lossy(&out.stderr).trim().to_string());
                text_result(error, true)
            }
        }
        Err(e) => text_result(format!("codeos rename: {e}"), true),
    }
}

fn rename_text(r: &Value) -> String {
    let verb = if r["dry_run"] == true { "Would rename" } else { "Renamed" };
    let files = r["files"].as_array().cloned().unwrap_or_default();
    let mut out = format!("{verb} {} to {}: {} edits in {} files\n", r["old_name"].as_str().unwrap_or(""), r["new_name"].as_str().unwrap_or(""), r["edits"], files.len());
    for f in &files {
        out.push_str(&format!("  {}  {}\n", f["path"].as_str().unwrap_or(""), f["edits"]));
    }
    let left = r["leftovers"].as_array().cloned().unwrap_or_default();
    if !left.is_empty() {
        out.push_str(&format!("Not renamed: {} mentions the language server does not track (comments, strings); change them by hand if they mean this symbol\n", left.len()));
        for l in &left {
            out.push_str(&format!("  {}:{}  {}\n", l["path"].as_str().unwrap_or(""), l["line"], l["text"].as_str().unwrap_or("")));
        }
    }
    out
}

/// The reply to one JSON-RPC message, None for a notification.
fn handle(msg: &Value, sessions: &mut Sessions) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let method = msg["method"].as_str().unwrap_or("");
    let result = match method {
        "initialize" => {
            let asked = msg["params"]["protocolVersion"].as_str().unwrap_or(PROTOCOL);
            Ok(json!({
                "protocolVersion": asked,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "codeos", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools() })),
        "tools/call" => {
            let name = msg["params"]["name"].as_str().unwrap_or("");
            let args = msg["params"].get("arguments").cloned().unwrap_or(json!({}));
            Ok(call(name, &args, sessions))
        }
        _ => Err(json!({ "code": -32601, "message": format!("method not found: {method}") })),
    };
    Some(match result {
        Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
        Err(e) => json!({ "jsonrpc": "2.0", "id": id, "error": e }),
    })
}

/// Serves MCP on stdin and stdout until stdin closes.
pub fn serve() -> i32 {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    let mut sessions = Sessions::default();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(&msg, &mut sessions),
            Err(e) => Some(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": format!("parse error: {e}") } })),
        };
        if let Some(reply) = reply
            && writeln!(stdout, "{reply}").and_then(|_| stdout.flush()).is_err()
        {
            break;
        }
    }
    0
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()))
}

/// Sets `.<path...>.codeos = entry` in a JSON config file, keeping the rest; whether it was
/// already there.
fn json_entry(file: &Path, path: &[&str], entry: Value, empty: Value) -> Result<bool, String> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let mut root: Value = if text.trim().is_empty() { empty } else { serde_json::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))? };
    let mut slot = &mut root;
    for key in path {
        if !slot.get(*key).is_some_and(Value::is_object) {
            slot[*key] = json!({});
        }
        slot = &mut slot[*key];
    }
    if slot.get("codeos") == Some(&entry) {
        return Ok(true);
    }
    slot["codeos"] = entry;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let pretty = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    std::fs::write(file, pretty + "\n").map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(false)
}

fn run_cli(program: &str, args: &[&str]) -> Result<(), String> {
    let out = Command::new(program).args(args).output().map_err(|e| format!("{program}: {e}"))?;
    if out.status.success() { Ok(()) } else { Err(format!("{program} {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim())) }
}

fn registered_with(program: &str, args: &[&str]) -> bool {
    Command::new(program).args(args).output().is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains("codeos"))
}

/// Registers `codeos mcp` with one agent; what was done.
fn install_for(agent: &str, bin: &str, home: &Path) -> Result<String, String> {
    match agent {
        "claude" => {
            if registered_with("claude", &["mcp", "get", "codeos"]) {
                return Ok("already registered".into());
            }
            run_cli("claude", &["mcp", "add", "--scope", "user", "codeos", "--", bin, "mcp"]).map(|_| "registered (user scope)".into())
        }
        "codex" => {
            if registered_with("codex", &["mcp", "get", "codeos"]) {
                return Ok("already registered".into());
            }
            run_cli("codex", &["mcp", "add", "codeos", "--", bin, "mcp"]).map(|_| "registered".into())
        }
        "agy" => {
            if registered_with("agy", &["mcp", "list"]) {
                return Ok("already registered".into());
            }
            run_cli("agy", &["mcp", "add", "codeos", bin, "mcp"]).map(|_| "registered".into())
        }
        "opencode" => {
            let file = opencode_file(home);
            let entry = json!({ "type": "local", "command": [bin, "mcp"], "enabled": true });
            json_entry(&file, &["mcp"], entry, json!({ "$schema": "https://opencode.ai/config.json" }))
                .map(|had| if had { format!("already in {}", file.display()) } else { format!("added to {}", file.display()) })
        }
        "pi" => {
            let file = pi_file(home);
            let entry = json!({ "command": bin, "args": ["mcp"], "exposure": "direct" });
            json_entry(&file, &["mcpServers"], entry, json!({}))
                .map(|had| if had { format!("already in {}", file.display()) } else { format!("added to {}", file.display()) })
        }
        other => Err(format!("unknown agent {other} (claude, codex, agy, opencode, pi)")),
    }
}

/// Removes `.<path...>.codeos` from a JSON config file, keeping the rest; whether it was there.
fn json_remove(file: &Path, path: &[&str]) -> Result<bool, String> {
    let Ok(text) = std::fs::read_to_string(file) else { return Ok(false) };
    if text.trim().is_empty() {
        return Ok(false);
    }
    let mut root: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut slot = &mut root;
    for key in path {
        match slot.get_mut(*key) {
            Some(v) if v.is_object() => slot = v,
            _ => return Ok(false),
        }
    }
    if slot.as_object_mut().and_then(|o| o.remove("codeos")).is_none() {
        return Ok(false);
    }
    let pretty = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    std::fs::write(file, pretty + "\n").map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(true)
}

fn opencode_file(home: &Path) -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME").filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".config")).join("opencode/opencode.json")
}

fn pi_file(home: &Path) -> PathBuf {
    std::env::var_os("PI_CODING_AGENT_DIR").filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".pi/agent")).join("mcp.json")
}

/// Takes `codeos mcp` out of one agent's MCP servers; what was done, None when it was not there.
pub(crate) fn uninstall_for(agent: &str, home: &Path) -> Result<Option<String>, String> {
    let cli = |program: &str, check: &[&str], remove: &[&str]| -> Result<Option<String>, String> {
        if !registered_with(program, check) {
            return Ok(None);
        }
        run_cli(program, remove).map(|_| Some("removed".into()))
    };
    match agent {
        "claude" => cli("claude", &["mcp", "get", "codeos"], &["mcp", "remove", "--scope", "user", "codeos"]),
        "codex" => cli("codex", &["mcp", "get", "codeos"], &["mcp", "remove", "codeos"]),
        "agy" => cli("agy", &["mcp", "list"], &["mcp", "remove", "codeos"]),
        "opencode" => {
            let file = opencode_file(home);
            json_remove(&file, &["mcp"]).map(|had| had.then(|| format!("removed from {}", file.display())))
        }
        "pi" => {
            let file = pi_file(home);
            json_remove(&file, &["mcpServers"]).map(|had| had.then(|| format!("removed from {}", file.display())))
        }
        other => Err(format!("unknown agent {other}")),
    }
}

/// The agents installed here, of those CodeOS registers with.
pub(crate) fn agents_found(home: &Path) -> Vec<&'static str> {
    AGENTS.iter().copied().filter(|a| found(a, home)).collect()
}

const AGENTS: &[&str] = &["claude", "codex", "agy", "opencode", "pi"];

fn found(agent: &str, home: &Path) -> bool {
    match agent {
        "opencode" => on_path("opencode") || home.join(".opencode/bin/opencode").is_file(),
        "pi" => on_path("pi"),
        a => on_path(a),
    }
}

const USAGE: &str = "\
Usage:
  codeos mcp                                 Serve the MCP tools on stdin and stdout (agents start this)
  codeos mcp install [--agents \"claude pi\"]  Register it with each installed agent: claude, codex,
                                             agy, opencode, pi
  codeos mcp tools                           The tools it offers

Tools: definition, refs, hover, calls, impact, context, symbols, diagnostics, problems, debug_snapshot, test,
verify, review_comments, review_done, rename, replace_symbol, insert_after_symbol,
insert_before_symbol, rename_param, add_param, remove_param, move_symbol, safe_delete, move, structural_edit, find, syntax, organize_imports. They answer like the codeos
commands of the same names and share their per-project daemon.";

/// `codeos mcp ...`; the exit code.
pub fn cli(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        None => serve(),
        Some("install") => {
            let only: Option<Vec<String>> = match args.get(1).map(String::as_str) {
                Some("--agents") => match args.get(2) {
                    Some(list) => Some(list.split([' ', ',']).filter(|s| !s.is_empty()).map(String::from).collect()),
                    None => {
                        eprintln!("{USAGE}");
                        return 2;
                    }
                },
                Some(other) => {
                    eprintln!("codeos mcp install: unknown option {other}\n\n{USAGE}");
                    return 2;
                }
                None => None,
            };
            if let Some(l) = &only
                && let Some(bad) = l.iter().find(|a| !AGENTS.contains(&a.as_str()))
            {
                eprintln!("unknown agent {bad} (claude, codex, agy, opencode, pi)");
                return 2;
            }
            let Ok(exe) = std::env::current_exe() else {
                eprintln!("codeos mcp install: can't find the codeos binary");
                return 1;
            };
            let bin = exe.to_string_lossy().into_owned();
            let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
            let mut failed = false;
            let mut any = false;
            for agent in AGENTS {
                let wanted = only.as_ref().is_none_or(|l| l.iter().any(|a| a == agent));
                if !wanted {
                    continue;
                }
                if only.is_none() && !found(agent, &home) {
                    continue;
                }
                any = true;
                match install_for(agent, &bin, &home) {
                    Ok(done) => println!("{agent}: {done}"),
                    Err(e) => {
                        failed = true;
                        eprintln!("{agent}: {e}");
                    }
                }
            }
            if !any {
                println!("No agent found (claude, codex, agy, opencode, pi).");
            }
            if failed { 1 } else { 0 }
        }
        Some("tools") => {
            for t in tools().as_array().into_iter().flatten() {
                println!("{:<12} {}", t["name"].as_str().unwrap_or(""), t["description"].as_str().unwrap_or(""));
            }
            0
        }
        Some("-h" | "--help") => {
            println!("{USAGE}");
            0
        }
        Some(other) => {
            eprintln!("codeos mcp: unknown command {other:?}\n\n{USAGE}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_lists_tools_and_ignores_notifications() {
        let mut s = Sessions::default();
        let init = handle(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-03-26" } }), &mut s).unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init["result"]["serverInfo"]["name"], "codeos");
        assert!(handle(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }), &mut s).is_none());
        let list = handle(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }), &mut s).unwrap();
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["definition", "type_definition", "refs", "implementations", "hover", "calls", "impact", "graph", "context", "symbols", "deps", "diagnostics", "problems", "debug_snapshot", "test", "verify", "shape_check", "review_comments", "review_done", "code_actions", "apply_code_action", "rename", "replace_symbol", "insert_after_symbol", "insert_before_symbol", "rename_param", "add_param", "remove_param", "move_symbol", "safe_delete", "move", "structural_edit", "find", "syntax", "format", "organize_imports"]);
        let missing = handle(&json!({ "jsonrpc": "2.0", "id": 3, "method": "resources/list" }), &mut s).unwrap();
        assert_eq!(missing["error"]["code"], -32601);
    }

    #[test]
    fn find_and_syntax_answer_like_the_commands() {
        // spec: structural-find.AC-012
        let dir = std::env::temp_dir().join(format!("codeos-mcp-find-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.rs");
        std::fs::write(&file, "fn main() {\n    x.unwrap();\n}\n").unwrap();
        let mut s = Sessions::default();
        let f = call("find", &json!({ "paths": [file.to_str().unwrap()], "pattern": "$A.unwrap()" }), &mut s);
        assert_eq!(f["isError"], false);
        let text = f["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with(&format!("{}:2:5  x.unwrap();\n    $A = x\n1 match in 1 of 1 Rust files", file.display())), "{text}");
        let y = call("syntax", &json!({ "file": file.to_str().unwrap(), "line": 2, "column": 5 }), &mut s);
        assert!(y["content"][0]["text"].as_str().unwrap().starts_with("identifier "), "{y}");
        assert_eq!(call("find", &json!({ "paths": [] }), &mut s)["isError"], true);
        assert_eq!(call("syntax", &json!({ "file": file.to_str().unwrap() }), &mut s)["isError"], true);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    // spec: file-deps.AC-009
    fn the_deps_tool_answers_as_the_command() {
        let dir = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("codeos-mcp-deps-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), "{}").unwrap();
        std::fs::write(dir.join("a.ts"), "import \"./b\";\nimport \"react\";\n").unwrap();
        std::fs::write(dir.join("b.ts"), "").unwrap();
        let file = dir.join("a.ts").to_string_lossy().into_owned();
        let tools = tools();
        assert!(tools.as_array().unwrap().iter().any(|t| t["name"] == "deps"));
        let reply = call("deps", &json!({ "file": file }), &mut Sessions::default());
        assert_eq!(reply["isError"], false);
        assert_eq!(reply["content"][0]["text"], "imports (1)\n  b.ts\nexternal (1)\n  react\nimported by: none\n");
        let missing = call("deps", &json!({}), &mut Sessions::default());
        assert_eq!(missing["isError"], true);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_code_action_tools_list_reads_and_apply_writes() {
        // spec: code-actions.AC-007
        let all = tools();
        let tool = |name: &str| all.as_array().unwrap().iter().find(|t| t["name"] == name).unwrap_or_else(|| panic!("no tool {name}")).clone();
        assert_eq!(tool("code_actions")["annotations"]["readOnlyHint"], true);
        assert_eq!(tool("apply_code_action")["annotations"]["readOnlyHint"], false);
        let apply = tool("apply_code_action");
        let required: Vec<&str> = apply["inputSchema"]["required"].as_array().unwrap().iter().map(|r| r.as_str().unwrap()).collect();
        assert_eq!(required, ["file", "line", "column", "action"]);
        assert!(tool("code_actions")["inputSchema"]["properties"]["end_line"].is_object());
    }

    #[test]
    fn code_action_arguments_become_the_fix_command_line() {
        // spec: code-actions.AC-006
        let a = json!({ "file": "src/a.rs", "line": 3, "column": 7 });
        assert_eq!(command_for("code_actions", &a).unwrap(), ("fix", vec!["src/a.rs:3:7".to_string()]));
        let range = json!({ "file": "src/a.rs", "line": 3, "column": 7, "end_line": 3, "end_column": 12, "action": 2 });
        assert_eq!(command_for("code_actions", &range).unwrap().1, ["src/a.rs:3:7", "--end", "3:12"]);
        assert_eq!(command_for("apply_code_action", &range).unwrap().1, ["src/a.rs:3:7", "--end", "3:12", "--apply", "2"]);
        let by_title = json!({ "file": "src/a.rs", "line": 3, "column": 7, "action": "Extract into variable" });
        assert_eq!(command_for("apply_code_action", &by_title).unwrap().1, ["src/a.rs:3:7", "--apply", "Extract into variable"]);
        assert!(command_for("apply_code_action", &a).is_err());
        assert!(command_for("code_actions", &json!({ "file": "a.rs", "line": 1, "column": 1, "end_line": 2 })).is_err());
    }

    #[test]
    fn tool_arguments_become_the_command_line() {
        let a = json!({ "file": "src/a.rs", "line": 3, "column": 7 });
        assert_eq!(command_for("definition", &a).unwrap(), ("def", vec!["src/a.rs:3:7".to_string()]));
        // spec: implementations.AC-004
        assert_eq!(command_for("implementations", &a).unwrap(), ("impl", vec!["src/a.rs:3:7".to_string()]));
        // spec: symbol-graph.AC-009
        let g = json!({ "file": "src/a.rs", "line": 3, "column": 7, "depth": 2, "format": "mermaid" });
        assert_eq!(command_for("graph", &g).unwrap(), ("graph", vec!["src/a.rs:3:7".to_string(), "--depth".into(), "2".into(), "--format".into(), "mermaid".into()]));
        assert_eq!(command_for("graph", &a).unwrap(), ("graph", vec!["src/a.rs:3:7".to_string()]));
        // spec: type-definition.AC-003
        assert_eq!(command_for("type_definition", &a).unwrap(), ("typedef", vec!["src/a.rs:3:7".to_string()]));
        assert_eq!(command_for("symbols", &json!({ "file": "a.rs", "query": "Foo" })).unwrap().1, ["a.rs", "--query", "Foo"]);
        assert_eq!(command_for("diagnostics", &json!({ "files": ["a.rs", "b.rs"] })).unwrap(), ("diagnostics", vec!["a.rs".into(), "b.rs".into()]));
        // spec: organize-imports.AC-005
        assert_eq!(command_for("organize_imports", &json!({ "files": ["a.go", "b.ts"] })).unwrap(), ("imports", vec!["a.go".into(), "b.ts".into()]));
        assert!(command_for("organize_imports", &json!({ "files": [] })).is_err());
        let r = json!({ "file": "a.rs", "line": 1, "column": 4, "new_name": "next", "dry_run": true });
        assert_eq!(
            command_for("replace_symbol", &json!({ "file": "a.rs", "symbol": "T::f", "text": "fn f() {}" })).unwrap(),
            ("edit", vec!["replace".to_string(), "a.rs".into(), "T::f".into(), "--text".into(), "fn f() {}".into()])
        );
        // spec: safe-delete.AC-011
        assert_eq!(
            command_for("safe_delete", &json!({ "file": "a.rs", "symbol": "f", "force": true })).unwrap(),
            ("edit", vec!["safe-delete".to_string(), "a.rs".into(), "f".into(), "--force".into()])
        );
        assert_eq!(command_for("safe_delete", &json!({ "file": "a.rs", "symbol": "f" })).unwrap().1, ["safe-delete", "a.rs", "f"]);
        assert_eq!(command_for("insert_after_symbol",&json!({ "file": "a.rs", "symbol": "f", "text": "x" })).unwrap().1[0], "insert-after");
        assert_eq!(command_for("rename_param", &json!({ "file": "a.rs", "symbol": "f", "param": "a", "new_name": "b" })).unwrap().1, ["rename-param", "a.rs", "f", "a", "b"]);
        // spec: change-signature.AC-013
        let add = json!({ "file": "a.rs", "symbol": "f", "param": "n: u8", "at": 1, "value": "3" });
        assert_eq!(command_for("add_param", &add).unwrap(), ("edit", ["add-param", "a.rs", "f", "n: u8", "--at", "1", "--value", "3"].map(String::from).to_vec()));
        assert_eq!(command_for("remove_param", &json!({ "file": "a.rs", "symbol": "f", "param": "n" })).unwrap().1, ["remove-param", "a.rs", "f", "n"]);
        assert!(command_for("add_param", &json!({ "file": "a.rs", "symbol": "f", "param": "n: u8", "value": "3" })).is_err());
        // spec: move-symbol.AC-009
        let moved = json!({ "file": "a.rs", "symbol": "f", "to": "b.rs", "dry_run": true });
        assert_eq!(command_for("move_symbol", &moved).unwrap(), ("edit", ["move-symbol", "a.rs", "f", "b.rs", "--dry-run"].map(String::from).to_vec()));
        assert_eq!(command_for("move_symbol", &json!({ "file": "a.rs", "symbol": "f", "to": "b.rs" })).unwrap().1, ["move-symbol", "a.rs", "f", "b.rs"]);
        assert!(command_for("replace_symbol", &json!({ "file": "a.rs", "symbol": "f" })).is_err());
        assert_eq!(command_for("rename", &r).unwrap().1, ["a.rs:1:4", "next", "--json", "--dry-run"]);
        assert!(command_for("refs", &json!({ "file": "a.rs", "line": 0, "column": 1 })).unwrap_err().contains("line"));
        assert!(command_for("diagnostics", &json!({})).is_err());
        // spec: format-changed.AC-011
        let f = json!({ "files": ["a.rs", "b.go"], "changed": true, "base": "main" });
        assert_eq!(command_for("format", &f).unwrap(), ("format", vec!["a.rs".to_string(), "b.go".into(), "--changed".into(), "--base".into(), "main".into()]));
        assert_eq!(command_for("format", &json!({ "files": ["a.rs"] })).unwrap().1, ["a.rs"]);
        assert!(command_for("format", &json!({})).is_err());
        // spec: project-problems.AC-009
        assert_eq!(command_for("problems", &json!({ "dir": "x", "severity": "error" })).unwrap(), ("problems", vec!["x".into(), "--severity".into(), "error".into()]));
        assert_eq!(command_for("problems", &json!({})).unwrap(), ("problems", Vec::<String>::new()));
        assert!(tools().as_array().unwrap().iter().any(|t| t["name"] == "problems"));
        assert_eq!(command_for("calls", &a).unwrap(), ("calls", vec!["src/a.rs:3:7".to_string()]));
        let c = json!({ "file": "a.rs", "line": 2, "column": 5, "outgoing": true, "depth": 2 });
        assert_eq!(command_for("calls", &c).unwrap().1, ["a.rs:2:5", "--outgoing", "--depth", "2"]);
        let x = json!({ "file": "a.rs", "line": 2, "column": 5, "budget": 500 });
        assert_eq!(command_for("context", &x).unwrap().1, ["a.rs:2:5", "--budget", "500"]);
        let d = json!({ "breakpoints": ["a.rs:4", "b.rs:9"], "when": "n > 1", "hits": 2 });
        assert_eq!(command_for("debug_snapshot", &d).unwrap().1, ["--break", "a.rs:4", "--break", "b.rs:9", "--when", "n > 1", "--hits", "2"]);
    }

    #[test]
    fn a_bad_call_is_a_tool_error_not_a_protocol_error() {
        let mut s = Sessions::default();
        let reply = handle(&json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "hover", "arguments": {} } }), &mut s).unwrap();
        assert_eq!(reply["result"]["isError"], true);
        assert!(reply["result"]["content"][0]["text"].as_str().unwrap().contains("file is required"));
    }

    #[test]
    fn json_configs_keep_their_other_entries() {
        let dir = std::env::temp_dir().join(format!("codeos-mcp-{}", std::process::id()));
        let file = dir.join("opencode.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&file, r#"{"theme":"x","mcp":{"other":{"type":"local"}}}"#).unwrap();
        let entry = json!({ "type": "local", "command": ["/bin/codeos", "mcp"], "enabled": true });
        assert!(!json_entry(&file, &["mcp"], entry.clone(), json!({})).unwrap());
        assert!(json_entry(&file, &["mcp"], entry.clone(), json!({})).unwrap());
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(v["theme"], "x");
        assert_eq!(v["mcp"]["other"]["type"], "local");
        assert_eq!(v["mcp"]["codeos"], entry);
        // Uninstall takes only codeos out, once.
        assert!(json_remove(&file, &["mcp"]).unwrap());
        assert!(!json_remove(&file, &["mcp"]).unwrap());
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(v["theme"], "x");
        assert_eq!(v["mcp"]["other"]["type"], "local");
        assert!(v["mcp"].get("codeos").is_none());
        assert!(!json_remove(&dir.join("missing.json"), &["mcp"]).unwrap());
        std::fs::remove_dir_all(dir).ok();
    }
}
