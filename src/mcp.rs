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

const INSTRUCTIONS: &str = "Language server answers and safe edits for the code in this project (Rust, Go, Python, TypeScript/JavaScript, Java, Swift, HTML, Robot, Karate). \
Prefer them to grep and text edits: refs skips other symbols with the same name, rename and the symbol edits fix every use. \
Lines and columns count from 1, columns in characters on the symbol's name; paths may be relative to the project. \
The first call in a project waits for its server to start. run_code chains several tools in one call. \
To change text in several places or files, send one edit_files call (exact old text with a count, a range, a symbol, create, append), never a Python script or sed.";

const EDIT_FILES_DESCRIPTION: &str = "Many edits over many files in one call, all or none, instead of a Python script, sed or several Edit calls. {file, old, new, count?}, {file, from, to, new}, {file, symbol, new}, {file, create}, {file, append}. A wrong match fails the call and shows the nearest text.";

const RUN_CODE_DESCRIPTION: &str = "Runs a JavaScript async function body that calls the tools above as `await tools.<name>(args)`, with the same arguments, and returns only what it returns and console.logs. \
Use it to chain or filter several calls in one step. Query tools give JSON (refs: {references: [{path, line, column, text}]}), others their text; a tool error is thrown. \
For edits computed from file text: tools.read_file({file}) gives {path, text}, tools.list_files({pattern?}) the project's files, and tools.edit_files writes them. \
No other files, network or timers; 30 s of script time, 50 tool calls, 100 KiB output.";

fn position_schema(extra: Value) -> Value {
    let mut props = json!({
        "file": { "type": "string" },
        "line": { "type": "integer", "minimum": 1 },
        "column": { "type": "integer", "minimum": 1 },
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
        "end_line": { "schema": { "type": "integer", "minimum": 1, "description": "End of a selection" } },
        "end_column": { "schema": { "type": "integer", "minimum": 1 } },
    });
    if action {
        extra["action"] = json!({ "schema": { "type": ["integer", "string"], "description": "Number in the code_actions listing, or exact title" }, "required": true });
    }
    extra
}

fn symbol_schema(extra: Value) -> Value {
    let mut props = json!({
        "file": { "type": "string" },
        "symbol": { "type": "string", "description": "Name path: parse, Table::row_of, \"impl Table/row_of\"; name@LINE picks one of several" },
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
    let read_only = json!({ "readOnlyHint": true });
    // Writes that only add or rewrite what was asked; tools that can lose code say destructive.
    let edit = json!({ "readOnlyHint": false, "destructiveHint": false });
    let destructive = json!({ "readOnlyHint": false, "destructiveHint": true });
    let files = || json!({ "type": "array", "items": { "type": "string" }, "minItems": 1 });
    json!([
        {
            "name": "definition",
            "description": "Where the symbol at a position is defined.",
            "inputSchema": position_schema(json!({})),
            "annotations": read_only,
        },
        {
            "name": "type_definition",
            "description": "Where the type of the variable or expression at a position is defined.",
            "inputSchema": position_schema(json!({})),
            "annotations": read_only,
        },
        {
            "name": "refs",
            "description": "Every reference to the symbol at a position across the project; unlike grep, not other symbols of the same name.",
            "inputSchema": position_schema(json!({})),
            "annotations": read_only,
        },
        {
            "name": "implementations",
            "description": "On an interface or trait: what implements it. On a type: its interfaces or impl blocks. Use instead of refs for this; Go types implement interfaces without naming them.",
            "inputSchema": position_schema(json!({})),
            "annotations": read_only,
        },
        {
            "name": "hover",
            "description": "Type, signature and docs of the symbol at a position.",
            "inputSchema": position_schema(json!({})),
            "annotations": read_only,
        },
        {
            "name": "calls",
            "description": "Who calls the function at a position (or with outgoing, what it calls), as a tree.",
            "inputSchema": position_schema(json!({
                "outgoing": { "schema": { "type": "boolean" } },
                "depth": { "schema": { "type": "integer", "minimum": 1, "maximum": 3, "description": "Default 1" } },
            })),
            "annotations": read_only,
        },
        {
            "name": "impact",
            "description": "Before changing a function: its callers as a tree, the tests that reach it with their commands, and the files that use it.",
            "inputSchema": position_schema(json!({
                "depth": { "schema": { "type": "integer", "minimum": 1, "maximum": 3, "description": "Default 2" } },
            })),
            "annotations": read_only,
        },
        {
            "name": "graph",
            "description": "The symbol at a position with its callers, callees and implementations as a small graph: text tree, mermaid or json.",
            "inputSchema": position_schema(json!({
                "depth": { "schema": { "type": "integer", "minimum": 1, "maximum": 3, "description": "Default 1" } },
                "format": { "schema": { "type": "string", "enum": ["text", "mermaid", "json"] } },
            })),
            "annotations": read_only,
        },
        {
            "name": "preview",
            "description": "Draws Markdown, or one Mermaid diagram such as graph's mermaid, as plain text: boxes, arrows, tables.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string" },
                    "width": { "type": "integer", "minimum": 20, "description": "Columns, default 100" },
                },
                "required": ["text"],
            },
            "annotations": read_only,
        },
        {
            "name": "context",
            "description": "Everything about the symbol at a position before editing it, in one call: definition, docs, source, types used, callers and tests, fitted to a token budget.",
            "inputSchema": position_schema(json!({
                "budget": { "schema": { "type": "integer", "minimum": 1, "description": "Tokens, default 4000" } },
            })),
            "annotations": read_only,
        },
        {
            "name": "symbols",
            "description": "A file's outline with line ranges; all adds imports and locals. With query, matching symbols in the whole project.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": { "type": "string", "description": "With query, any file of the project" },
                    "query": { "type": "string" },
                    "all": { "type": "boolean" },
                },
                "required": ["file"],
            },
            "annotations": read_only,
        },
        {
            "name": "deps",
            "description": "The files a file imports, its outside packages, and the files that import it, read from source. Use before moving or deleting a file.",
            "inputSchema": { "type": "object", "properties": { "file": { "type": "string" } }, "required": ["file"] },
            "annotations": read_only,
        },
        {
            "name": "diagnostics",
            "description": "Errors and warnings in files once the language server has checked them, each drawn on its code with the related places. Use after editing.",
            "inputSchema": { "type": "object", "properties": { "files": files() }, "required": ["files"] },
            "annotations": read_only,
        },
        {
            "name": "problems",
            "description": "Every error and warning in the whole project, unopened files included, by file and line (first 500).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "dir": { "type": "string", "description": "Default: the working directory" },
                    "severity": { "type": "string", "enum": ["error", "warning"] },
                },
            },
            "annotations": read_only,
        },
        {
            "name": "debug_snapshot",
            "description": "Runs a test or program under the debugger and returns the call stack and locals at each breakpoint hit (and at a Rust panic). Use instead of adding prints.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "breakpoints": { "type": "array", "minItems": 1, "items": { "type": "string" }, "description": "\"file:line\" each" },
                    "when": { "type": "string", "description": "Condition, in the debugger's language" },
                    "run": { "type": "string", "description": "\"file:line\" of the test to run; default the first breakpoint" },
                    "hits": { "type": "integer", "minimum": 1, "description": "Default 3" },
                    "timeout": { "type": "integer", "minimum": 1, "description": "Seconds, default 120" },
                },
                "required": ["breakpoints"],
            },
            "annotations": read_only,
        },
        {
            "name": "test",
            "description": "Runs the test at a line, a file's tests, or with changed the tests of the files changed in git, with the project's tool. Returns PASSED or FAILED with each failure's place and message.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": { "type": "string" },
                    "line": { "type": "integer", "minimum": 1, "description": "A line in the test; omit for the whole file" },
                    "changed": { "type": "boolean" },
                    "base": { "type": "string", "description": "With changed: also changes since this git ref" },
                    "root": { "type": "string", "description": "Repository folder, when not the working directory" },
                    "timeout": { "type": "integer", "minimum": 1, "description": "Seconds, default 600" },
                },
            },
            "annotations": read_only,
        },
        {
            "name": "verify",
            "description": "Is my change OK? For the files changed in git: VERIFY PASSED or FAILED with compile errors, the tests of the changed files and untested callers. Run after editing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "base": { "type": "string", "description": "Also changes since this git ref" },
                    "related": { "type": "boolean", "description": "Also JS/TS tests that import a changed file" },
                    "root": { "type": "string", "description": "Repository folder, when not the working directory" },
                    "timeout": { "type": "integer", "minimum": 1, "description": "Seconds, default 600" },
                    "verbose": { "type": "boolean" },
                },
            },
            "annotations": read_only,
        },
        {
            "name": "shape_check",
            "description": "Checks the person's wanted outputs (shapes). For each that differs, the lines to add and drop: change the code, never the .out file, until it passes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "dir": { "type": "string" },
                    "names": { "type": "array", "items": { "type": "string" }, "description": "Default all" },
                },
            },
            "annotations": read_only,
        },
        {
            "name": "review_comments",
            "description": "The person's review comments and line annotations on this branch's work. Check after reporting work and when told about comments; do each, then review_done.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "all": { "type": "boolean", "description": "Done ones too" },
                    "branch": { "type": "string" },
                },
            },
            "annotations": read_only,
        },
        {
            "name": "review_done",
            "description": "Marks a review comment done, with an optional reply the person sees.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "minimum": 1 },
                    "reply": { "type": "string" },
                    "branch": { "type": "string" },
                },
                "required": ["id"],
            },
            "annotations": edit,
        },
        {
            "name": "code_actions",
            "description": "The language server's numbered quick fixes and refactors at a position or selection. Apply one with apply_code_action.",
            "inputSchema": position_schema(range_end_schema(false)),
            "annotations": read_only,
        },
        {
            "name": "apply_code_action",
            "description": "Applies one action from code_actions at the same position, by number or title, saves, and returns the changes and diagnostics.",
            "inputSchema": position_schema(range_end_schema(true)),
            "annotations": destructive,
        },
        {
            "name": "rename",
            "description": "Renames the symbol at a position everywhere it is used and saves the files.",
            "inputSchema": position_schema(json!({
                "new_name": { "schema": { "type": "string" }, "required": true },
                "dry_run": { "schema": { "type": "boolean" } },
            })),
            "annotations": edit,
        },
        edit_files_tool(destructive.clone()),
        {
            "name": "replace_symbol",
            "description": "Replaces a whole function, type or method, its docs and attributes included, found by name path. Prefer it to text edits for whole symbols.",
            "inputSchema": symbol_schema(json!({ "text": { "schema": { "type": "string" }, "required": true } })),
            "annotations": destructive,
        },
        {
            "name": "insert_after_symbol",
            "description": "Inserts text right after a symbol, indented like it.",
            "inputSchema": symbol_schema(json!({ "text": { "schema": { "type": "string" }, "required": true } })),
            "annotations": edit,
        },
        {
            "name": "insert_before_symbol",
            "description": "Inserts text right before a symbol and its docs, indented like it.",
            "inputSchema": symbol_schema(json!({ "text": { "schema": { "type": "string" }, "required": true } })),
            "annotations": edit,
        },
        {
            "name": "rename_param",
            "description": "Renames a function's parameter everywhere it is used.",
            "inputSchema": symbol_schema(json!({
                "param": { "schema": { "type": "string" }, "required": true },
                "new_name": { "schema": { "type": "string" }, "required": true },
            })),
            "annotations": edit,
        },
        {
            "name": "add_param",
            "description": "Adds a parameter to a function and an argument to every call of it. Changes nothing if a use is not a call it can edit.",
            "inputSchema": symbol_schema(json!({
                "param": { "schema": { "type": "string", "description": "As declared, e.g. \"limit: u32\"" }, "required": true },
                "at": { "schema": { "type": "integer", "minimum": 0, "description": "Index, not counting self" }, "required": true },
                "value": { "schema": { "type": "string", "description": "What every call passes" }, "required": true },
            })),
            "annotations": edit,
        },
        {
            "name": "remove_param",
            "description": "Removes a parameter and its argument from every call. Changes nothing if a use is not a call it can edit.",
            "inputSchema": symbol_schema(json!({ "param": { "schema": { "type": "string" }, "required": true } })),
            "annotations": destructive,
        },
        {
            "name": "move_symbol",
            "description": "Moves a function, type or constant to another file (Rust module of the same crate, Go file of the same package) and fixes its references and imports.",
            "inputSchema": symbol_schema(json!({
                "to": { "schema": { "type": "string", "description": "Target file, may be new" }, "required": true },
                "dry_run": { "schema": { "type": "boolean" } },
            })),
            "annotations": edit,
        },
        {
            "name": "safe_delete",
            "description": "Deletes a symbol only when nothing uses it; otherwise lists the uses and deletes nothing (force deletes anyway).",
            "inputSchema": symbol_schema(json!({ "force": { "schema": { "type": "boolean" } } })),
            "annotations": destructive,
        },
        {
            "name": "move",
            "description": "Moves or renames a file or folder and updates the Rust mod paths and TS/JS imports that refer to it. Use instead of mv.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "from": { "type": "string" },
                    "to": { "type": "string" },
                    "dry_run": { "type": "boolean" },
                },
                "required": ["from", "to"],
            },
            "annotations": edit,
        },
        {
            "name": "structural_edit",
            "description": "Syntax tree edits in Rust, Go or Java at a position: split-args, join-args, arg-left, arg-right, statement-up, statement-down, remove-surrounding, surround (with: if, for, while, try, block...) or list.",
            "inputSchema": position_schema(json!({
                "action": { "schema": { "type": "string" }, "required": true },
                "with": { "schema": { "type": "string", "description": "For surround" } },
                "end_line": { "schema": { "type": "integer", "minimum": 1, "description": "For surround: last line" } },
            })),
            "annotations": edit,
        },
        {
            "name": "find",
            "description": "Finds code by syntax tree: a code pattern with $X (one node) and $$$ (any nodes), like `$A.unwrap()`, or a tree-sitter query. Ignores formatting, strings and comments.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "paths": { "type": "array", "items": { "type": "string" }, "description": "Default: the working directory" },
                    "pattern": { "type": "string" },
                    "lang": { "type": "string", "description": "Needed when files mix languages" },
                },
                "required": ["pattern"],
            },
            "annotations": read_only,
        },
        {
            "name": "syntax",
            "description": "The syntax nodes around a position, innermost first: what a find pattern or query must name.",
            "inputSchema": position_schema(json!({})),
            "annotations": read_only,
        },
        {
            "name": "format",
            "description": "Formats files and saves them. Use changed: true on files you edited, so only the lines changed against git are touched.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "files": files(),
                    "changed": { "type": "boolean" },
                    "base": { "type": "string", "description": "With changed: also changes since this git ref" },
                },
                "required": ["files"],
            },
            "annotations": edit,
        },
        {
            "name": "organize_imports",
            "description": "Removes unused imports and sorts the rest, then saves. Use after an edit that added or dropped a use.",
            "inputSchema": { "type": "object", "properties": { "files": files() }, "required": ["files"] },
            "annotations": edit,
        },
        {
            "name": "run_code",
            "description": RUN_CODE_DESCRIPTION,
            "inputSchema": {
                "type": "object",
                "properties": { "code": { "type": "string", "description": "Async JavaScript function body" } },
                "required": ["code"],
            },
            "annotations": destructive,
        },
    ])
}

/// The `edit_files` tool, built apart: it is too deep for the `json!` of the whole list.
fn edit_files_tool(annotations: Value) -> Value {
    json!({
                "name": "edit_files",
                "description": EDIT_FILES_DESCRIPTION,
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "edits": {
                            "type": "array",
                            "description": "Applied in order, all or none",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "file": { "type": ["string", "array"], "items": { "type": "string" }, "description": "A path, or a list of paths for the same edit" },
                                    "old": { "type": "string" },
                                    "new": { "type": "string" },
                                    "count": { "type": ["integer", "string"], "description": "Times old must occur: 1 (default), n or \"all\"" },
                                    "regex": { "type": "boolean" },
                                    "from": { "type": "string" },
                                    "to": { "type": "string", "description": "With from: the range ends after it" },
                                    "symbol": { "type": "string" },
                                    "create": { "type": "string", "description": "A new file with this text" },
                                    "append": { "type": "string" },
                                },
                                "required": ["file"],
                            },
                        },
                        "dry_run": { "type": "boolean" },
                        "check": { "type": "boolean", "description": "Add the diagnostics of the changed files" },
                        "allow_outside": { "type": "boolean", "description": "Allow files outside the project folder" },
                    },
                    "required": ["edits"],
                },
                "annotations": annotations,
            })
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

/// One tool's answer: its text, its JSON form when it has one (`Value::Null` otherwise), and
/// whether it is a refusal the agent must read as an error (safe_delete found uses).
struct Answer {
    text: String,
    json: Value,
    refused: bool,
}

impl Answer {
    fn text(text: String) -> Self {
        Answer { text, json: Value::Null, refused: false }
    }
}

impl From<query::Output> for Answer {
    fn from(out: query::Output) -> Self {
        let refused = out.json["ok"] == false;
        Answer { text: out.text, json: out.json, refused }
    }
}

/// Runs one tool for a direct tools/call: its text.
fn call(name: &str, args: &Value, sessions: &mut Sessions) -> Value {
    if name == crate::codemode::RUN_CODE {
        let Some(code) = args["code"].as_str().filter(|c| !c.trim().is_empty()) else {
            return text_result("code is required: the body of an async function".into(), true);
        };
        let outcome = crate::codemode::run(code, &mut |tool, args| script_call(tool, &args, sessions));
        return text_result(outcome.to_text(), outcome.error.is_some());
    }
    match answer(name, args, sessions) {
        Ok(a) if a.text.is_empty() && !a.refused => text_result("nothing found".into(), false),
        Ok(a) => text_result(a.text, a.refused),
        Err(e) => text_result(e, true),
    }
}

/// Runs one tool for a run_code script: its JSON form when it has one, else its text; an error
/// or a refusal is thrown in the script.
fn script_call(name: &str, args: &Value, sessions: &mut Sessions) -> Result<Value, String> {
    // A program stays inside the project folder.
    let mut args = args.clone();
    if let Some(map) = args.as_object_mut() {
        map.remove("allow_outside");
    }
    let args = &args;
    let a = answer(name, args, sessions)?;
    if a.refused {
        return Err(a.text);
    }
    // A format that asks for text (graph: text or mermaid) gets that text.
    if matches!(args["format"].as_str(), Some("text" | "mermaid")) {
        return Ok(json!(a.text));
    }
    Ok(match a.json {
        Value::Null => json!(a.text),
        mut v => {
            if let Some(map) = v.as_object_mut() {
                map.remove("ok");
            }
            v
        }
    })
}

/// Runs one tool. Queries go through the project's daemon, else this process's own
/// servers (kept between calls); rename runs `codeos rename` as a child, since it prints.
fn answer(name: &str, args: &Value, sessions: &mut Sessions) -> Result<Answer, String> {
    if let Some(result) = review_tool(name, args) {
        return result.map(Answer::text);
    }
    if name == "test" {
        return test_tool(args).map(Answer::text);
    }
    if name == "verify" {
        let timeout = std::time::Duration::from_secs(args["timeout"].as_u64().unwrap_or(600));
        let r = crate::verify::run(args["base"].as_str().filter(|b| !b.is_empty()), root_arg(args).as_deref(), args["related"] == true, timeout, false, sessions)?;
        return Ok(Answer::text(crate::verify::text(&r, args["verbose"] == true)));
    }
    if name == "shape_check" {
        let top = crate::shape::top(args["dir"].as_str().filter(|d| !d.is_empty()).map(std::path::Path::new));
        let names: Vec<String> = args["names"].as_array().map(|a| a.iter().filter_map(|n| n.as_str().map(str::to_string)).collect()).unwrap_or_default();
        return crate::shape::check(&top, &names).map(|c| Answer::text(crate::shape::text(&c)));
    }
    if name == "edit_files" {
        return crate::batch::tool(args, sessions).map(Answer::from);
    }
    if name == "read_file" {
        return crate::batch::read_file(args).map(Answer::from);
    }
    if name == "list_files" {
        return crate::batch::list_files(args).map(Answer::from);
    }
    if name == "structural_edit" {
        return crate::structcli::tool(args).map(Answer::from);
    }
    if name == "find" {
        return crate::structfind::request_from(args).and_then(|r| crate::structfind::find(&r)).map(|report| Answer::text(crate::structfind::text(&report)));
    }
    if name == "syntax" {
        return crate::structfind::syntax_tool(args).map(Answer::text);
    }
    if name == "deps" {
        return crate::deps::query(&string_arg(args, "file")?).map(Answer::from);
    }
    if name == "preview" {
        let width = args["width"].as_u64().map_or(100, |w| w as usize);
        return Ok(Answer::text(crate::preview::draw_plain(&string_arg(args, "text")?, width)));
    }
    if name == "move" {
        let report = crate::mv::run(&string_arg(args, "from")?, &string_arg(args, "to")?, args["dry_run"] == true)?;
        return Ok(Answer::text(report.text));
    }
    let (command, list) = command_for(name, args)?;
    if command == "rename" {
        return rename(&list);
    }
    if command == "fix" {
        // In this process, so the servers it started stay warm for the next call.
        return crate::codeaction::parse(&list).and_then(|o| crate::codeaction::query(sessions, &o)).map(Answer::from);
    }
    if command == "debug" {
        return crate::snapshot::options(&list).and_then(|o| crate::snapshot::run(&o)).map(|r| Answer::text(crate::snapshot::text(&r)));
    }
    let result = match crate::daemon::ask(command, &list) {
        Some(answer) => answer,
        None => query::args(&list).and_then(|a| query::answer(command, &a, sessions)),
    };
    result.map(Answer::from)
}

/// review_comments and review_done, answered here from the working folder's repository.
fn review_tool(name: &str, args: &Value) -> Option<Result<String, String>> {
    let cwd = std::env::current_dir().unwrap_or_default();
    let branch = args["branch"].as_str().filter(|b| !b.is_empty());
    Some(match name {
        "review_comments" => crate::comments::list(&cwd, branch, args["all"] == true).map(|(text, _)| text),
        "review_done" => match args["id"].as_u64() {
            Some(id) => crate::comments::done(&cwd, branch, id as u32, args["reply"].as_str()),
            None => Err("id is required: the comment's number".into()),
        },
        _ => return None,
    })
}

/// The `root` argument of verify and test: a folder in the git repository to work on, for a
/// repository other than the session's folder (one nested below it, a worktree).
fn root_arg(args: &Value) -> Option<std::path::PathBuf> {
    args["root"].as_str().filter(|r| !r.is_empty()).map(std::path::PathBuf::from)
}

/// test: runs it here; a failing test is an answer, not a tool error.
fn test_tool(args: &Value) -> Result<String, String> {
    let timeout = std::time::Duration::from_secs(args["timeout"].as_u64().unwrap_or(600));
    if args["changed"].as_bool() == Some(true) {
        return crate::testcli::run_changed(args["base"].as_str().filter(|b| !b.is_empty()), root_arg(args).as_deref(), timeout).map(|c| crate::testcli::changed_text(&c));
    }
    let file = args["file"].as_str().filter(|f| !f.is_empty()).ok_or("file is required: the test file (or changed: true)")?;
    let line = args["line"].as_u64().map(|l| l as usize);
    crate::testcli::run(file, line, timeout).map(|o| crate::testcli::text(&o))
}

fn rename(list: &[String]) -> Result<Answer, String> {
    let exe = std::env::current_exe().map_err(|e| format!("can't find the codeos binary: {e}"))?;
    let out = Command::new(exe).arg("rename").args(list).output().map_err(|e| format!("codeos rename: {e}"))?;
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    if reply["ok"] == true {
        Ok(Answer { text: rename_text(&reply), json: reply, refused: false })
    } else {
        Err(reply["error"].as_str().map(String::from).unwrap_or_else(|| String::from_utf8_lossy(&out.stderr).trim().to_string()))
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
        assert_eq!(names, ["definition", "type_definition", "refs", "implementations", "hover", "calls", "impact", "graph", "preview", "context", "symbols", "deps", "diagnostics", "problems", "debug_snapshot", "test", "verify", "shape_check", "review_comments", "review_done", "code_actions", "apply_code_action", "rename", "edit_files", "replace_symbol", "insert_after_symbol", "insert_before_symbol", "rename_param", "add_param", "remove_param", "move_symbol", "safe_delete", "move", "structural_edit", "find", "syntax", "format", "organize_imports", "run_code"]);
        let missing = handle(&json!({ "jsonrpc": "2.0", "id": 3, "method": "resources/list" }), &mut s).unwrap();
        assert_eq!(missing["error"]["code"], -32601);
    }

    #[test]
    fn the_tool_list_fits_its_budget() {
        // spec: mcp-code-mode.AC-001
        let all = tools();
        let size = all.to_string().len() + INSTRUCTIONS.len();
        let mut biggest: Vec<(usize, &str)> = all.as_array().unwrap().iter().map(|t| (t.to_string().len(), t["name"].as_str().unwrap())).collect();
        biggest.sort_unstable_by(|a, b| b.cmp(a));
        assert!(size <= 20 * 1024, "tools/list and instructions take {size} bytes, over 20 KiB; biggest: {:?}", &biggest[..5]);
        for t in all.as_array().unwrap() {
            let d = t["description"].as_str().unwrap();
            assert!(d.len() <= 300 || t["name"] == "run_code", "{} has a {}-character description", t["name"], d.len());
        }
    }

    #[test]
    fn the_docs_and_the_skill_describe_run_code() {
        // spec: mcp-code-mode.AC-011
        for f in ["docs/agents.md", "docs/tutorial/11-ai-agent-cli-and-mcp.md", "skills/codeos-code-intel/SKILL.md"] {
            let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(f)).unwrap();
            assert!(text.contains("run_code") && text.contains("await tools."), "{f} does not describe run_code with an example");
        }
    }

    /// A project folder with a `.git` marker, and this thread's tools pinned to it.
    fn pinned_project(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("codeos-mcp-{name}-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        crate::batch::pin(&dir);
        dir
    }

    fn run_script(code: &str, s: &mut Sessions) -> Value {
        let reply = call("run_code", &json!({ "code": code }), s);
        serde_json::from_str(reply["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    #[test]
    fn edit_files_is_listed_with_its_edits_required() {
        // spec: batch-edits.AC-019
        let all = tools();
        let t = all.as_array().unwrap().iter().find(|t| t["name"] == "edit_files").expect("edit_files is listed");
        assert_eq!(t["inputSchema"]["required"], json!(["edits"]));
        assert!(t["description"].as_str().unwrap().contains("instead of a Python script, sed"));
    }

    #[test]
    fn the_docs_and_the_skill_promote_edit_files() {
        // spec: batch-edits.AC-020
        let read = |f: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(f)).unwrap();
        for f in ["docs/agents.md", "docs/tutorial/11-ai-agent-cli-and-mcp.md", "skills/codeos-code-intel/SKILL.md"] {
            let text = read(f);
            assert!(text.contains("python3 - <<") && text.contains("codeos edit files") && text.contains("edit_files"), "{f} has no before and after example");
        }
        assert!(read("README.md").contains("codeos edit files") && read("README.md").contains("edit_files"));
        assert!(read("src/main.rs").contains("codeos edit files"));
        assert!(INSTRUCTIONS.contains("edit_files") && INSTRUCTIONS.contains("Python"));
    }

    #[test]
    fn a_program_computes_edits_from_file_text_and_sends_them_as_one_call() {
        // spec: batch-edits.AC-017
        let dir = pinned_project("computed");
        for (n, v) in [("one", 1), ("two", 2), ("three", 3)] {
            std::fs::write(dir.join(format!("{n}.md")), format!("# {n}\nversion: {v}\n")).unwrap();
        }
        std::fs::write(dir.join("keep.txt"), "version: 0\n").unwrap();
        let mut s = Sessions::default();
        let code = "const edits = [];\n\
            for (const f of (await tools.list_files({ pattern: '*.md' })).files) {\n\
              const m = (await tools.read_file({ file: f })).text.match(/version: (\\d+)/);\n\
              edits.push({ file: f, old: m[0], new: 'version: ' + (Number(m[1]) * 10) });\n\
            }\n\
            const r = await tools.edit_files({ edits });\n\
            return r.files.map((x) => x.path + ' +' + x.added);";
        let body = run_script(code, &mut s);
        assert_eq!(body["error"], Value::Null, "{body}");
        assert_eq!(body["tool_calls"], 5, "{body}");
        assert_eq!(std::fs::read_to_string(dir.join("two.md")).unwrap(), "# two\nversion: 20\n");
        assert_eq!(std::fs::read_to_string(dir.join("keep.txt")).unwrap(), "version: 0\n");
        // One edit of the list fails: none is written.
        let code = "await tools.edit_files({ edits: [{ file: 'one.md', old: 'version: 10', new: 'v' }, { file: 'two.md', old: 'version: 20', new: 'v' }, { file: 'three.md', old: 'nope', new: 'v' }] });";
        let body = run_script(code, &mut s);
        assert!(body["error"].as_str().unwrap().contains("Nothing was changed"), "{body}");
        assert_eq!(std::fs::read_to_string(dir.join("one.md")).unwrap(), "# one\nversion: 10\n");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_program_cannot_leave_the_project() {
        // spec: batch-edits.AC-018
        let dir = pinned_project("outside");
        let outside = std::env::temp_dir().join(format!("codeos-mcp-outside-file-{}.txt", std::process::id()));
        std::fs::write(&outside, "x\n").unwrap();
        let mut s = Sessions::default();
        let body = run_script(&format!("return await tools.read_file({{ file: {:?} }});", outside.to_string_lossy()), &mut s);
        assert!(body["error"].as_str().unwrap().contains("outside the project folder"), "{body}");
        let code = format!("await tools.edit_files({{ allow_outside: true, edits: [{{ file: {:?}, old: 'x', new: 'y' }}] }});", outside.to_string_lossy());
        let body = run_script(&code, &mut s);
        assert!(body["error"].as_str().unwrap().contains("outside the project folder"), "{body}");
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "x\n");
        std::fs::remove_file(&outside).ok();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn run_code_chains_tools_and_returns_their_json() {
        // spec: mcp-code-mode.AC-002
        // spec: mcp-code-mode.AC-004
        let dir = std::env::temp_dir().join(format!("codeos-mcp-run-code-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), "{}").unwrap();
        std::fs::write(dir.join("a.ts"), "import \"./b\";\nimport \"react\";\n").unwrap();
        std::fs::write(dir.join("b.ts"), "export const x = 1;\nfoo(x);\n").unwrap();
        let a = dir.join("a.ts").to_string_lossy().into_owned();
        let code = format!(
            "const d = await tools.deps({{ file: {a:?} }});\n\
             const hits = await tools.find({{ paths: [{dir:?}], pattern: 'foo($A)', lang: 'ts' }});\n\
             return {{ imports: d.imports, found: hits.split('\\n')[0].endsWith('foo(x);') }};",
            dir = dir.to_string_lossy()
        );
        let mut s = Sessions::default();
        let reply = handle(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "run_code", "arguments": { "code": code } } }), &mut s).unwrap();
        let result = &reply["result"];
        assert_eq!(result["isError"], false, "{result}");
        let body: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["tool_calls"], 2, "{body}");
        assert_eq!(body["result"]["imports"], json!(["b.ts"]), "{body}");
        assert_eq!(body["result"]["found"], true, "{body}");
        let missing = call("run_code", &json!({}), &mut s);
        assert_eq!(missing["isError"], true);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_docs_show_the_preview_pipe_and_tool() {
        // spec: preview-pipes.AC-009
        for f in ["docs/agents.md", "README.md", "skills/codeos-code-intel/SKILL.md"] {
            let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(f)).unwrap();
            assert!(text.contains("| codeos preview") && text.contains("`preview`"), "{f} does not show the preview pipe and tool");
        }
    }

    #[test]
    fn preview_draws_a_diagram_as_text() {
        // spec: preview-pipes.AC-007
        let mut s = Sessions::default();
        let reply = call("preview", &json!({ "text": "flowchart LR\n  A --> B" }), &mut s);
        assert_eq!(reply["isError"], false, "{reply}");
        let text = reply["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("│ A ├") && text.contains("▶│ B │"), "{text}");
    }

    #[test]
    fn run_code_gives_graph_mermaid_as_text() {
        // spec: preview-pipes.AC-008
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let file = root.join("src/pr.rs");
        let source = std::fs::read_to_string(&file).unwrap();
        let (line, text) = source.lines().enumerate().find(|(_, l)| l.contains("pub trait Source")).unwrap();
        let column = text.find("Source").unwrap() + 1;
        let code = format!("return await tools.graph({{ file: {:?}, line: {}, column: {column}, format: 'mermaid' }});", file.to_string_lossy(), line + 1);
        let mut s = Sessions::default();
        let reply = call("run_code", &json!({ "code": code }), &mut s);
        let body: Value = serde_json::from_str(reply["content"][0]["text"].as_str().unwrap()).unwrap();
        if body["error"].as_str().is_some_and(|e| e.contains("not installed")) {
            return;
        }
        let result = body["result"].as_str().unwrap_or_else(|| panic!("not a string: {body}"));
        assert!(result.starts_with("flowchart"), "{result}");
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
