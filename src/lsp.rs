//! Language servers: which server each language uses, starting them, and talking to them
//! with JSON-RPC over stdin and stdout.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};

use ropey::Rope;
use serde_json::{Value, json};

use crate::syntax::Language;

// ---- the built-in servers ----------------------------------------------------------------

/// A language server CodeOS knows how to start and install.
pub struct Spec {
    /// Short name used in config.toml and `codeos lsp`.
    pub name: &'static str,
    /// Commands to try, in order: the first one found on PATH runs.
    pub commands: &'static [&'static [&'static str]],
    pub languages: &'static [Language],
    /// The shell command that installs it.
    pub install: &'static str,
}

pub const SPECS: &[Spec] = &[
    Spec {
        name: "rust",
        commands: &[&["rust-analyzer"]],
        languages: &[Language::Rust],
        install: "rustup component add rust-analyzer",
    },
    Spec {
        name: "go",
        commands: &[&["gopls"]],
        // gopls also checks go.mod and go.work: unknown modules, versions, a go.mod that
        // `go mod tidy` would change, with hovers on module paths.
        languages: &[Language::Go, Language::GoMod, Language::GoWork],
        install: "go install golang.org/x/tools/gopls@latest",
    },
    Spec {
        name: "python",
        commands: &[&["basedpyright-langserver", "--stdio"], &["pylsp"]],
        languages: &[Language::Python],
        // The PyPI package, which carries its own Node: no Node.js needed.
        install: "uv tool install basedpyright || pipx install basedpyright",
    },
    Spec {
        name: "typescript",
        // TypeScript 7 (the Go rewrite) has its own server and no tsserver, which
        // typescript-language-server needs; `tsc --lsp` is taken only from TypeScript 7 on.
        commands: &[&["tsc", "--lsp", "--stdio"], &["typescript-language-server", "--stdio"]],
        languages: &[Language::JavaScript, Language::TypeScript, Language::Tsx],
        install: "npm install -g typescript typescript-language-server",
    },
    Spec {
        name: "html",
        commands: &[&["vscode-html-language-server", "--stdio"]],
        languages: &[Language::Html],
        install: "npm install -g vscode-langservers-extracted",
    },
    Spec {
        name: "json",
        commands: &[&["vscode-json-language-server", "--stdio"]],
        languages: &[Language::Json],
        install: "npm install -g vscode-langservers-extracted",
    },
    Spec {
        name: "yaml",
        commands: &[&["yaml-language-server", "--stdio"]],
        languages: &[Language::Yaml],
        install: "npm install -g yaml-language-server",
    },
    Spec {
        name: "toml",
        commands: &[&["taplo", "lsp", "stdio"]],
        languages: &[Language::Toml],
        install: "brew install taplo",
    },
    Spec {
        name: "java",
        commands: &[&["jdtls"]],
        languages: &[Language::Java],
        install: "brew install jdtls",
    },
    Spec {
        name: "swift",
        commands: &[&["sourcekit-lsp"]],
        languages: &[Language::Swift],
        install: "xcode-select --install",
    },
    Spec {
        name: "bend",
        commands: &[&["bend-language-server"]],
        languages: &[Language::Bend],
        install: "cargo install bend-language-server",
    },
    Spec {
        name: "markdown",
        commands: &[&["marksman", "server"]],
        languages: &[Language::Markdown],
        install: "brew install marksman",
    },
    Spec {
        name: "sql",
        // PostgreSQL's server (Supabase): syntax errors always; with a database in the
        // project's postgres-language-server.jsonc also type checks, completion of tables and
        // columns, and hovers. `postgrestools` is its name before 0.21.
        commands: &[&["postgres-language-server", "lsp-proxy"], &["postgrestools", "lsp-proxy"]],
        languages: &[Language::Sql],
        install: "brew install postgres-language-server || npm install -g @postgres-language-server/cli",
    },
    Spec {
        name: "robot",
        // RobotCode: completion, hovers and Go to Definition of keywords and variables,
        // and Robot's own errors. robotframework-lsp is the older server.
        commands: &[&["robotcode", "language-server", "--stdio"], &["robotframework_ls"]],
        languages: &[Language::Robot],
        // With the debugger and runner too, so Debug Test works from the same install.
        install: "uv tool install 'robotcode[languageserver,debugger,runner]' || pipx install 'robotcode[languageserver,debugger,runner]'",
    },
    Spec {
        name: "karate",
        // Built into codeos (karate_ls.rs), as Karate has no language server: Go to
        // Definition of read and call paths, variables and karate-config.js keys, hovers,
        // completion, references, and paths or tags that lead nowhere.
        commands: &[&["codeos", "karate-server"]],
        languages: &[Language::Gherkin],
        install: "true",
    },
];

// ---- servers added in config.toml --------------------------------------------------------

/// A language that only a server from config.toml knows: its files have no built-in
/// language, so they get `Language::Other` with this entry's index.
pub struct UserLanguage {
    /// The server's name, also the language's name and its LSP language id.
    pub name: &'static str,
    /// Extensions (without the dot) or whole file names.
    pub files: Vec<String>,
}

/// The servers config.toml adds or replaces: each `[lsp.<name>]` with `files`.
#[derive(Default)]
pub struct UserServers {
    pub specs: Vec<&'static Spec>,
    pub languages: Vec<UserLanguage>,
}

/// Reads the `[lsp.<name>]` sections that have `files`. Their strings are leaked: the
/// table is read once per process, and a `Spec` holds `'static` data like the built-ins.
///
/// ```toml
/// [lsp.elixir]
/// command = ["elixir-ls"]
/// files = ["ex", "exs"]
/// install = "brew install elixir-ls"
/// ```
pub fn user_servers(table: &toml::Table) -> UserServers {
    let leak = |s: &str| -> &'static str { Box::leak(s.to_string().into_boxed_str()) };
    let mut out = UserServers::default();
    let Some(servers) = table.get("lsp").and_then(|v| v.as_table()) else { return out };
    for (name, server) in servers {
        let strings = |key: &str| -> Option<Vec<String>> {
            Some(server.get(key)?.as_array()?.iter().filter_map(|s| s.as_str().map(String::from)).collect())
        };
        let (Some(command), Some(files)) = (strings("command"), strings("files")) else { continue };
        if command.is_empty() || files.is_empty() {
            continue;
        }
        let mut languages = Vec::new();
        let mut unknown = Vec::new();
        for file in &files {
            let path = if file.contains('.') { PathBuf::from(file) } else { PathBuf::from(format!("x.{file}")) };
            match Language::detect_builtin(&path) {
                Some(l) if !languages.contains(&l) => languages.push(l),
                Some(_) => {}
                None => unknown.push(file.clone()),
            }
        }
        if !unknown.is_empty() && out.languages.len() < u8::MAX as usize {
            languages.push(Language::Other(out.languages.len() as u8));
            out.languages.push(UserLanguage { name: leak(name), files: unknown });
        }
        let command: Vec<&'static str> = command.iter().map(|s| leak(s)).collect();
        let commands: &'static [&'static [&'static str]] = Box::leak(vec![&*Box::leak(command.into_boxed_slice())].into_boxed_slice());
        out.specs.push(Box::leak(Box::new(Spec {
            name: leak(name),
            commands,
            languages: Box::leak(languages.into_boxed_slice()),
            install: leak(server.get("install").and_then(|v| v.as_str()).unwrap_or("")),
        })));
    }
    out
}

/// This process's servers from config.toml, read on first use.
pub fn user() -> &'static UserServers {
    static USER: std::sync::OnceLock<UserServers> = std::sync::OnceLock::new();
    USER.get_or_init(|| {
        let text = std::fs::read_to_string(crate::config::dir().join("config.toml")).unwrap_or_default();
        text.parse::<toml::Table>().map(|t| user_servers(&t)).unwrap_or_default()
    })
}

/// Every server: config.toml's first, then the built-ins it does not replace.
pub fn specs() -> impl Iterator<Item = &'static Spec> {
    let user = &user().specs;
    user.iter().copied().chain(SPECS.iter().filter(|s| !user.iter().any(|u| u.name == s.name)))
}

/// The settings a server gets, by configuration section: in initialize, as
/// didChangeConfiguration once it is up, and in answers to workspace/configuration.
/// They turn on the inlay hints that gopls and the TypeScript server keep off by default.
pub fn settings(name: &str, root: &Path) -> Value {
    match name {
        "python" => python_settings(root),
        "go" => json!({ "gopls": { "hints": {
            "assignVariableTypes": true,
            "compositeLiteralFields": true,
            "constantValues": true,
            "functionTypeParameters": true,
            "parameterNames": true,
            "rangeVariableTypes": true
        } } }),
        "typescript" => {
            // tsserver's flat names (typescript-language-server) and VS Code's nested ones
            // (TypeScript 7's own server) side by side: neither reads the other's keys.
            let mut hints = ts_hints();
            let nested = json!({
                "parameterNames": { "enabled": "all", "suppressWhenArgumentMatchesName": true },
                "parameterTypes": { "enabled": true },
                "variableTypes": { "enabled": true, "suppressWhenTypeMatchesName": true },
                "propertyDeclarationTypes": { "enabled": true },
                "functionLikeReturnTypes": { "enabled": true },
                "enumMemberValues": { "enabled": true }
            });
            if let (Some(h), Some(n)) = (hints.as_object_mut(), nested.as_object()) {
                h.extend(n.clone());
            }
            json!({ "typescript": { "inlayHints": hints }, "javascript": { "inlayHints": hints }, "js/ts": { "inlayHints": hints } })
        }
        _ => Value::Null,
    }
}

/// Where the project's Python is, for basedpyright and pyright (`python.pythonPath`) and
/// pylsp's jedi (`environment`). Null when the project has no environment yet, so a path that
/// does not exist is never sent.
fn python_settings(root: &Path) -> Value {
    let env = crate::python::project_env(root);
    // The system python3 is what the server finds on its own.
    if env.source == crate::python::Source::System || (env.venv.is_none() && !env.python.is_file()) {
        return Value::Null;
    }
    let python = env.python.to_string_lossy().into_owned();
    let environment = env.venv.as_ref().filter(|v| v.is_dir()).map(|v| v.to_string_lossy().into_owned()).unwrap_or_else(|| python.clone());
    json!({
        "python": { "pythonPath": python },
        "pylsp": { "plugins": { "jedi": { "environment": environment } } }
    })
}

/// What a server's process needs in its environment (the Robot debugger's too). RobotCode runs from its own tool
/// environment (uv tool, pipx), where the libraries the project's tests import
/// (RequestsLibrary, Browser, SeleniumLibrary) are not: the project environment's
/// site-packages go on PYTHONPATH, so their keywords are found instead of reported missing.
pub(crate) fn server_env(name: &str, root: &Path) -> Vec<(String, String)> {
    if name != "robot" {
        return Vec::new();
    }
    let Some(venv) = crate::python::project_env(root).venv.filter(|v| v.is_dir()) else { return Vec::new() };
    let Some(site) = site_packages(&venv) else { return Vec::new() };
    let old = std::env::var_os("PYTHONPATH").unwrap_or_default();
    let joined = std::env::join_paths(std::iter::once(site).chain(std::env::split_paths(&old))).unwrap_or(old);
    vec![("PYTHONPATH".into(), joined.to_string_lossy().into_owned())]
}

/// A virtual environment's site-packages: lib/pythonX.Y/site-packages, or Lib/site-packages
/// on Windows.
fn site_packages(venv: &Path) -> Option<PathBuf> {
    let windows = venv.join("Lib").join("site-packages");
    if windows.is_dir() {
        return Some(windows);
    }
    std::fs::read_dir(venv.join("lib"))
        .ok()?
        .flatten()
        .map(|e| e.path().join("site-packages"))
        .filter(|p| p.is_dir())
        .min()
}

/// tsserver's own names for the same hints, which typescript-language-server takes as
/// initialize preferences.
fn ts_hints() -> Value {
    json!({
        "includeInlayParameterNameHints": "all",
        "includeInlayParameterNameHintsWhenArgumentMatchesName": false,
        "includeInlayFunctionParameterTypeHints": true,
        "includeInlayVariableTypeHints": true,
        "includeInlayVariableTypeHintsWhenTypeMatchesName": false,
        "includeInlayPropertyDeclarationTypeHints": true,
        "includeInlayFunctionLikeReturnTypeHints": true,
        "includeInlayEnumMemberValueHints": true
    })
}

fn initialization_options(name: &str, root: &Path) -> Value {
    match name {
        "go" => settings(name, root)["gopls"].clone(),
        "typescript" => json!({ "preferences": ts_hints() }),
        "rust" => rust_files(root),
        _ => Value::Null,
    }
}

/// rust-analyzer's `files` settings for a project: other git worktrees inside it (an agent's
/// `.claude/worktrees/x`, each with its own `target/`) are left out. Read as part of the
/// project, their files keep rust-analyzer's "Roots Scanned" from ending, and until it ends
/// hover, definitions and references answer nothing.
fn rust_files(root: &Path) -> Value {
    let exclude = nested_worktrees(root);
    if exclude.is_empty() { Value::Null } else { json!({ "files": { "exclude": exclude } }) }
}

/// The git worktrees inside `root` (not `root` itself), relative to it.
pub fn nested_worktrees(root: &Path) -> Vec<String> {
    let Ok(out) = std::process::Command::new("git").arg("-C").arg(root).args(["worktree", "list", "--porcelain"]).output() else {
        return Vec::new();
    };
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    worktrees_inside(&String::from_utf8_lossy(&out.stdout), &root)
}

fn worktrees_inside(porcelain: &str, root: &Path) -> Vec<String> {
    let mut found: Vec<String> = porcelain
        .lines()
        .filter_map(|l| l.strip_prefix("worktree "))
        .filter_map(|p| {
            let p = std::fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p));
            let rel = p.strip_prefix(root).ok()?;
            (!rel.as_os_str().is_empty()).then(|| rel.to_string_lossy().into_owned())
        })
        .collect();
    found.sort();
    found
}

/// The value at a dotted `section` ("gopls", "typescript.inlayHints"), or null.
pub fn section(settings: &Value, section: &str) -> Value {
    section.split('.').filter(|s| !s.is_empty()).try_fold(settings, |v, key| v.get(key)).cloned().unwrap_or(Value::Null)
}

pub fn spec_for(language: Language) -> Option<&'static Spec> {
    specs().find(|s| s.languages.contains(&language))
}

pub fn spec_named(name: &str) -> Option<&'static Spec> {
    let name = name.to_ascii_lowercase();
    let alias = match name.as_str() {
        "javascript" | "js" | "ts" | "tsx" => "typescript",
        "py" => "python",
        "rs" => "rust",
        "md" => "markdown",
        other => other,
    };
    specs().find(|s| s.name == alias)
}

/// Where a program is on PATH.
pub fn which(program: &str) -> Option<PathBuf> {
    if program.contains('/') {
        let p = PathBuf::from(program);
        return p.is_file().then_some(p);
    }
    let path = std::env::var_os("PATH")?;
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    // Tools installed by go, cargo, uv and pipx are often not on PATH in a GUI-started
    // terminal, and servers left over from nvim sit in Mason's folder, which is never on it.
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.push(home.join("go/bin"));
        dirs.push(home.join(".cargo/bin"));
        dirs.push(home.join(".local/bin"));
        // Bend 2's installer puts bend here.
        dirs.push(home.join(".bend/bin"));
        let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local/share"));
        dirs.push(data.join("nvim/mason/bin"));
    }
    dirs.into_iter().map(|d| d.join(program)).find(|p| p.is_file())
}

/// The command line that starts the server: the user's override from config.toml, or
/// the first built-in command found on PATH.
pub fn command_for(spec: &Spec, overrides: &HashMap<String, Vec<String>>) -> Option<Vec<String>> {
    if let Some(cmd) = overrides.get(spec.name) {
        return (!cmd.is_empty()).then(|| cmd.clone());
    }
    // bend-language-server reads Bend 1: with Bend 2 or later, CodeOS checks with bend itself.
    if spec.name == "bend"
        && crate::bendcheck::major().is_some_and(|v| v >= 2)
        && let Ok(exe) = std::env::current_exe()
    {
        return Some(vec![exe.to_string_lossy().into_owned(), "bend-check-server".into()]);
    }
    // Karate's server is this binary.
    if spec.name == "karate"
        && let Ok(exe) = std::env::current_exe()
    {
        return Some(vec![exe.to_string_lossy().into_owned(), "karate-server".into()]);
    }
    spec.commands
        .iter()
        .find(|c| {
            which(c[0]).is_some_and(|p| !is_empty_rustup_stub(&p))
                && (c[0] != "tsc" || tsc_major().is_some_and(|v| v >= 7))
        })
        .map(|c| c.iter().map(|s| s.to_string()).collect())
}

/// Whether `program` is a rustup proxy (it sits next to `rustup`, as in ~/.cargo/bin) for a
/// component that is not installed: `rustup component add` was never run, so starting it only
/// prints "Unknown binary". Asked once per process.
fn is_empty_rustup_stub(program: &Path) -> bool {
    static MISSING: std::sync::OnceLock<std::sync::Mutex<HashMap<PathBuf, bool>>> = std::sync::OnceLock::new();
    let Some(name) = program.file_name() else { return false };
    let rustup = program.with_file_name("rustup");
    if name == "rustup" || !rustup.is_file() {
        return false;
    }
    let cache = MISSING.get_or_init(Default::default);
    if let Some(&missing) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(program) {
        return missing;
    }
    let missing = Command::new(&rustup)
        .arg("which")
        .arg(name)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| !s.success());
    cache.lock().unwrap_or_else(|e| e.into_inner()).insert(program.to_path_buf(), missing);
    missing
}

/// The major version of the `tsc` on PATH ("Version 7.0.2" gives 7).
fn tsc_major() -> Option<u32> {
    let out = Command::new("tsc").arg("--version").stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    String::from_utf8_lossy(&out.stdout).trim().strip_prefix("Version ")?.split('.').next()?.parse().ok()
}

/// The language id LSP expects in didOpen.
pub fn language_id(language: Language) -> &'static str {
    match language {
        Language::Rust => "rust",
        Language::Go => "go",
        Language::GoMod => "go.mod",
        Language::GoWork => "go.work",
        Language::Python => "python",
        Language::JavaScript => "javascript",
        Language::TypeScript => "typescript",
        Language::Tsx => "typescriptreact",
        Language::Html => "html",
        Language::Java => "java",
        Language::Swift => "swift",
        Language::Bend => "bend",
        Language::Json => "json",
        Language::Yaml => "yaml",
        Language::Toml => "toml",
        Language::Markdown => "markdown",
        Language::Sql => "sql",
        Language::Robot => "robotframework",
        Language::Gherkin => "karate",
        Language::Other(i) => user().languages.get(i as usize).map_or("plaintext", |l| l.name),
        _ => "plaintext",
    }
}

// ---- URIs and positions ------------------------------------------------------------------

pub fn path_to_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for b in path.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(&rest[i + 1..i + 3], 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    Some(PathBuf::from(String::from_utf8(out).ok()?))
}

/// An LSP position (line, character) for a char index. `utf8` counts bytes, otherwise
/// UTF-16 code units, as the server agreed.
pub fn to_position(text: &Rope, pos: usize, utf8: bool) -> Value {
    let pos = pos.min(text.len_chars());
    let line = text.char_to_line(pos);
    let start = text.line_to_char(line);
    let character: usize = text
        .slice(start..pos)
        .chars()
        .map(|c| if utf8 { c.len_utf8() } else { c.len_utf16() })
        .sum();
    json!({ "line": line, "character": character })
}

/// The char index of an LSP position, clamped to the text.
pub fn from_position(text: &Rope, position: &Value, utf8: bool) -> usize {
    let line = position["line"].as_u64().unwrap_or(0) as usize;
    let character = position["character"].as_u64().unwrap_or(0) as usize;
    if line >= text.len_lines() {
        return text.len_chars();
    }
    let start = text.line_to_char(line);
    let mut units = 0;
    let mut pos = start;
    for c in text.line(line).chars() {
        if units >= character || c == '\n' || c == '\r' {
            break;
        }
        units += if utf8 { c.len_utf8() } else { c.len_utf16() };
        pos += 1;
    }
    pos
}

// ---- code actions ------------------------------------------------------------------------

/// The code actions a server answered with, in the order the editor and `codeos fix` show
/// them: disabled ones left out, preferred fixes first, then quick fixes, then the rest, each
/// group in the server's order.
pub fn order_code_actions(result: &Value) -> Vec<Value> {
    let mut list: Vec<Value> = result.as_array().cloned().unwrap_or_default().into_iter().filter(|a| a["disabled"].is_null()).collect();
    list.sort_by_key(|a| {
        let kind = a["kind"].as_str().unwrap_or("");
        (!a["isPreferred"].as_bool().unwrap_or(false), !kind.starts_with("quickfix"))
    });
    list
}

// ---- edits -------------------------------------------------------------------------------

/// One text replacement, in LSP positions.
#[derive(Clone, Debug)]
pub struct TextEdit {
    pub start: Value,
    pub end: Value,
    pub text: String,
}

/// The edits of a `TextEdit[]` answer (formatting, range formatting); none for null.
pub fn text_edits(result: &Value) -> Vec<TextEdit> {
    result
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| TextEdit { start: t["range"]["start"].clone(), end: t["range"]["end"].clone(), text: t["newText"].as_str().unwrap_or("").to_string() })
        .collect()
}

/// The edits of a WorkspaceEdit, per file.
pub fn workspace_edits(edit: &Value) -> Vec<(PathBuf, Vec<TextEdit>)> {
    let mut out: Vec<(PathBuf, Vec<TextEdit>)> = Vec::new();
    // Files are renamed after every text edit (see `apply_file_operations`), so an edit that
    // names a file by the path an earlier rename gives it goes to the file's old path.
    let mut renamed: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut push = |uri: &str, edits: &Value, renamed: &[(PathBuf, PathBuf)]| {
        let Some(mut path) = uri_to_path(uri) else { return };
        while let Some((old, _)) = renamed.iter().rev().find(|(_, new)| *new == path) {
            path = old.clone();
        }
        let list: Vec<TextEdit> = edits
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| TextEdit {
                start: e["range"]["start"].clone(),
                end: e["range"]["end"].clone(),
                text: e["newText"].as_str().unwrap_or("").to_string(),
            })
            .collect();
        match out.iter_mut().find(|(p, _)| *p == path) {
            Some((_, existing)) => existing.extend(list),
            None => out.push((path, list)),
        }
    };
    if let Some(changes) = edit["documentChanges"].as_array() {
        for change in changes {
            if let Some(uri) = change["textDocument"]["uri"].as_str() {
                push(uri, &change["edits"], &renamed);
            } else if let (Some("rename"), Some(old), Some(new)) =
                (change["kind"].as_str(), change["oldUri"].as_str().and_then(uri_to_path), change["newUri"].as_str().and_then(uri_to_path))
            {
                renamed.push((old, new));
            }
        }
    } else if let Some(changes) = edit["changes"].as_object() {
        for (uri, edits) in changes {
            push(uri, edits, &renamed);
        }
    }
    out
}

/// A file a workspace edit makes, moves or removes: LSP's resource operations, which a
/// server sends when renaming a Rust module renames its file, say.
#[derive(Debug, Clone, PartialEq)]
pub enum FileOp {
    Create(PathBuf),
    Rename(PathBuf, PathBuf),
    Delete(PathBuf),
}

/// The resource operations in a workspace edit's documentChanges, in order.
pub fn file_operations(edit: &Value) -> Vec<FileOp> {
    edit["documentChanges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let path = |key: &str| c[key].as_str().and_then(uri_to_path);
            match c["kind"].as_str()? {
                "create" => Some(FileOp::Create(path("uri")?)),
                "rename" => Some(FileOp::Rename(path("oldUri")?, path("newUri")?)),
                "delete" => Some(FileOp::Delete(path("uri")?)),
                _ => None,
            }
        })
        .collect()
}

/// Carries out a workspace edit's file operations on disk, in two passes around its text
/// edits: `before` makes the files it creates (so edits can fill them), and after the text
/// edits the renames and deletes run, since `workspace_edits` names every edited file by its
/// path before any rename. A deleted file goes to the Trash. The caller asks the server's
/// willRenameFiles for a rename first (see `codeos rename` and the editor's Move).
pub fn apply_file_operations(ops: &[FileOp], before: bool) -> std::io::Result<()> {
    for op in ops {
        match op {
            FileOp::Create(path) if before && !path.exists() => {
                path.parent().map_or(Ok(()), std::fs::create_dir_all)?;
                std::fs::write(path, "")?;
            }
            FileOp::Rename(from, to) if !before => crate::mv::move_on_disk(from, to)?,
            FileOp::Delete(path) if !before && path.exists() => {
                trash::delete(path).map_err(|e| std::io::Error::other(e.to_string()))?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Applies edits to a text, last first so earlier positions stay valid. Returns each
/// edit's original char range and the length of its new text, in text order.
pub fn apply_edits(text: &mut Rope, edits: &[TextEdit], utf8: bool) -> Vec<(usize, usize, usize)> {
    let mut resolved: Vec<(usize, usize, &str)> = edits
        .iter()
        .map(|e| {
            let start = from_position(text, &e.start, utf8);
            (start, from_position(text, &e.end, utf8).max(start), e.text.as_str())
        })
        .collect();
    resolved.sort_by_key(|(s, e, _)| (*s, *e));
    for &(start, end, new) in resolved.iter().rev() {
        text.remove(start..end);
        text.insert(start, new);
    }
    resolved.iter().map(|&(s, e, new)| (s, e, new.chars().count())).collect()
}

/// Where a char position moves to after edits returned by `apply_edits`.
pub fn shift_position(pos: usize, applied: &[(usize, usize, usize)]) -> usize {
    let mut delta: isize = 0;
    for &(s, e, len) in applied {
        if e <= pos {
            delta += len as isize - (e - s) as isize;
        } else if s < pos {
            // Inside a replaced range: the start of its new text.
            return (s as isize + delta) as usize;
        }
    }
    (pos as isize + delta).max(0) as usize
}

// ---- the connection ----------------------------------------------------------------------

/// A message from a server, tagged with the server's name.
pub struct Incoming {
    pub server: &'static str,
    pub message: Value,
}

/// What a request was for, so its response can be handled.
#[derive(Clone, Debug)]
pub enum Pending {
    Initialize,
    Definition,
    References,
    Hover,
    Rename { new_name: String },
    CodeActions,
    /// codeAction/resolve: the action's edit, then its command.
    Resolve,
    /// workspace/executeCommand: its edits arrive as workspace/applyEdit.
    Execute,
    /// Completion for the word starting at this char index.
    Completion { start: usize },
    SignatureHelp,
    InlayHint { path: PathBuf, revision: u64 },
    /// textDocument/semanticTokens/full for this file at this revision.
    Semantic { path: PathBuf, revision: u64 },
    /// textDocument/documentHighlight at the cursor of `key`.
    DocHighlight { key: crate::highlight::Key },
    /// Format Document for this file at this revision.
    /// `save`: Save is waiting for this (format on save).
    Format { path: std::path::PathBuf, revision: u64, save: bool },
    /// textDocument/diagnostic for a file.
    Diagnostic { path: std::path::PathBuf },
    /// prepareCallHierarchy, incomingCalls or outgoingCalls (src/calls.rs).
    CallHierarchy(crate::calls::Ask),
    /// workspace/willRenameFiles before Rename / Move moves `from` to `to` (src/mv.rs).
    WillRename { from: PathBuf, to: PathBuf, input: String },
    /// textDocument/documentSymbol for the Outline and the breadcrumbs (src/outline.rs).
    DocumentSymbol { path: PathBuf, revision: u64 },
}

pub struct Server {
    child: Child,
    stdin: ChildStdin,
    next_id: i64,
    pub pending: HashMap<i64, Pending>,
    /// Whether the server answered initialize; requests wait until then.
    pub ready: bool,
    queued: Vec<Value>,
    /// Positions count UTF-8 bytes (when the server agreed), else UTF-16 units.
    pub utf8: bool,
    pub capabilities: Value,
    /// The semantic token legend, when the server answers semanticTokens/full.
    pub legend: Option<crate::semantic::Legend>,
    /// The version last sent for each open file.
    pub versions: HashMap<PathBuf, (i32, u64)>,
    /// This server's settings, by section (see `settings`).
    settings: Value,
    /// The last lines the server wrote to stderr, to say why it stopped.
    stderr: std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<String>>>,
}

impl Server {
    /// Why the server process is gone, if it is: its exit status and the last thing it
    /// wrote to stderr (a rustup stub, for one, says the component is not installed).
    pub fn exited(&mut self) -> Option<String> {
        let status = self.child.try_wait().ok()??;
        // Give the stderr reader a moment to take the last lines.
        std::thread::sleep(std::time::Duration::from_millis(50));
        let lines = self.stderr.lock().unwrap_or_else(|e| e.into_inner());
        let said = lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
        Some(if said.is_empty() { format!("stopped ({status})") } else { format!("stopped ({status}): {said}") })
    }

    /// Starts a server for a project and sends initialize.
    pub fn start(spec: &'static Spec, command: &[String], root: &Path, tx: Sender<Incoming>) -> std::io::Result<Server> {
        let program = which(&command[0]).unwrap_or_else(|| PathBuf::from(&command[0]));
        let mut child = Command::new(program)
            .args(&command[1..])
            .envs(server_env(spec.name, root))
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        // Read stderr all along (a full pipe would stop the server), keeping the last lines.
        let stderr = std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
        if let Some(err) = child.stderr.take() {
            let lines = stderr.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    let mut lines = lines.lock().unwrap_or_else(|e| e.into_inner());
                    if lines.len() == 3 {
                        lines.pop_front();
                    }
                    lines.push_back(line);
                }
            });
        }
        let stdout = child.stdout.take().expect("piped stdout");
        let name = spec.name;
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Some(message) = read_message(&mut reader) {
                if tx.send(Incoming { server: name, message }).is_err() {
                    break;
                }
            }
        });
        let mut server = Server {
            child,
            stdin,
            next_id: 1,
            pending: HashMap::new(),
            ready: false,
            queued: Vec::new(),
            utf8: false,
            capabilities: Value::Null,
            legend: None,
            versions: HashMap::new(),
            settings: settings(spec.name, root),
            stderr,
        };
        let options = initialization_options(spec.name, root);
        // rust-analyzer also asks for its settings after initialize; answer with the same.
        if spec.name == "rust" && !options.is_null() {
            server.settings = json!({ "rust-analyzer": options.clone() });
        }
        let mut params = json!({
            "processId": std::process::id(),
            "rootUri": path_to_uri(root),
            "workspaceFolders": [{ "uri": path_to_uri(root), "name": root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() }],
            "clientInfo": { "name": "codeos", "version": env!("CARGO_PKG_VERSION") },
            "capabilities": {
                "general": { "positionEncodings": ["utf-8", "utf-16"] },
                "workspace": { "workspaceEdit": { "documentChanges": true, "resourceOperations": ["create", "rename", "delete"], "failureHandling": "abort" }, "workspaceFolders": true, "configuration": true, "applyEdit": true, "inlayHint": { "refreshSupport": true }, "semanticTokens": { "refreshSupport": true }, "fileOperations": { "willRename": true, "didRename": true } },
                "window": { "workDoneProgress": true },
                "textDocument": {
                    "synchronization": { "didSave": true },
                    "publishDiagnostics": { "relatedInformation": true },
                    "diagnostic": { "relatedInformation": true },
                    "hover": { "contentFormat": ["markdown", "plaintext"] },
                    "definition": { "linkSupport": false },
                    "references": {},
                    // Nested symbols with a selectionRange: without it servers answer a flat
                    // list whose position is where the item starts (`pub`), not its name.
                    "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
                    "rename": { "prepareSupport": false },
                    "formatting": { "dynamicRegistration": false },
                    "signatureHelp": { "signatureInformation": { "parameterInformation": { "labelOffsetSupport": true }, "activeParameterSupport": true } },
                    "inlayHint": {},
                    "documentHighlight": {},
                    "semanticTokens": crate::semantic::capability(),
                    "implementation": { "linkSupport": false },
                    "typeDefinition": { "linkSupport": false },
                    "callHierarchy": { "dynamicRegistration": false },
                    "completion": crate::completion::completion_capability(),
                    "codeAction": {
                        "codeActionLiteralSupport": { "codeActionKind": { "valueSet": [
                            "", "quickfix", "refactor", "refactor.extract", "refactor.inline",
                            "refactor.rewrite", "source", "source.organizeImports"
                        ] } },
                        "dataSupport": true,
                        "resolveSupport": { "properties": ["edit"] }
                    }
                }
            }
        });
        if !options.is_null() {
            params["initializationOptions"] = options;
        }
        let id = server.next_id;
        server.next_id += 1;
        server.pending.insert(id, Pending::Initialize);
        if let Err(e) = server.write(&json!({ "jsonrpc": "2.0", "id": id, "method": "initialize", "params": params })) {
            // A server that exits at once (a rustup stub without the component) closes its
            // input: say what it printed rather than "broken pipe".
            let _ = server.child.wait();
            return Err(server.exited().map_or(e, std::io::Error::other));
        }
        Ok(server)
    }

    fn write(&mut self, message: &Value) -> std::io::Result<()> {
        let body = message.to_string();
        write!(self.stdin, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
        self.stdin.flush()
    }

    /// Sends now, or after initialize when the server is not ready yet.
    fn send(&mut self, message: Value) {
        if self.ready {
            let _ = self.write(&message);
        } else {
            self.queued.push(message);
        }
    }

    pub fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    pub fn request(&mut self, method: &str, params: Value, pending: Pending) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        self.pending.insert(id, pending);
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        id
    }

    /// Handles the initialize response: sends initialized and everything that waited.
    pub fn initialized(&mut self, result: &Value) {
        self.capabilities = result["capabilities"].clone();
        self.legend = crate::semantic::legend(&self.capabilities);
        self.utf8 = self.capabilities["positionEncoding"].as_str() == Some("utf-8");
        self.ready = true;
        let _ = self.write(&json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }));
        if !self.settings.is_null() {
            let settings = self.settings.clone();
            let _ = self.write(&json!({ "jsonrpc": "2.0", "method": "workspace/didChangeConfiguration", "params": { "settings": settings } }));
        }
        for message in std::mem::take(&mut self.queued) {
            let _ = self.write(&message);
        }
    }

    /// Answers a request the server sent us (configuration, progress, ...) so it never waits.
    pub fn reply(&mut self, id: &Value, method: &str, params: &Value) {
        let result = match method {
            "workspace/configuration" => {
                let items = params["items"].as_array().cloned().unwrap_or_default();
                Value::Array(items.iter().map(|i| section(&self.settings, i["section"].as_str().unwrap_or(""))).collect())
            }
            _ => Value::Null,
        };
        let _ = self.write(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }

    /// Answers a server's request with a result.
    pub fn respond(&mut self, id: &Value, result: Value) {
        let _ = self.write(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }

    pub fn shutdown(&mut self) {
        if self.ready {
            let _ = self.write(&json!({ "jsonrpc": "2.0", "id": 0, "method": "shutdown" }));
            let _ = self.write(&json!({ "jsonrpc": "2.0", "method": "exit" }));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Reads one Content-Length framed message. None when the stream ends.
pub fn read_message(reader: &mut impl BufRead) -> Option<Value> {
    loop {
        let mut length = None;
        loop {
            let mut header = String::new();
            if reader.read_line(&mut header).ok()? == 0 {
                return None;
            }
            let header = header.trim_end();
            if header.is_empty() {
                break;
            }
            if let Some(v) = header.strip_prefix("Content-Length:") {
                length = v.trim().parse::<usize>().ok();
            }
        }
        let Some(length) = length else { continue };
        let mut body = vec![0; length];
        reader.read_exact(&mut body).ok()?;
        if let Ok(value) = serde_json::from_slice(&body) {
            return Some(value);
        }
    }
}

/// A hover result as Markdown. Code a server sends as `{language, value}` becomes a fence in
/// that language, so it is highlighted; plain text becomes a `text` fence, so its indentation
/// and brackets are shown as they are instead of read as Markdown.
pub fn hover_text(result: &Value) -> String {
    fn part(v: &Value) -> String {
        match v {
            Value::String(s) => s.clone(),
            Value::Object(o) => {
                let value = o.get("value").and_then(|v| v.as_str()).unwrap_or("").trim_end();
                if let Some(language) = o.get("language").and_then(|l| l.as_str()) {
                    format!("```{language}\n{value}\n```")
                } else if o.get("kind").and_then(|k| k.as_str()) == Some("plaintext") && !value.is_empty() {
                    format!("```text\n{value}\n```")
                } else {
                    value.to_string()
                }
            }
            Value::Array(a) => a.iter().map(part).collect::<Vec<_>>().join("\n\n"),
            _ => String::new(),
        }
    }
    part(&result["contents"]).trim().to_string()
}

#[cfg(test)]
mod hover_tests {
    use super::*;

    #[test]
    fn hover_code_is_fenced_and_plain_text_kept_as_is() {
        let marked = serde_json::json!({"contents": [{"language": "go", "value": "type T struct {\n\tX []int\n}"}, "Doc."]});
        assert_eq!(hover_text(&marked), "```go\ntype T struct {\n\tX []int\n}\n```\n\nDoc.");
        let plain = serde_json::json!({"contents": {"kind": "plaintext", "value": "f(a []int)"}});
        assert_eq!(hover_text(&plain), "```text\nf(a []int)\n```");
        let md = serde_json::json!({"contents": {"kind": "markdown", "value": "```rust\nfn x()\n```"}});
        assert_eq!(hover_text(&md), "```rust\nfn x()\n```");
    }
}

/// The locations of a definition or references result.
pub fn locations(result: &Value) -> Vec<(PathBuf, Value)> {
    let list = match result {
        Value::Array(a) => a.clone(),
        Value::Null => Vec::new(),
        other => vec![other.clone()],
    };
    list.iter()
        .filter_map(|l| {
            let uri = l["uri"].as_str().or_else(|| l["targetUri"].as_str())?;
            let range = if l["range"].is_null() { &l["targetSelectionRange"] } else { &l["range"] };
            Some((uri_to_path(uri)?, range["start"].clone()))
        })
        .collect()
}

/// A diagnostic, in char positions of the text it was reported for.
#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub start: Value,
    pub end: Value,
    /// 1 error, 2 warning, 3 information, 4 hint.
    pub severity: u8,
    pub message: String,
    /// As the server sent it, to give back in a code action request.
    pub raw: Value,
}

pub fn diagnostics(params: &Value) -> Option<(PathBuf, Vec<Diagnostic>)> {
    let path = uri_to_path(params["uri"].as_str()?)?;
    let list = params["diagnostics"]
        .as_array()?
        .iter()
        .map(|d| Diagnostic {
            start: d["range"]["start"].clone(),
            end: d["range"]["end"].clone(),
            severity: d["severity"].as_u64().unwrap_or(1) as u8,
            message: d["message"].as_str().unwrap_or("").to_string(),
            raw: d.clone(),
        })
        .collect();
    Some((path, list))
}

pub fn channel_pair() -> (Sender<Incoming>, Receiver<Incoming>) {
    channel()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_rustup_stub_without_its_component_is_not_a_server() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("codeos-rustup-stub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = |name: &str, body: &str| {
            let p = dir.join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        // rustup which answers yes for one component and no for the other.
        script("rustup", r#"[ "$2" = "rust-analyzer" ] && exit 0; exit 1"#);
        let installed = script("rust-analyzer", "exit 0");
        let missing = script("rust-src-stub", "exit 1");
        let alone = std::env::temp_dir().join(format!("codeos-no-rustup-{}", std::process::id()));
        std::fs::create_dir_all(&alone).unwrap();
        let elsewhere = alone.join("rust-analyzer");
        std::fs::write(&elsewhere, "").unwrap();

        assert!(!is_empty_rustup_stub(&installed));
        assert!(is_empty_rustup_stub(&missing));
        assert!(!is_empty_rustup_stub(&elsewhere), "a server with no rustup beside it is used as is");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&alone);
    }

    #[test]
    fn config_toml_adds_servers_for_new_and_known_languages() {
        let table: toml::Table = r#"
            [lsp.java]
            command = ["my-jdtls"]

            [lsp.elixir]
            command = ["elixir-ls"]
            files = ["ex", "exs", "mix.lock"]
            install = "brew install elixir-ls"

            [lsp.mdx]
            command = ["mdx-server", "--stdio"]
            files = ["md", "mdx"]
        "#
        .parse()
        .unwrap();
        let user = user_servers(&table);
        // [lsp.java] only overrides a command: no new server.
        let names: Vec<&str> = user.specs.iter().map(|s| s.name).collect();
        assert_eq!(names, ["elixir", "mdx"]);
        let elixir = user.specs[0];
        assert_eq!(elixir.commands, &[&["elixir-ls"][..]]);
        assert_eq!(elixir.install, "brew install elixir-ls");
        assert_eq!(elixir.languages, &[Language::Other(0)]);
        assert_eq!(user.languages[0].name, "elixir");
        assert_eq!(user.languages[0].files, ["ex", "exs", "mix.lock"]);
        // .md is Markdown already; .mdx is new, so the server serves both.
        assert_eq!(user.specs[1].languages, &[Language::Markdown, Language::Other(1)]);
        assert_eq!(user.specs[1].install, "");
    }

    #[test]
    fn only_worktrees_inside_the_project_are_left_out() {
        let porcelain = "worktree /no/such/p\nHEAD 1\nbranch refs/heads/main\n\nworktree /no/such/p/.claude/worktrees/a\nHEAD 2\n\nworktree /no/such/elsewhere\nHEAD 3\n";
        assert_eq!(worktrees_inside(porcelain, Path::new("/no/such/p")), [".claude/worktrees/a"]);
        assert!(worktrees_inside("worktree /no/such/p\n", Path::new("/no/such/p")).is_empty());
        assert!(rust_files(&std::env::temp_dir().join("codeos-no-repo-here")).is_null());
    }

    #[test]
    fn python_settings_point_at_the_projects_venv_only_when_it_exists() {
        let dir = std::env::temp_dir().join(format!("codeos-pyenv-lsp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".venv/bin")).unwrap();
        assert!(settings("python", &dir).is_null());
        std::fs::write(dir.join(".venv/pyvenv.cfg"), "home = /usr/bin\n").unwrap();
        std::fs::write(dir.join(".venv/bin/python"), "").unwrap();
        let s = settings("python", &dir);
        assert!(section(&s, "python.pythonPath").as_str().unwrap().ends_with(".venv/bin/python"));
        assert!(section(&s, "pylsp.plugins.jedi.environment").as_str().unwrap().ends_with(".venv"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn settings_turn_on_go_and_typescript_hints() {
        let go = settings("go", Path::new("/p"));
        assert_eq!(section(&go, "gopls")["hints"]["parameterNames"], true);
        assert_eq!(initialization_options("go", Path::new("/p"))["hints"]["assignVariableTypes"], true);
        let ts = settings("typescript", Path::new("/p"));
        assert_eq!(section(&ts, "typescript.inlayHints")["includeInlayVariableTypeHints"], true);
        assert_eq!(section(&ts, "javascript")["inlayHints"]["includeInlayParameterNameHints"], "all");
        assert_eq!(section(&ts, "js/ts.inlayHints.variableTypes.enabled"), true);
        assert_eq!(initialization_options("typescript", Path::new("/p"))["preferences"]["includeInlayFunctionLikeReturnTypeHints"], true);
        // Unknown sections and servers without settings answer null.
        assert!(section(&ts, "html").is_null());
        assert!(section(&settings("rust", Path::new("/p")),"rust-analyzer").is_null());
    }

    #[test]
    fn uri_round_trip() {
        let p = PathBuf::from("/tmp/a b/ü.rs");
        let uri = path_to_uri(&p);
        assert_eq!(uri, "file:///tmp/a%20b/%C3%BC.rs");
        assert_eq!(uri_to_path(&uri).unwrap(), p);
    }

    #[test]
    fn positions_in_utf16_and_utf8() {
        let text = Rope::from_str("a😀b\nxy");
        // 😀 is two UTF-16 units and four UTF-8 bytes.
        assert_eq!(to_position(&text, 2, false), json!({"line": 0, "character": 3}));
        assert_eq!(to_position(&text, 2, true), json!({"line": 0, "character": 5}));
        assert_eq!(from_position(&text, &json!({"line": 0, "character": 3}), false), 2);
        assert_eq!(from_position(&text, &json!({"line": 1, "character": 1}), false), 5);
        assert_eq!(from_position(&text, &json!({"line": 9, "character": 0}), false), 6);
    }

    #[test]
    fn edits_apply_last_first() {
        let mut text = Rope::from_str("let foo = foo + 1;\n");
        let at = |c: u64| json!({"line": 0, "character": c});
        let edits = vec![
            TextEdit { start: at(4), end: at(7), text: "bar".into() },
            TextEdit { start: at(10), end: at(13), text: "bar".into() },
        ];
        apply_edits(&mut text, &edits, false);
        assert_eq!(text.to_string(), "let bar = bar + 1;\n");
    }

    #[test]
    fn reads_framed_messages() {
        let body = r#"{"jsonrpc":"2.0","id":1,"result":null}"#;
        let input = format!("Content-Length: {}\r\n\r\n{}", body.len(), body);
        let mut reader = std::io::Cursor::new(input.into_bytes());
        let v = read_message(&mut reader).unwrap();
        assert_eq!(v["id"], 1);
        assert!(read_message(&mut reader).is_none());
    }

    #[test]
    fn workspace_edit_shapes() {
        let a = json!({"changes": {"file:///x.rs": [{"range": {"start": {"line":0,"character":0}, "end": {"line":0,"character":1}}, "newText": "y"}]}});
        assert_eq!(workspace_edits(&a)[0].0, PathBuf::from("/x.rs"));
        let b = json!({"documentChanges": [{"textDocument": {"uri": "file:///x.rs", "version": 1}, "edits": []}]});
        assert_eq!(workspace_edits(&b).len(), 1);
    }

    #[test]
    fn a_module_rename_edits_files_then_renames_one() {
        // As rust-analyzer renames `mod tools` to `mod toolbox`: the declaration, a use, then
        // the file, and an edit after the rename that names the file by its new path.
        let edit = json!({"documentChanges": [
            {"textDocument": {"uri": "file:///p/src/main.rs", "version": 1}, "edits": [{"range": {"start": {"line": 0, "character": 4}, "end": {"line": 0, "character": 9}}, "newText": "toolbox"}]},
            {"kind": "rename", "oldUri": "file:///p/src/tools.rs", "newUri": "file:///p/src/toolbox.rs"},
            {"textDocument": {"uri": "file:///p/src/toolbox.rs", "version": 1}, "edits": [{"range": {"start": {"line": 2, "character": 0}, "end": {"line": 2, "character": 0}}, "newText": "x"}]},
        ]});
        let paths: Vec<PathBuf> = workspace_edits(&edit).into_iter().map(|(p, _)| p).collect();
        assert_eq!(paths, vec![PathBuf::from("/p/src/main.rs"), PathBuf::from("/p/src/tools.rs")]);
        assert_eq!(file_operations(&edit), vec![FileOp::Rename(PathBuf::from("/p/src/tools.rs"), PathBuf::from("/p/src/toolbox.rs"))]);

        let dir = std::env::temp_dir().join(format!("codeos-fileops-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tools.rs"), "fn a() {}").unwrap();
        let ops = vec![FileOp::Create(dir.join("new/made.rs")), FileOp::Rename(dir.join("tools.rs"), dir.join("toolbox.rs"))];
        apply_file_operations(&ops, true).unwrap();
        assert!(dir.join("new/made.rs").exists() && dir.join("tools.rs").exists(), "creates first, renames later");
        apply_file_operations(&ops, false).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("toolbox.rs")).unwrap(), "fn a() {}");
        std::fs::remove_dir_all(dir).ok();
    }
}
