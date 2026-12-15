//! Languages and syntax highlighting with tree-sitter.

use std::cell::RefCell;
use std::path::Path;
use std::sync::OnceLock;

use ratatui::style::{Color, Modifier, Style};
use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator, Tree};
use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

/// The languages CodeOS knows by name. Only some have a grammar for highlighting.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Language {
    Rust,
    Go,
    Python,
    JavaScript,
    TypeScript,
    Tsx,
    Json,
    Shell,
    Markdown,
    Toml,
    Yaml,
    Html,
    Css,
    C,
    Cpp,
    Java,
    Sql,
    /// pip requirements files: requirements.txt, requirements-dev.txt, constraints.txt ...
    Requirements,
    Dockerfile,
    Makefile,
    /// A Go module's go.mod.
    GoMod,
    /// A Go workspace's go.work.
    GoWork,
    Bend,
    Swift,
    /// Comma- and tab-separated values: columns colored by `csv::spans`, and a table view.
    Csv,
    Tsv,
    /// A diff or patch: lines colored by their first character.
    Diff,
    /// HTTP requests (.http, .rest) and the response view, colored by `http::spans`.
    Http,
    /// A MongoDB playground (.mongodb.js, .mongodb): JavaScript run by mongosh (src/db.rs),
    /// colored as JavaScript.
    MongoDb,
    /// Robot Framework suites and resources (.robot, .resource), colored by `robot::spans`.
    Robot,
    /// Gherkin feature files (.feature), Karate's included, colored by `gherkin::spans`.
    Gherkin,
    /// A language only a server in config.toml knows: an index into `lsp::user().languages`.
    Other(u8),
}

impl Language {
    /// The built-in language for a path, else one a config.toml server claims by its
    /// extension or file name.
    pub fn detect(path: &Path) -> Option<Language> {
        Language::detect_builtin(path).or_else(|| {
            let name = path.file_name()?.to_str()?;
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            let i = crate::lsp::user().languages.iter().position(|l| l.files.iter().any(|f| f == name || f.eq_ignore_ascii_case(ext)))?;
            Some(Language::Other(i as u8))
        })
    }

    pub fn detect_builtin(path: &Path) -> Option<Language> {
        let name = path.file_name()?.to_str()?;
        match name {
            "Dockerfile" | "Containerfile" => return Some(Language::Dockerfile),
            "Makefile" | "makefile" | "GNUmakefile" => return Some(Language::Makefile),
            "go.mod" => return Some(Language::GoMod),
            "go.work" => return Some(Language::GoWork),
            _ if is_requirements(path, name) => return Some(Language::Requirements),
            _ if name.to_ascii_lowercase().ends_with(".mongodb.js") => return Some(Language::MongoDb),
            ".bashrc" | ".zshrc" | ".profile" | ".bash_profile" | ".zprofile" => {
                return Some(Language::Shell);
            }
            _ => {}
        }
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "rs" => Language::Rust,
            "go" => Language::Go,
            "py" | "pyi" => Language::Python,
            "js" | "mjs" | "cjs" | "jsx" => Language::JavaScript,
            "ts" | "mts" | "cts" => Language::TypeScript,
            "tsx" => Language::Tsx,
            "json" | "jsonc" => Language::Json,
            "sh" | "bash" | "zsh" => Language::Shell,
            "md" | "markdown" => Language::Markdown,
            "toml" => Language::Toml,
            "yaml" | "yml" => Language::Yaml,
            "html" | "htm" => Language::Html,
            "css" | "scss" => Language::Css,
            "c" | "h" => Language::C,
            "cc" | "cpp" | "cxx" | "hpp" | "hh" => Language::Cpp,
            "java" => Language::Java,
            "sql" => Language::Sql,
            "mk" => Language::Makefile,
            "bend" => Language::Bend,
            "swift" => Language::Swift,
            "diff" | "patch" => Language::Diff,
            "csv" => Language::Csv,
            "tsv" => Language::Tsv,
            "http" | "rest" => Language::Http,
            "mongodb" => Language::MongoDb,
            "robot" | "resource" => Language::Robot,
            "feature" => Language::Gherkin,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Language::Rust => "Rust",
            Language::Go => "Go",
            Language::Python => "Python",
            Language::JavaScript => "JavaScript",
            Language::TypeScript => "TypeScript",
            Language::Tsx => "TypeScript JSX",
            Language::Json => "JSON",
            Language::Shell => "Shell",
            Language::Markdown => "Markdown",
            Language::Toml => "TOML",
            Language::Yaml => "YAML",
            Language::Html => "HTML",
            Language::Css => "CSS",
            Language::C => "C",
            Language::Cpp => "C++",
            Language::Java => "Java",
            Language::Sql => "SQL",
            Language::Requirements => "pip requirements",
            Language::Dockerfile => "Dockerfile",
            Language::Makefile => "Makefile",
            Language::GoMod => "go.mod",
            Language::GoWork => "go.work",
            Language::Bend => "Bend",
            Language::Swift => "Swift",
            Language::Diff => "Diff",
            Language::Csv => "CSV",
            Language::Tsv => "TSV",
            Language::Http => "HTTP",
            Language::MongoDb => "MongoDB",
            Language::Robot => "Robot Framework",
            Language::Gherkin => "Gherkin",
            Language::Other(i) => crate::lsp::user().languages.get(i as usize).map_or("Other", |l| l.name),
        }
    }

    /// What starts a line comment, for Toggle Comment.
    pub fn line_comment(self) -> Option<&'static str> {
        match self {
            Language::Rust
            | Language::Go
            | Language::JavaScript
            | Language::TypeScript
            | Language::Tsx
            | Language::C
            | Language::Cpp
            | Language::Java
            | Language::Swift
            | Language::GoMod
            | Language::GoWork
            | Language::MongoDb
            | Language::Json => Some("//"),
            Language::Python
            | Language::Shell
            | Language::Toml
            | Language::Yaml
            | Language::Dockerfile
            | Language::Makefile
            | Language::Http
            | Language::Robot
            | Language::Gherkin
            | Language::Bend => Some("#"),
            Language::Sql => Some("--"),
            Language::Requirements => Some("#"),
            Language::Markdown | Language::Html | Language::Css | Language::Diff | Language::Csv | Language::Tsv | Language::Other(_) => None,
        }
    }

    /// Whether the language indents with tabs by convention.
    pub fn uses_tabs(self) -> bool {
        matches!(self, Language::Go | Language::GoMod | Language::GoWork | Language::Makefile)
    }

    /// Slot in the grammar table, for languages with a grammar.
    fn grammar(self) -> Option<usize> {
        Some(match self {
            Language::Rust => 0,
            Language::Go => 1,
            Language::Python => 2,
            Language::JavaScript | Language::MongoDb => 3,
            Language::TypeScript => 4,
            Language::Tsx => 5,
            Language::Json => 6,
            Language::Shell => 7,
            Language::Bend => 8,
            Language::Toml => 9,
            Language::Yaml => 10,
            Language::Makefile => 11,
            Language::Markdown => 12,
            Language::GoMod => 13,
            Language::Sql => 14,
            Language::Requirements => 15,
            _ => return None,
        })
    }
}

/// Highlight names CodeOS colors. tree-sitter matches each capture to the longest prefix here.
const NAMES: &[&str] = &[
    "attribute",
    "boolean",
    "comment",
    "constant",
    "constant.builtin",
    "constructor",
    "escape",
    "function",
    "function.builtin",
    "function.macro",
    "function.method",
    "keyword",
    "label",
    "module",
    "number",
    "operator",
    "property",
    "punctuation",
    "punctuation.special",
    "string",
    "string.special",
    "tag",
    "text.emphasis",
    "text.literal",
    "text.reference",
    "text.strong",
    "text.title",
    "text.uri",
    "type",
    "type.builtin",
    "variable.builtin",
    "variable.parameter",
];

/// A pip requirements file: requirements.txt and its variants (requirements-dev.txt,
/// dev-requirements.txt, requirements.in), constraints.txt, or any .txt in a requirements/
/// folder.
fn is_requirements(path: &Path, name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some((stem, ext)) = lower.rsplit_once('.') else { return false };
    if ext != "txt" && ext != "in" {
        return false;
    }
    stem.contains("requirements")
        || stem.starts_with("constraints")
        || path.parent().and_then(|p| p.file_name()).is_some_and(|d| d.eq_ignore_ascii_case("requirements"))
}

/// The index of a highlight name in `NAMES`, as a `Span` holds it.
pub fn highlight_id(name: &str) -> Option<u16> {
    NAMES.iter().position(|n| *n == name).map(|i| i as u16)
}

/// The highlight name of a `Span`'s index.
pub fn name_of(highlight: u16) -> &'static str {
    NAMES.get(highlight as usize).copied().unwrap_or("")
}

/// The color of a highlight name, from the terminal's own palette so it follows its theme.
pub fn style(highlight: u16) -> Style {
    let name = name_of(highlight);
    let fg = |c| Style::default().fg(c);
    // A bundled theme's own syntax colors.
    if let Some(s) = &crate::theme::theme().syntax {
        return match name {
            "keyword" => fg(s.keyword),
            "function" | "function.builtin" | "function.method" => fg(s.function),
            "function.macro" => fg(s.macros),
            "type" | "type.builtin" | "constructor" => fg(s.types),
            "string" | "string.special" => fg(s.string),
            "escape" => fg(s.escape),
            "comment" => fg(s.comment).add_modifier(Modifier::ITALIC),
            "number" | "boolean" | "constant" | "constant.builtin" => fg(s.number),
            "property" => fg(s.property),
            "attribute" | "label" => fg(s.attribute),
            "tag" => fg(s.tag),
            "module" | "variable.builtin" => fg(s.module),
            "variable.parameter" => fg(s.parameter),
            // Markdown: headings and list markers stand out, code reads as a string, link
            // text like a name, and long URLs step back.
            "text.title" => fg(s.keyword).add_modifier(Modifier::BOLD),
            "punctuation.special" => fg(s.keyword),
            "text.strong" => Style::default().add_modifier(Modifier::BOLD),
            "text.emphasis" => Style::default().add_modifier(Modifier::ITALIC),
            "text.literal" => fg(s.string),
            "text.reference" => fg(s.function),
            "text.uri" => fg(s.comment).add_modifier(Modifier::UNDERLINED),
            _ => Style::default(),
        };
    }
    match name {
        "keyword" => fg(Color::Magenta),
        "function" | "function.builtin" | "function.method" => fg(Color::Blue),
        "function.macro" => fg(Color::LightMagenta),
        "type" | "type.builtin" | "constructor" => fg(Color::Yellow),
        "string" | "string.special" => fg(Color::Green),
        "escape" => fg(Color::LightCyan),
        "comment" => fg(Color::DarkGray).add_modifier(Modifier::ITALIC),
        "number" | "boolean" | "constant" | "constant.builtin" => fg(Color::Cyan),
        "property" => fg(Color::LightBlue),
        "attribute" | "label" => fg(Color::LightYellow),
        "tag" => fg(Color::LightRed),
        "module" | "variable.builtin" => fg(Color::LightRed),
        "variable.parameter" => fg(Color::LightCyan),
        "text.title" => fg(Color::Magenta).add_modifier(Modifier::BOLD),
        "punctuation.special" => fg(Color::Magenta),
        "text.strong" => Style::default().add_modifier(Modifier::BOLD),
        "text.emphasis" => Style::default().add_modifier(Modifier::ITALIC),
        "text.literal" => fg(Color::Green),
        "text.reference" => fg(Color::Blue),
        "text.uri" => fg(Color::DarkGray).add_modifier(Modifier::UNDERLINED),
        _ => Style::default(),
    }
}

/// A run of bytes with one highlight. Runs are sorted and never overlap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub highlight: u16,
}

static GRAMMARS: [OnceLock<Option<HighlightConfiguration>>; 16] = [const { OnceLock::new() }; 16];
static TAGS: [OnceLock<Option<Query>>; 16] = [const { OnceLock::new() }; 16];

/// go.mod colors: the grammar's own query colors only keywords, versions and comments, so
/// module paths, file paths and the newer `tool` and `godebug` directives are added here.
const GOMOD_HIGHLIGHTS: &str = r#"
["module" "go" "toolchain" "require" "exclude" "replace" "retract" "ignore" "godebug" "tool"] @keyword
["=>" "="] @operator
["(" ")"] @punctuation
(comment) @comment
[(version) (go_version) (toolchain_name)] @string
(file_path) @string.special
[(module_path) (tool)] @module
(escape_sequence) @escape
"#;
/// Markdown's inline grammar (emphasis, links, code spans), injected into each paragraph.
static MARKDOWN_INLINE: OnceLock<Option<HighlightConfiguration>> = OnceLock::new();

/// Definitions in Bend, for Go to Symbol: the grammar ships no tags query.
/// Markdown's injections: each paragraph's inline text through the inline grammar, and code
/// fences through their language. tree-sitter-md's own query leaves out include-children,
/// which tree-sitter-highlight needs to see the whole of an `inline` node.
const MARKDOWN_INJECTIONS: &str = r#"
(fenced_code_block
  (info_string (language) @injection.language)
  (code_fence_content) @injection.content)

((inline) @injection.content
  (#set! injection.language "markdown_inline")
  (#set! injection.include-children))
"#;

/// A Makefile's targets, for Go to Symbol.
const MAKE_TAGS: &str = r#"
(rule (targets (word) @name (#not-match? @name "^\\."))) @definition.function
"#;

const BEND_TAGS: &str = r#"
(fun_function_definition name: (_) @name) @definition.function
(imp_function_definition name: (_) @name) @definition.function
(hvm_definition name: (_) @name) @definition.function
(object_definition name: (_) @name) @definition.class
(imp_type_definition name: (_) @name) @definition.class
(fun_type_definition name: (_) @name) @definition.class
"#;

/// The tree-sitter grammar of a language.
pub(crate) fn grammar(language: Language) -> Option<tree_sitter::Language> {
    Some(match language {
        Language::Rust => tree_sitter_rust::LANGUAGE.into(),
        Language::Go => tree_sitter_go::LANGUAGE.into(),
        Language::Python => tree_sitter_python::LANGUAGE.into(),
        Language::JavaScript | Language::MongoDb => tree_sitter_javascript::LANGUAGE.into(),
        Language::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        Language::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
        Language::Json => tree_sitter_json::LANGUAGE.into(),
        Language::Shell => tree_sitter_bash::LANGUAGE.into(),
        Language::Bend => tree_sitter_bend::language(),
        Language::Toml => tree_sitter_toml_ng::LANGUAGE.into(),
        Language::Yaml => tree_sitter_yaml::LANGUAGE.into(),
        Language::Makefile => tree_sitter_make::LANGUAGE.into(),
        Language::Markdown => tree_sitter_md::LANGUAGE.into(),
        Language::GoMod => tree_sitter_gomod_orchard::LANGUAGE.into(),
        Language::Sql => tree_sitter_sequel::LANGUAGE.into(),
        Language::Requirements => tree_sitter_requirements::LANGUAGE.into(),
        // A tree for structural edits (src/structural.rs); Java's colors still come from its server.
        Language::Java => tree_sitter_java::LANGUAGE.into(),
        _ => return None,
    })
}

/// The grammar a Markdown injection names: `markdown_inline`, or a code fence's language
/// (```rust, ```sh, ```ts ...).
fn injected(name: &str) -> Option<&'static HighlightConfiguration> {
    let name = name.to_ascii_lowercase();
    if name == "markdown_inline" {
        return MARKDOWN_INLINE
            .get_or_init(|| {
                let mut config = HighlightConfiguration::new(
                    tree_sitter_md::INLINE_LANGUAGE.into(),
                    "markdown_inline",
                    tree_sitter_md::HIGHLIGHT_QUERY_INLINE,
                    "",
                    "",
                )
                .ok()?;
                config.configure(NAMES);
                Some(config)
            })
            .as_ref();
    }
    let language = match name.as_str() {
        "rust" => Language::Rust,
        "golang" => Language::Go,
        "python" => Language::Python,
        "javascript" | "node" => Language::JavaScript,
        "typescript" => Language::TypeScript,
        "bash" | "shell" | "console" => Language::Shell,
        "make" | "makefile" => Language::Makefile,
        "gomod" | "go.mod" => Language::GoMod,
        "sql" | "postgresql" | "postgres" | "pgsql" | "mysql" | "sqlite" => Language::Sql,
        "requirements" | "pip-requirements" => Language::Requirements,
        "gowork" | "go.work" => Language::GoWork,
        "markdown" => Language::Markdown,
        ext => Language::detect_builtin(Path::new(&format!("x.{ext}")))?,
    };
    config(language)
}

fn config(language: Language) -> Option<&'static HighlightConfiguration> {
    let slot = language.grammar()?;
    GRAMMARS[slot]
        .get_or_init(|| {
            let ts_query = format!(
                "{}\n{}",
                tree_sitter_typescript::HIGHLIGHTS_QUERY,
                tree_sitter_javascript::HIGHLIGHT_QUERY
            );
            let md_block = tree_sitter_md::HIGHLIGHT_QUERY_BLOCK.replacen("  (fenced_code_block)\n", "", 1);
            // `(comment) @comment @spell`: the last name wins, and @spell has no color. The
            // grammar's older names become the ones colored here.
            let sql_query = [(" @spell", ""), ("@float", "@number"), ("@conditional", "@keyword"), ("@storageclass", "@keyword"), ("@field", "@property"), ("@parameter", "@variable.parameter")]
                .iter()
                .fold(tree_sitter_sequel::HIGHLIGHTS_QUERY.to_string(), |q, (from, to)| q.replace(from, to));
            // Package names as types so they stand out; links as URIs.
            let req_query = [("(package) @variable\n", "(package) @type\n"), ("@markup.link.url", "@text.uri"), ("@markup.link", "@text.uri")]
                .iter()
                .fold(tree_sitter_requirements::HIGHLIGHTS_QUERY.to_string(), |q, (from, to)| q.replace(from, to));
            let query: &str = match language {
                Language::Rust => tree_sitter_rust::HIGHLIGHTS_QUERY,
                Language::Go => tree_sitter_go::HIGHLIGHTS_QUERY,
                Language::Python => tree_sitter_python::HIGHLIGHTS_QUERY,
                Language::JavaScript | Language::MongoDb => tree_sitter_javascript::HIGHLIGHT_QUERY,
                Language::TypeScript | Language::Tsx => &ts_query,
                Language::Json => tree_sitter_json::HIGHLIGHTS_QUERY,
                Language::Toml => tree_sitter_toml_ng::HIGHLIGHTS_QUERY,
                Language::Yaml => tree_sitter_yaml::HIGHLIGHTS_QUERY,
                Language::Shell => tree_sitter_bash::HIGHLIGHT_QUERY,
                Language::Bend => tree_sitter_bend::HIGHLIGHTS_QUERY,
                Language::Makefile => tree_sitter_make::HIGHLIGHTS_QUERY,
                Language::GoMod => GOMOD_HIGHLIGHTS,
                Language::Sql => &sql_query,
                Language::Requirements => &req_query,
                // Without the whole fence as literal: its `@none` reset on the content does not
                // apply here, so the fenced code would stay green under its own colors.
                Language::Markdown => &md_block,
                _ => return None,
            };
            // Markdown colors its paragraphs and code fences through other grammars.
            let injections = if language == Language::Markdown { MARKDOWN_INJECTIONS } else { "" };
            let mut config = HighlightConfiguration::new(grammar(language)?, language.name(), query, injections, "").ok()?;
            config.configure(NAMES);
            Some(config)
        })
        .as_ref()
}

/// The query that finds definitions (functions, types, ...), for Go to Symbol.
fn tags(language: Language) -> Option<&'static Query> {
    let slot = language.grammar()?;
    TAGS[slot]
        .get_or_init(|| {
            let ts_query = format!("{}\n{}", tree_sitter_typescript::TAGS_QUERY, tree_sitter_javascript::TAGS_QUERY);
            let query: &str = match language {
                Language::Rust => tree_sitter_rust::TAGS_QUERY,
                Language::Go => tree_sitter_go::TAGS_QUERY,
                Language::Python => tree_sitter_python::TAGS_QUERY,
                Language::JavaScript | Language::MongoDb => tree_sitter_javascript::TAGS_QUERY,
                Language::TypeScript | Language::Tsx => &ts_query,
                Language::Bend => BEND_TAGS,
                Language::Makefile => MAKE_TAGS,
                _ => return None,
            };
            Query::new(&grammar(language)?, query).ok()
        })
        .as_ref()
}

thread_local! {
    static PARSER: RefCell<Parser> = RefCell::new(Parser::new());
}

/// The syntax tree of `source`, or None when the language has no grammar.
pub fn parse(language: Language, source: &[u8]) -> Option<Tree> {
    if source.len() > MAX_HIGHLIGHT_BYTES {
        return None;
    }
    let grammar = grammar(language)?;
    PARSER.with_borrow_mut(|parser| {
        parser.set_language(&grammar).ok()?;
        parser.parse(source, None)
    })
}

/// A definition in a file, for Go to Symbol.
#[derive(Clone, Debug, PartialEq)]
pub struct Symbol {
    pub name: String,
    /// function, method, class, interface, module, ...
    pub kind: String,
    /// Byte offset of the name.
    pub byte: usize,
}

/// The definitions in a parsed file with the bytes each covers, for the outline when no
/// language server answers: name, kind, the definition's byte range, the name's first byte.
pub fn definitions(language: Language, tree: &Tree, source: &[u8]) -> Vec<(String, String, std::ops::Range<usize>, usize)> {
    // The Bend grammar reads Bend 1: Bend 2 definitions are found in the text.
    if language == Language::Bend && bend2() {
        return crate::bend2::definitions(source);
    }
    let Some(query) = tags(language) else { return Vec::new() };
    let names = query.capture_names();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, tree.root_node(), source);
    let mut out: Vec<(String, String, std::ops::Range<usize>, usize)> = Vec::new();
    while let Some(m) = matches.next() {
        let (mut name, mut def) = (None, None);
        for capture in m.captures() {
            let capture_name = names[capture.index as usize];
            if capture_name == "name" {
                name = Some(capture.node);
            } else if let Some(k) = capture_name.strip_prefix("definition.") {
                def = Some((k, capture.node));
            }
        }
        if let (Some(n), Some((kind, node))) = (name, def)
            && !out.iter().any(|d| d.3 == n.start_byte())
        {
            out.push((String::from_utf8_lossy(&source[n.byte_range()]).into_owned(), kind.to_string(), node.byte_range(), n.start_byte()));
        }
    }
    out
}

/// A definition found in the text: name, kind, the bytes it covers, the byte of its name.
pub type Definition = (String, String, std::ops::Range<usize>, usize);

/// The definitions of a language colored by a lexer instead of a grammar, which has no
/// tree: found in the text. None for other languages.
pub fn lexed_definitions(language: Language, source: &[u8]) -> Option<Vec<Definition>> {
    match language {
        Language::Robot => Some(crate::robot::definitions(source)),
        Language::Gherkin => Some(crate::gherkin::definitions(source)),
        _ => None,
    }
}

/// The definitions in a parsed file, in file order.
pub fn symbols(language: Language, tree: &Tree, source: &[u8]) -> Vec<Symbol> {
    if language == Language::Bend && bend2() {
        return crate::bend2::definitions(source).into_iter().map(|(name, kind, _, byte)| Symbol { name, kind, byte }).collect();
    }
    let Some(query) = tags(language) else { return Vec::new() };
    let names = query.capture_names();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, tree.root_node(), source);
    let mut out: Vec<Symbol> = Vec::new();
    while let Some(m) = matches.next() {
        let mut name = None;
        let mut kind = None;
        for capture in m.captures() {
            let capture_name = names[capture.index as usize];
            if capture_name == "name" {
                name = Some(capture.node);
            } else if let Some(k) = capture_name.strip_prefix("definition.") {
                kind = Some(k);
            }
        }
        if let (Some(node), Some(kind)) = (name, kind) {
            let text = String::from_utf8_lossy(&source[node.byte_range()]).into_owned();
            out.push(Symbol { name: text, kind: kind.to_string(), byte: node.start_byte() });
        }
    }
    out.sort_by_key(|s| s.byte);
    // A method also matches the plain function pattern; keep the first (more specific) one.
    out.dedup_by_key(|s| s.byte);
    out
}

/// A Makefile's runnable rules: (first line, last line, target), lines from 0. A rule's
/// first target names it; special (`.PHONY`), pattern (`%.o`) and computed (`$(X)`)
/// targets are left out, since `make <target>` can't run them by name.
pub fn make_rules(source: &str) -> Vec<(usize, usize, String)> {
    let Some(tree) = parse(Language::Makefile, source.as_bytes()) else { return Vec::new() };
    let root = tree.root_node();
    let mut out = Vec::new();
    let mut cursor = root.walk();
    for rule in root.named_children(&mut cursor).filter(|n| n.kind() == "rule") {
        let Some(targets) = rule.named_children(&mut rule.walk()).find(|n| n.kind() == "targets") else { continue };
        let Some(word) = targets.named_children(&mut targets.walk()).find(|n| n.kind() == "word") else { continue };
        let name = &source[word.byte_range()];
        if name.starts_with('.') || name.contains(['%', '$']) {
            continue;
        }
        let end = rule.end_position();
        let first = rule.start_position().row;
        let mut last = if end.column == 0 { end.row.saturating_sub(1) } else { end.row }.max(first);
        // The grammar counts blank lines after a recipe as part of the rule.
        while last > first && source.lines().nth(last).is_none_or(|l| l.trim().is_empty()) {
            last -= 1;
        }
        out.push((first, last, name.to_string()));
    }
    out
}

/// Whether the installed bend is version 2 or later, asked once.
pub fn bend2() -> bool {
    static BEND2: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *BEND2.get_or_init(|| crate::bendcheck::major().is_some_and(|v| v >= 2))
}

/// Files larger than this are shown without colors, to keep typing fast.
const MAX_HIGHLIGHT_BYTES: usize = 2 * 1024 * 1024;

thread_local! {
    static HIGHLIGHTER: RefCell<Highlighter> = RefCell::new(Highlighter::new());
}

/// The highlighted runs of `source`, or None when the language has no grammar.
pub fn highlight(language: Language, source: &[u8]) -> Option<Vec<Span>> {
    if source.len() > MAX_HIGHLIGHT_BYTES {
        return None;
    }
    if let Some(sep) = crate::csv::separator(language) {
        return Some(crate::csv::spans(source, sep));
    }
    if language == Language::GoWork {
        return Some(crate::gowork::spans(source));
    }
    if language == Language::Http {
        return Some(crate::http::spans(source));
    }
    if language == Language::Robot {
        return Some(crate::robot::spans(source));
    }
    if language == Language::Gherkin {
        return Some(crate::gherkin::spans(source));
    }
    // The Bend grammar reads Bend 1; with Bend 2 installed, files are colored as Bend 2.
    if language == Language::Bend && bend2() {
        return Some(crate::bend2::spans(source));
    }
    let config = config(language)?;
    HIGHLIGHTER.with_borrow_mut(|highlighter| {
        // A closure, not the fn itself: the fn's higher-ranked lifetime does not fit.
        #[allow(clippy::redundant_closure)]
        let events = highlighter.highlight(config, source, None, None, |name| injected(name)).ok()?;
        let mut spans: Vec<Span> = Vec::new();
        let mut stack: Vec<u16> = Vec::new();
        for event in events {
            match event.ok()? {
                HighlightEvent::HighlightStart(h) => stack.push(h.0 as u16),
                HighlightEvent::HighlightEnd => {
                    stack.pop();
                }
                HighlightEvent::Source { start, end } => {
                    let Some(&highlight) = stack.last() else { continue };
                    match spans.last_mut() {
                        Some(last) if last.end == start && last.highlight == highlight => last.end = end,
                        _ => spans.push(Span { start, end, highlight }),
                    }
                }
            }
        }
        Some(spans)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_grammar_loads() {
        for language in [
            Language::Rust,
            Language::Go,
            Language::Python,
            Language::JavaScript,
            Language::TypeScript,
            Language::Tsx,
            Language::Json,
            Language::Shell,
            Language::Bend,
            Language::Toml,
            Language::Yaml,
            Language::Makefile,
            Language::Markdown,
            Language::GoMod,
            Language::Sql,
            Language::Requirements,
        ] {
            assert!(config(language).is_some(), "{} grammar failed to load", language.name());
        }
    }

    #[test]
    fn go_mod_colors_paths_versions_and_directives() {
        let src = "module example.com/tasks\n\ngo 1.24.0\n\nrequire (\n\tgithub.com/a/b v1.2.3 // indirect\n)\n\ntool golang.org/x/tools/cmd/stringer\n\nreplace example.com/x v1.0.0 => ../x\n";
        let spans = highlight(Language::GoMod, src.as_bytes()).unwrap();
        let colored: Vec<(&str, &str)> = spans.iter().map(|s| (&src[s.start..s.end], NAMES[s.highlight as usize])).collect();
        for want in [
            ("module", "keyword"),
            ("example.com/tasks", "module"),
            ("1.24.0", "string"),
            ("github.com/a/b", "module"),
            ("v1.2.3", "string"),
            ("// indirect", "comment"),
            ("tool", "keyword"),
            ("golang.org/x/tools/cmd/stringer", "module"),
            ("=>", "operator"),
            ("../x", "string.special"),
        ] {
            assert!(colored.contains(&want), "{want:?} not in {colored:?}");
        }
        assert_eq!(Language::detect(Path::new("/p/go.mod")), Some(Language::GoMod));
        assert_eq!(Language::detect(Path::new("/p/go.work")), Some(Language::GoWork));
    }

    #[test]
    fn requirements_txt_colors_packages_versions_options_and_comments() {
        let src = "# web\n-r base.txt\nrequests[socks]>=2.31,<3\nDjango==5.0.1 ; python_version >= \"3.10\"\ngit+https://github.com/x/y.git\n";
        let spans = highlight(Language::Requirements, src.as_bytes()).unwrap();
        let colored: Vec<(&str, &str)> = spans.iter().map(|s| (&src[s.start..s.end], NAMES[s.highlight as usize])).collect();
        for want in [("# web", "comment"), ("-r", "function"), ("requests", "type"), ("socks", "variable.parameter"), (">=", "operator"), ("2.31", "number"), ("Django", "type"), ("==", "operator"), ("5.0.1", "number"), ("python_version", "attribute"), ("\"3.10\"", "string")] {
            assert!(colored.contains(&want), "{want:?} not in {colored:?}");
        }
        for name in ["requirements.txt", "requirements-dev.txt", "dev-requirements.txt", "requirements.in", "constraints.txt", "requirements/prod.txt"] {
            assert_eq!(Language::detect(Path::new(&format!("/p/{name}"))), Some(Language::Requirements), "{name}");
        }
        assert_eq!(Language::detect(Path::new("/p/notes.txt")), None);
    }

    #[test]
    fn sql_colors_keywords_strings_numbers_and_comments() {
        let src = "-- paid orders\nSELECT o.id, count(*) AS n, CASE WHEN o.total > 5.50 THEN 1 END FROM orders o\nWHERE o.status = 'paid' AND o.total > 100\nGROUP BY o.id;\n";
        let spans = highlight(Language::Sql, src.as_bytes()).unwrap();
        let colored: Vec<(&str, &str)> = spans.iter().map(|s| (&src[s.start..s.end], NAMES[s.highlight as usize])).collect();
        for want in [("-- paid orders", "comment"), ("SELECT", "keyword"), ("FROM", "keyword"), ("WHERE", "keyword"), ("'paid'", "string"), ("100", "number"), ("5.50", "number"), ("CASE", "keyword"), ("WHEN", "keyword")] {
            assert!(colored.contains(&want), "{want:?} not in {colored:?}");
        }
        // A ```sql fence in Markdown is colored too.
        assert!(injected("sql").is_some() && injected("postgresql").is_some());
    }

    #[test]
    fn config_files_highlight() {
        for (language, src) in [
            (Language::Toml, "[package]\nname = \"x\" # c\nn = 1\n"),
            (Language::Yaml, "key: value # c\nlist:\n  - 1\n"),
            (Language::Json, "{\"a\": [1, true]}\n"),
            (Language::Makefile, "CC := cc # c\nall: main.o\n\t$(CC) -o app $^\n"),
            (Language::GoWork, "go 1.24.0\nuse ./api // c\n"),
        ] {
            let spans = highlight(language, src.as_bytes()).unwrap_or_default();
            assert!(spans.len() >= 3, "{} has {} colored runs", language.name(), spans.len());
        }
    }

    #[test]
    fn markdown_colors_inline_text_and_code_fences() {
        let src = "# Title\n\n- **bold** and *it* with `code` and [CPL-1](https://x.dev/1)\n\n```rust\nfn main() {}\n```\n";
        let spans = highlight(Language::Markdown, src.as_bytes()).unwrap();
        let named = |text: &str| -> Vec<&str> {
            let at = src.find(text).unwrap();
            spans.iter().filter(|s| s.start <= at && at < s.end).map(|s| NAMES[s.highlight as usize]).collect()
        };
        assert_eq!(named("Title"), ["text.title"]);
        assert_eq!(named("bold"), ["text.strong"]);
        assert_eq!(named("it*"), ["text.emphasis"]);
        assert_eq!(named("code`"), ["text.literal"]);
        assert_eq!(named("CPL-1"), ["text.reference"]);
        assert_eq!(named("https"), ["text.uri"]);
        assert_eq!(named("fn main"), ["keyword"]);
        assert_eq!(named("main()"), Vec::<&str>::new());
    }

    #[test]
    fn makefile_targets_are_symbols() {
        let src = b"CC := cc\n.PHONY: all test\nall: app\n\ncheck test: all\n\t./run\n%.o: %.c\n\t$(CC) -c $<\n";
        let tree = parse(Language::Makefile, src).unwrap();
        let found: Vec<String> = symbols(Language::Makefile, &tree, src).into_iter().map(|s| s.name).collect();
        // Special targets (.PHONY, .SUFFIXES) are not things to run or go to.
        assert_eq!(found, ["all", "check", "test", "%.o"]);
    }

    #[test]
    fn makefile_rules_cover_their_recipes() {
        let src = "CC := cc\n.PHONY: all\nall: app\n\t@echo hi\n\t@echo there\n\n%.o: %.c\n\t$(CC) -c $<\ntest:\n\t./run\n";
        assert_eq!(make_rules(src), [(2, 4, "all".to_string()), (8, 9, "test".to_string())]);
    }

    #[test]
    fn rust_symbols_in_order_with_methods() {
        let src = b"struct A;\nimpl A {\n    fn go(&self) {}\n}\nfn main() {}\n";
        let tree = parse(Language::Rust, src).unwrap();
        let found: Vec<(String, String)> =
            symbols(Language::Rust, &tree, src).into_iter().map(|s| (s.name, s.kind)).collect();
        assert_eq!(
            found,
            [("A".into(), "class".into()), ("go".into(), "method".into()), ("main".into(), "function".into())]
        );
    }

    #[test]
    fn every_tags_query_loads() {
        for language in
            [Language::Rust, Language::Go, Language::Python, Language::JavaScript, Language::TypeScript, Language::Tsx, Language::Bend]
        {
            assert!(tags(language).is_some(), "{} tags failed to load", language.name());
        }
    }

    #[test]
    fn bend_highlights_and_symbols() {
        let source = b"type Tree:\n  Node { left, right }\n  Leaf { value }\n\ndef sum(tree):\n  return 0\n\ndef main():\n  return sum(Tree/Leaf(1))\n";
        assert!(highlight(Language::Bend, source).is_some_and(|s| !s.is_empty()));
        let tree = parse(Language::Bend, source).unwrap();
        let names: Vec<String> = symbols(Language::Bend, &tree, source).into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["Tree", "sum", "main"]);
    }

    #[test]
    fn rust_keyword_is_highlighted() {
        let spans = highlight(Language::Rust, b"fn main() {}").unwrap();
        let first = spans[0];
        assert_eq!((first.start, first.end), (0, 2));
        assert_eq!(NAMES[first.highlight as usize], "keyword");
    }
}
