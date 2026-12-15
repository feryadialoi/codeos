//! Structural edits on the syntax tree, for Go, Java and Rust: put a list's items on one line
//! or on separate lines, move an item left or right, move a statement up or down with its doc
//! comments and attributes, surround lines with `if`, `for` and the like, and remove them.
//!
//! The edits are pure functions of the text, its tree and a byte offset, so they are tested
//! with plain strings; `impl App` at the end applies them and lists them in Refactor / Quick
//! Fix (`Space a`).

use tree_sitter::{Node, Tree};

use crate::app::App;
use crate::keymap::Action;
use crate::palette::{Item, Mode, Palette, Target};
use crate::snippet::Expansion;
use crate::syntax::Language;

/// An edit in bytes of the text it was made from: `start..end` becomes `text`, and the
/// cursor goes to `cursor` in the new text.
#[derive(Debug, PartialEq)]
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub cursor: usize,
}

/// The structural edits, each also an Action of the same name.
pub const ACTIONS: [Action; 7] = [
    Action::JoinArguments,
    Action::SplitArguments,
    Action::MoveArgumentLeft,
    Action::MoveArgumentRight,
    Action::MoveStatementUp,
    Action::MoveStatementDown,
    Action::RemoveSurrounding,
];

/// What is said for a language with no structural edits.
pub const NO_LANGUAGE: &str = "No structural edits for this language";

/// The name each structural edit goes by on the command line (`codeos edit structural`).
pub const CLI_NAMES: [(&str, Action); 7] = [
    ("split-args", Action::SplitArguments),
    ("join-args", Action::JoinArguments),
    ("arg-left", Action::MoveArgumentLeft),
    ("arg-right", Action::MoveArgumentRight),
    ("statement-up", Action::MoveStatementUp),
    ("statement-down", Action::MoveStatementDown),
    ("remove-surrounding", Action::RemoveSurrounding),
];

/// The structural edits that apply at byte `at`, in the order Refactor / Quick Fix lists them.
pub fn available(language: Language, tree: &Tree, src: &str, at: usize, unit: &str) -> Vec<Action> {
    ACTIONS.iter().copied().filter(|&a| edit(a, language, tree, src, at, unit).is_ok()).collect()
}

/// The edit `action` makes at byte `at`, or why there is none.
pub fn edit(action: Action, language: Language, tree: &Tree, src: &str, at: usize, unit: &str) -> Result<Edit, &'static str> {
    let rules = Rules::of(language).ok_or(NO_LANGUAGE)?;
    let root = tree.root_node();
    match action {
        Action::JoinArguments => {
            let list = find_list(&rules, root, src, at).ok_or("No list of arguments at the cursor")?;
            join(&list, src, at, unit).ok_or("The arguments are on one line already")
        }
        Action::SplitArguments => {
            let list = find_list(&rules, root, src, at).ok_or("No list of arguments at the cursor")?;
            split(&rules, &list, src, at, unit).ok_or("The arguments are on separate lines already")
        }
        Action::MoveArgumentLeft | Action::MoveArgumentRight => {
            move_item(&rules, root, src, at, action == Action::MoveArgumentRight).ok_or("No argument on that side to swap with")
        }
        Action::MoveStatementUp | Action::MoveStatementDown => {
            move_statement(&rules, root, src, at, action == Action::MoveStatementDown).ok_or("No statement on that side to swap with")
        }
        Action::RemoveSurrounding => remove_surrounding(&rules, root, src, at, unit).ok_or("Nothing to remove around the cursor"),
        _ => Err("Not a structural edit"),
    }
}

// ---- per language --------------------------------------------------------------------------

struct Rules {
    language: Language,
    /// Lists whose items are comma separated.
    lists: &'static [&'static str],
    /// Nodes whose children are statements or declarations that move up and down.
    blocks: &'static [&'static str],
    /// Comments and attributes that belong to the declaration under them.
    attached: &'static [&'static str],
    comments: &'static [&'static str],
    /// Surround With templates: label, the line before the selected lines, the line after.
    /// `{I}` is the lines' indent, `{U}` one indent unit.
    surround: &'static [(&'static str, &'static str, &'static str)],
}

impl Rules {
    fn of(language: Language) -> Option<Rules> {
        Some(match language {
            Language::Rust => Rules {
                language,
                lists: &[
                    "arguments",
                    "parameters",
                    "type_arguments",
                    "type_parameters",
                    "array_expression",
                    "tuple_expression",
                    "field_initializer_list",
                    "use_list",
                ],
                blocks: &["source_file", "block", "declaration_list", "field_declaration_list", "enum_variant_list", "match_block"],
                attached: &["line_comment", "block_comment", "attribute_item"],
                comments: &["line_comment", "block_comment"],
                surround: &[
                    ("if", "if ${1:condition} {", "}"),
                    ("if let", "if let ${1:Some(value)} = ${2:option} {", "}"),
                    ("for", "for ${1:item} in ${2:items} {", "}"),
                    ("while", "while ${1:condition} {", "}"),
                    ("loop", "loop {", "}"),
                    ("{ } block", "{", "}"),
                ],
            },
            Language::Go => Rules {
                language,
                lists: &["argument_list", "parameter_list", "literal_value", "import_spec_list"],
                blocks: &["source_file", "statement_list", "field_declaration_list", "interface_type"],
                attached: &["comment"],
                comments: &["comment"],
                surround: &[
                    ("if", "if ${1:condition} {", "}"),
                    ("if err != nil", "if err != nil {", "}"),
                    ("for", "for ${1:condition} {", "}"),
                    ("for range", "for ${1:_}, ${2:item} := range ${3:items} {", "}"),
                    ("{ } block", "{", "}"),
                ],
            },
            Language::Java => Rules {
                language,
                lists: &["argument_list", "formal_parameters", "array_initializer"],
                blocks: &["program", "class_body", "interface_body", "enum_body_declarations", "block"],
                attached: &["line_comment", "block_comment"],
                comments: &["line_comment", "block_comment"],
                surround: &[
                    ("if", "if (${1:condition}) {", "}"),
                    ("for", "for (${1:var item} : ${2:items}) {", "}"),
                    ("while", "while (${1:condition}) {", "}"),
                    ("try / catch", "try {", "} catch (${1:Exception} e) {\n{I}{U}$0\n{I}}"),
                    ("{ } block", "{", "}"),
                ],
            },
            _ => return None,
        })
    }

    fn is_comment(&self, n: &Node) -> bool {
        self.comments.contains(&n.kind())
    }

    /// Whether a list split over lines ends with a comma after its last item.
    fn trailing_comma(&self, list: &str, last: &str) -> bool {
        match self.language {
            Language::Go => list != "import_spec_list",
            // `..base` and `...` must stay last with no comma after them, and a macro decides
            // its own syntax, so its tokens get none either.
            Language::Rust => list != "token_tree" && !matches!(last, "base_field_initializer" | "variadic_parameter"),
            _ => list == "array_initializer",
        }
    }
}

/// Whether structural edits exist for a language.
pub fn supported(language: Language) -> bool {
    Rules::of(language).is_some()
}

/// Surround With's templates for a language.
pub fn surround_templates(language: Language) -> Vec<&'static str> {
    Rules::of(language).map(|r| r.surround.iter().map(|t| t.0).collect()).unwrap_or_default()
}

// ---- lists ---------------------------------------------------------------------------------

/// A comma-separated list: its brackets and items, byte ranges.
pub(crate) struct List<'t> {
    pub(crate) node: Node<'t>,
    pub(crate) open: std::ops::Range<usize>,
    pub(crate) close: std::ops::Range<usize>,
    pub(crate) items: Vec<Part<'t>>,
    pub(crate) has_comment: bool,
}

/// One item of a list: its bytes and its node's kind ("tokens" for a run of a macro's tokens).
#[derive(Clone)]
pub(crate) struct Part<'t> {
    pub(crate) range: std::ops::Range<usize>,
    pub(crate) kind: &'t str,
}

impl Part<'_> {
    fn holds(&self, at: usize) -> bool {
        self.range.start <= at && at <= self.range.end
    }
}

impl List<'_> {
    /// The text between the brackets and items: before the first item, between each two, after
    /// the last.
    fn gaps<'s>(&self, src: &'s str) -> Vec<&'s str> {
        let mut at = self.open.end;
        let mut gaps = Vec::new();
        for item in &self.items {
            gaps.push(&src[at..item.range.start]);
            at = item.range.end;
        }
        gaps.push(&src[at..self.close.start]);
        gaps
    }

    pub(crate) fn multiline(&self, src: &str) -> bool {
        self.gaps(src).iter().any(|g| g.contains('\n'))
    }
}

/// The comma-separated list that `node` is (arguments, parameters, a Rust macro's token tree),
/// for the languages Change Signature reads: the structural edits' languages plus TypeScript,
/// JavaScript and Python.
pub(crate) fn list_in(language: Language, node: Node) -> Option<List> {
    let lists_only = |lists: &'static [&'static str]| Rules { language, lists, blocks: &[], attached: &[], comments: &["comment"], surround: &[] };
    let rules = match language {
        Language::TypeScript | Language::Tsx | Language::JavaScript => lists_only(&["arguments", "formal_parameters"]),
        Language::Python => lists_only(&["argument_list", "parameters"]),
        _ => Rules::of(language)?,
    };
    list_of(&rules, node)
}

fn list_of<'t>(rules: &Rules, node: Node<'t>) -> Option<List<'t>> {
    // Inside a Rust macro (`println!(..)`, `vec![..]`) the parser sees only tokens; their
    // runs between top-level commas are the items.
    let tokens = rules.language == Language::Rust && node.kind() == "token_tree";
    if !(tokens || rules.lists.contains(&node.kind())) || node.child_count() < 2 {
        return None;
    }
    let mut cursor = node.walk();
    let children: Vec<Node> = node.children(&mut cursor).collect();
    let (first, last) = (children.first()?, children.last()?);
    if first.is_named() || last.is_named() {
        return None;
    }
    // `[x; 3]` repeats x; it is not a list of two items.
    if children.iter().any(|c| c.kind() == ";") && node.kind() != "import_spec_list" {
        return None;
    }
    let inner = &children[1..children.len() - 1];
    let items = if tokens {
        let mut items: Vec<Part> = Vec::new();
        let mut run: Option<std::ops::Range<usize>> = None;
        for c in inner.iter().filter(|c| !rules.is_comment(c)) {
            if c.kind() == "," {
                items.extend(run.take().map(|range| Part { range, kind: "tokens" }));
            } else {
                run = Some(run.map_or(c.byte_range(), |r| r.start..c.end_byte()));
            }
        }
        items.extend(run.map(|range| Part { range, kind: "tokens" }));
        items
    } else {
        inner.iter().filter(|c| c.is_named() && !rules.is_comment(c)).map(|c| Part { range: c.byte_range(), kind: c.kind() }).collect()
    };
    Some(List { node, open: first.byte_range(), close: last.byte_range(), items, has_comment: children.iter().any(|c| rules.is_comment(c)) })
}

/// The smallest node at byte `at`. A cursor on a space or line break right after code (the
/// end of a line, or Insert mode after typing) belongs to the code before it.
fn node_at<'t>(root: Node<'t>, src: &str, at: usize) -> Option<Node<'t>> {
    let at = at.min(src.len());
    let on_space = src[at..].chars().next().is_none_or(char::is_whitespace);
    let after_code = src[..at].chars().next_back().is_some_and(|c| !c.is_whitespace());
    let probe = if on_space && after_code { at - src[..at].chars().next_back().map_or(0, char::len_utf8) } else { at };
    root.descendant_for_byte_range(probe, probe)
}

/// The innermost list whose brackets hold byte `at`.
fn find_list<'t>(rules: &Rules, root: Node<'t>, src: &str, at: usize) -> Option<List<'t>> {
    let at = at.min(src.len());
    let mut node = node_at(root, src, at)?;
    loop {
        if let Some(list) = list_of(rules, node)
            && list.open.start <= at
            && at <= list.close.end
        {
            return Some(list);
        }
        node = node.parent()?;
    }
}

/// The leading spaces and tabs of the line holding byte `at`.
pub(crate) fn indent_at(src: &str, at: usize) -> &str {
    let start = src[..at].rfind('\n').map_or(0, |i| i + 1);
    let line = &src[start..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// `text` with every line after the first moved one unit right (`deeper`) or left.
fn shift(text: &str, unit: &str, deeper: bool) -> String {
    let mut out = String::new();
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
            if deeper && !line.trim().is_empty() {
                out.push_str(unit);
                out.push_str(line);
            } else {
                out.push_str(line.strip_prefix(unit).unwrap_or(line));
            }
        } else {
            out.push_str(line);
        }
    }
    out
}

/// Where byte `at` lands after a list is rebuilt: in the same item, else at the list's start.
fn place_in(list: &List, at: usize, starts: &[usize], base: usize) -> usize {
    list.items
        .iter()
        .zip(starts)
        .find(|(n, _)| n.holds(at))
        .map_or(base, |(n, s)| base + s + (at - n.range.start).min(n.range.len()))
}

fn join(list: &List, src: &str, at: usize, unit: &str) -> Option<Edit> {
    if list.items.is_empty() || list.has_comment || !list.multiline(src) || list.node.kind() == "import_spec_list" {
        return None;
    }
    let pad = if list.node.kind() == "field_initializer_list" { " " } else { "" };
    let mut text = format!("{}{pad}", &src[list.open.clone()]);
    let mut starts = Vec::new();
    for (i, item) in list.items.iter().enumerate() {
        if i > 0 {
            text.push_str(", ");
        }
        starts.push(text.len());
        text.push_str(&shift(&src[item.range.clone()], unit, false));
    }
    // `(a,)` is a one-item tuple; without the comma it is just `a`.
    if list.items.len() == 1 && list.node.kind() == "tuple_expression" {
        text.push(',');
    }
    text.push_str(pad);
    text.push_str(&src[list.close.clone()]);
    let start = list.open.start;
    Some(Edit { start, end: list.close.end, cursor: place_in(list, at, &starts, start), text })
}

fn split(rules: &Rules, list: &List, src: &str, at: usize, unit: &str) -> Option<Edit> {
    if list.items.len() < 2 || list.has_comment || list.multiline(src) {
        return None;
    }
    let base = indent_at(src, list.open.start);
    let inner = format!("{base}{unit}");
    let kind = list.node.kind();
    let commas = kind != "import_spec_list";
    let last = list.items.last()?.kind;
    let mut text = format!("{}\n", &src[list.open.clone()]);
    let mut starts = Vec::new();
    for (i, item) in list.items.iter().enumerate() {
        text.push_str(&inner);
        starts.push(text.len());
        text.push_str(&shift(&src[item.range.clone()], unit, true));
        if commas && (i + 1 < list.items.len() || rules.trailing_comma(kind, last)) {
            text.push(',');
        }
        text.push('\n');
    }
    text.push_str(base);
    text.push_str(&src[list.close.clone()]);
    let start = list.open.start;
    Some(Edit { start, end: list.close.end, cursor: place_in(list, at, &starts, start), text })
}

/// Swaps the list item at `at` with its neighbor.
fn move_item(rules: &Rules, root: Node, src: &str, at: usize, right: bool) -> Option<Edit> {
    let at = at.min(src.len());
    let mut node = node_at(root, src, at)?;
    loop {
        if let Some(list) = list_of(rules, node)
            && let Some(i) = list.items.iter().position(|n| n.holds(at))
        {
            let j = if right { i + 1 } else { i.checked_sub(1)? };
            let (a, b) = (list.items[i.min(j)].range.clone(), list.items.get(i.max(j))?.range.clone());
            return Some(swap(src, a, b, at, i < j));
        }
        node = node.parent()?;
    }
}

/// Swaps the text of `a` and `b` (`a` first). The cursor was in `a` when `in_first`, and
/// stays in the same text where it lands.
fn swap(src: &str, a: std::ops::Range<usize>, b: std::ops::Range<usize>, at: usize, in_first: bool) -> Edit {
    let (ta, between, tb) = (&src[a.clone()], &src[a.end..b.start], &src[b.clone()]);
    let text = format!("{tb}{between}{ta}");
    let cursor = if in_first { a.start + tb.len() + between.len() + (at - a.start) } else { a.start + (at.max(b.start) - b.start) };
    Edit { start: a.start, end: b.end, text, cursor }
}

// ---- statements ----------------------------------------------------------------------------

/// The statement or declaration at `at`: the node whose parent is a block, and the start of
/// the doc comments and attributes right above it.
fn statement_at<'t>(rules: &Rules, root: Node<'t>, src: &str, at: usize) -> Option<(Node<'t>, usize)> {
    let mut node = node_at(root, src, at)?;
    loop {
        let parent = node.parent()?;
        if rules.blocks.contains(&parent.kind()) && node.is_named() && !rules.attached.contains(&node.kind()) {
            return Some((node, with_attached(rules, node, src)));
        }
        node = parent;
    }
}

/// The first byte of `node` with the comments and attributes on the lines right above it
/// (no blank line between, each on its own line).
fn with_attached(rules: &Rules, node: Node, src: &str) -> usize {
    let mut start = node.start_byte();
    let mut prev = node.prev_named_sibling();
    while let Some(p) = prev {
        let between = &src[p.end_byte()..start];
        let own_line = indent_at(src, p.start_byte()).len() == p.start_byte() - src[..p.start_byte()].rfind('\n').map_or(0, |i| i + 1);
        if !rules.attached.contains(&p.kind()) || between.matches('\n').count() > 1 || !own_line {
            break;
        }
        // A line comment's node may end with its line break.
        if !between.contains('\n') && !src[p.byte_range()].ends_with('\n') {
            break;
        }
        start = p.start_byte();
        prev = p.prev_named_sibling();
    }
    start
}

/// The next (or previous) statement in the same block, skipping comments.
fn neighbor<'t>(rules: &Rules, node: Node<'t>, down: bool) -> Option<Node<'t>> {
    let mut n = node;
    loop {
        n = if down { n.next_named_sibling()? } else { n.prev_named_sibling()? };
        if !rules.attached.contains(&n.kind()) {
            return Some(n);
        }
    }
}

fn move_statement(rules: &Rules, root: Node, src: &str, at: usize, down: bool) -> Option<Edit> {
    let (here, here_start) = statement_at(rules, root, src, at)?;
    let other = neighbor(rules, here, down)?;
    let other_start = with_attached(rules, other, src);
    let (a, b) = if down {
        (here_start..here.end_byte(), other_start..other.end_byte())
    } else {
        (other_start..other.end_byte(), here_start..here.end_byte())
    };
    // The last match arm may have no comma; once another arm follows it, it needs one.
    let b_text = &src[b.clone()];
    if rules.language == Language::Rust && here.kind() == "match_arm" && !b_text.ends_with([',', '}']) {
        let (ta, between) = (&src[a.clone()], &src[a.end..b.start]);
        let text = format!("{b_text},{between}{ta}");
        let cursor = if down { a.start + b_text.len() + 1 + between.len() + (at - a.start) } else { a.start + (at - b.start) };
        return Some(Edit { start: a.start, end: b.end, text, cursor });
    }
    Some(swap(src, a, b, at, down))
}

// ---- surround ------------------------------------------------------------------------------

/// What Remove Surrounding takes away at `at`: the wrapper statement and the block whose
/// lines stay.
fn wrapper_at<'t>(rules: &Rules, root: Node<'t>, src: &str, at: usize) -> Option<(Node<'t>, Node<'t>)> {
    let mut node = node_at(root, src, at)?;
    loop {
        let parent = node.parent();
        let parent_kind = parent.map(|p| p.kind()).unwrap_or("");
        let body = match (rules.language, node.kind()) {
            (Language::Rust, "if_expression") if node.child_by_field_name("alternative").is_none() => node.child_by_field_name("consequence"),
            (Language::Rust, "for_expression" | "while_expression" | "loop_expression") => node.child_by_field_name("body"),
            (Language::Rust, "unsafe_block") => node.named_child(0),
            (Language::Rust, "block") if parent_kind == "expression_statement" => Some(node),
            (Language::Go, "if_statement") if node.child_by_field_name("alternative").is_none() && node.child_by_field_name("initializer").is_none() => {
                node.child_by_field_name("consequence")
            }
            (Language::Go, "for_statement") => node.child_by_field_name("body"),
            (Language::Go, "block") if parent_kind == "statement_list" => Some(node),
            (Language::Java, "if_statement") if node.child_by_field_name("alternative").is_none() => node.child_by_field_name("consequence"),
            (Language::Java, "for_statement" | "enhanced_for_statement" | "while_statement") => node.child_by_field_name("body"),
            (Language::Java, "block") if parent_kind == "block" => Some(node),
            (Language::Java, "try_statement") if empty_handlers(rules, node) => node.child_by_field_name("body"),
            _ => None,
        };
        if let Some(body) = body.filter(|b| b.kind() == "block" && b.start_byte() < at && at < b.end_byte()) {
            // A Rust expression stands in a statement; that statement goes.
            let whole = match parent {
                Some(p) if rules.language == Language::Rust && p.kind() == "expression_statement" => p,
                _ if rules.language == Language::Rust && node.kind() != "block" => return None,
                _ => node,
            };
            return Some((whole, body));
        }
        node = parent?;
    }
}

/// Whether every catch and finally of a Java try is empty, so dropping them loses nothing.
fn empty_handlers(rules: &Rules, try_node: Node) -> bool {
    let mut cursor = try_node.walk();
    try_node.named_children(&mut cursor).filter(|c| matches!(c.kind(), "catch_clause" | "finally_clause")).all(|c| {
        let mut w = c.walk();
        c.named_children(&mut w)
            .filter(|b| b.kind() == "block")
            .all(|b| {
                let mut w2 = b.walk();
                b.named_children(&mut w2).all(|s| rules.is_comment(&s))
            })
    })
}

fn remove_surrounding(rules: &Rules, root: Node, src: &str, at: usize, unit: &str) -> Option<Edit> {
    let at = at.min(src.len());
    let (whole, body) = wrapper_at(rules, root, src, at)?;
    // Between the block's braces.
    let (open, close) = (body.start_byte() + 1, body.end_byte() - 1);
    let inner = &src[open..close];
    if inner.trim().is_empty() {
        return None;
    }
    if !inner.contains('\n') {
        let kept = inner.trim();
        let offset = at.saturating_sub(open + (inner.len() - inner.trim_start().len())).min(kept.len());
        return Some(Edit { start: whole.start_byte(), end: whole.end_byte(), text: kept.into(), cursor: whole.start_byte() + offset });
    }
    let mut lines: Vec<&str> = inner.split('\n').collect();
    let first_line_rest = lines.first().is_some_and(|l| l.trim().is_empty());
    if first_line_rest {
        lines.remove(0);
    }
    if lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    // The line of the cursor among the kept ones, and its column.
    let cursor_line = src[open..at].matches('\n').count().saturating_sub(usize::from(first_line_rest));
    let cursor_col = at - src[..at].rfind('\n').map_or(0, |i| i + 1);
    let kept: Vec<String> = lines.iter().map(|l| l.strip_prefix(unit).unwrap_or(l).to_string()).collect();
    let base = indent_at(src, whole.start_byte());
    let mut text = String::new();
    let mut cursor = whole.start_byte();
    for (i, line) in kept.iter().enumerate() {
        let line = if i == 0 { line.strip_prefix(base).unwrap_or(line.trim_start()) } else { line.as_str() };
        if i > 0 {
            text.push('\n');
        }
        if i == cursor_line.min(kept.len() - 1) {
            let lead = if i == 0 { base.len() } else { 0 };
            cursor = whole.start_byte() + text.len() + cursor_col.saturating_sub(unit.len() + lead).min(line.len());
        }
        text.push_str(line);
    }
    Some(Edit { start: whole.start_byte(), end: whole.end_byte(), text, cursor })
}

/// Surround With template `which` around the lines `a..b` touch: the byte range of those
/// lines and the snippet that replaces them.
pub fn surround(language: Language, src: &str, a: usize, b: usize, unit: &str, which: usize) -> Option<(usize, usize, Expansion)> {
    let rules = Rules::of(language)?;
    let &(_, head, tail) = rules.surround.get(which)?;
    let start = src[..a].rfind('\n').map_or(0, |i| i + 1);
    // A selection ending at a line's start does not take that line.
    let last = if b > a && src[..b].ends_with('\n') { b - 1 } else { b };
    let end = src[last..].find('\n').map_or(src.len(), |i| last + i);
    let base = indent_at(src, start);
    let fill = |t: &str| t.replace("{I}", base).replace("{U}", unit);
    let mut body = String::new();
    for (i, line) in src[start..end].split('\n').enumerate() {
        if i > 0 {
            body.push('\n');
        }
        if !line.trim().is_empty() {
            body.push_str(unit);
        }
        body.push_str(line);
    }
    let none = |_: &str| None;
    let head = crate::snippet::parse(&fill(head), &none);
    let tail = crate::snippet::parse(&fill(tail), &none);
    let lead = format!("{base}{}\n{body}\n{base}", head.text);
    let mut stops = Vec::new();
    let base_chars = base.chars().count();
    stops.extend(head.stops.iter().map(|&(n, s, e)| (n, s + base_chars, e + base_chars)));
    let tail_at = lead.chars().count();
    stops.extend(tail.stops.iter().map(|&(n, s, e)| (n, s + tail_at, e + tail_at)));
    Some((start, end, Expansion { text: format!("{lead}{}", tail.text), stops }))
}

// ---- in the editor -------------------------------------------------------------------------

impl App {
    /// The selection Surround With goes around: the editor's, else the one kept when vim
    /// left Visual mode for Space a, while the text is unchanged since.
    fn surround_selection(&self) -> Option<(usize, usize)> {
        let e = self.current()?;
        e.selection().or_else(|| self.surround_range.filter(|r| r.2 == e.file.revision()).map(|r| (r.0, r.1)))
    }

    /// The structural edits that apply at the cursor, for Refactor / Quick Fix.
    pub fn structural_items(&mut self) -> Vec<Item> {
        let selected = self.surround_selection().is_some();
        let Some(e) = self.current() else { return Vec::new() };
        let Some(language) = e.file.language else { return Vec::new() };
        let unit = e.file.indent.unit();
        let at = e.file.text.char_to_byte(e.cursor);
        let src = e.file.text.to_string();
        let Some(e) = self.editor() else { return Vec::new() };
        let Some(tree) = e.file.tree().cloned() else { return Vec::new() };
        let mut items: Vec<Item> = available(language, &tree, &src, at, &unit)
            .into_iter()
            .map(|a| Item { label: label(a).into(), detail: "Edit".into(), target: Target::Action(a) })
            .collect();
        if selected && !surround_templates(language).is_empty() {
            items.push(Item { label: "Surround With...".into(), detail: "Edit".into(), target: Target::Action(Action::SurroundWith) });
        }
        items
    }

    /// Runs a structural edit at the cursor, or says why it does nothing here.
    pub fn structural_edit(&mut self, action: Action) {
        let Some(e) = self.editor() else { return };
        let Some(language) = e.file.language else { return };
        let unit = e.file.indent.unit();
        let at = e.file.text.char_to_byte(e.cursor);
        let src = e.file.text.to_string();
        let Some(tree) = e.file.tree().cloned() else {
            self.message = Some("No structural edits for this language".into());
            return;
        };
        match edit(action, language, &tree, &src, at, &unit) {
            Ok(ed) => {
                let text = &e.file.text;
                let (start, end) = (text.byte_to_char(ed.start), text.byte_to_char(ed.end));
                e.replace_range(start, end, &ed.text);
                let cursor = e.file.text.byte_to_char(ed.cursor.min(e.file.text.len_bytes()));
                e.set_cursor(cursor);
                self.follow_cursor = true;
            }
            Err(why) => self.message = Some(why.into()),
        }
    }

    /// Surround With...: the templates for the selected lines.
    pub fn surround_with(&mut self) {
        let Some(e) = self.current() else { return };
        let Some(language) = e.file.language else { return };
        let revision = e.file.revision();
        let Some((a, b)) = self.surround_selection() else {
            self.message = Some("Select the lines to surround first".into());
            return;
        };
        let names = surround_templates(language);
        if names.is_empty() {
            self.message = Some("No Surround With templates for this language".into());
            return;
        }
        self.surround_range = Some((a, b, revision));
        let items = names.iter().enumerate().map(|(i, n)| Item { label: (*n).into(), detail: String::new(), target: Target::Surround(i) }).collect();
        self.palette = Some(Palette::new(Mode::Surround, items, String::new()));
    }

    /// Wraps the lines chosen for Surround With in template `which`.
    pub fn surround_apply(&mut self, which: usize) {
        let Some((a, b, revision)) = self.surround_range.take() else { return };
        let Some(e) = self.editor() else { return };
        if e.file.revision() != revision {
            return;
        }
        let Some(language) = e.file.language else { return };
        let unit = e.file.indent.unit();
        let src = e.file.text.to_string();
        let text = &e.file.text;
        let (ab, bb) = (text.char_to_byte(a.min(text.len_chars())), text.char_to_byte(b.min(text.len_chars())));
        let Some((start, end, exp)) = surround(language, &src, ab, bb, &unit, which) else { return };
        let (start, end) = (text.byte_to_char(start), text.byte_to_char(end));
        // With placeholders to fill, vim goes to Insert; the group opened first makes the
        // wrap and what is typed into it one undo step.
        let to_insert = !exp.stops.is_empty() && self.vim.as_ref().is_some_and(|v| v.mode != crate::vim::Mode::Insert);
        let Some(e) = self.editor() else { return };
        if to_insert {
            e.begin_group();
        }
        e.replace_range(start, end, &exp.text);
        if to_insert && let Some(v) = self.vim.as_mut() {
            v.mode = crate::vim::Mode::Insert;
        }
        self.start_snippet(&exp, start);
        self.follow_cursor = true;
    }
}

/// The name Refactor / Quick Fix shows: the action's title without its "Edit: ".
pub fn label(a: Action) -> &'static str {
    a.title().strip_prefix("Edit: ").unwrap_or(a.title())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(language: Language, src: &str, action: Action) -> Result<String, &'static str> {
        let at = src.find('|').expect("a | marks the cursor");
        let src = src.replacen('|', "", 1);
        let tree = crate::syntax::parse(language, src.as_bytes()).unwrap();
        let unit = if language == Language::Go { "\t" } else { "    " };
        let e = edit(action, language, &tree, &src, at, unit)?;
        let mut out = format!("{}{}{}", &src[..e.start], e.text, &src[e.end..]);
        // Every result is still valid code for the grammar.
        assert!(!crate::syntax::parse(language, out.as_bytes()).unwrap().root_node().has_error(), "syntax error in:\n{out}");
        out.insert(e.cursor, '|');
        Ok(out)
    }

    // spec: structural-edits.AC-001
    #[test]
    fn rust_arguments_split_and_join_back() {
        let src = "fn main() {\n    total(width, he|ight, depth);\n}\n";
        let split = run(Language::Rust, src, Action::SplitArguments).unwrap();
        assert_eq!(split, "fn main() {\n    total(\n        width,\n        he|ight,\n        depth,\n    );\n}\n");
        let joined = run(Language::Rust, &split, Action::JoinArguments).unwrap();
        assert_eq!(joined, src);
        // Split is not offered on a list that is already split, nor join on one line.
        assert!(run(Language::Rust, &split, Action::SplitArguments).is_err());
        assert!(run(Language::Rust, src, Action::JoinArguments).is_err());
    }

    // spec: structural-edits.AC-002
    #[test]
    fn trailing_commas_follow_each_language() {
        // Go always, with tabs.
        let go = "package m\n\nfunc f() {\n\tg(|1, 2)\n}\n";
        assert_eq!(run(Language::Go, go, Action::SplitArguments).unwrap(), "package m\n\nfunc f() {\n\tg(\n\t\t|1,\n\t\t2,\n\t)\n}\n");
        // Java arguments never, array initializers yes.
        let java = "class C { void f() { g(|1, 2); int[] v = {3, 4}; } }\n";
        assert_eq!(run(Language::Java, java, Action::SplitArguments).unwrap(), "class C { void f() { g(\n    |1,\n    2\n); int[] v = {3, 4}; } }\n");
        let java = "class C { void f() { int[] v = {|3, 4}; } }\n";
        assert_eq!(run(Language::Java, java, Action::SplitArguments).unwrap(), "class C { void f() { int[] v = {\n    |3,\n    4,\n}; } }\n");
        // Rust's `..base` stays last with no comma after it.
        let rust = "fn f() {\n    let p = P { |a: 1, ..base };\n}\n";
        let split = run(Language::Rust, rust, Action::SplitArguments).unwrap();
        assert_eq!(split, "fn f() {\n    let p = P {\n        |a: 1,\n        ..base\n    };\n}\n");
        // and joins back with the spaces rustfmt puts inside a struct literal.
        assert_eq!(run(Language::Rust, &split, Action::JoinArguments).unwrap(), rust);
    }

    // spec: structural-edits.AC-003
    #[test]
    fn the_innermost_list_at_the_cursor_and_comments_stop_a_join() {
        let src = "fn f() {\n    a(1, b(|2, 3));\n}\n";
        assert_eq!(run(Language::Rust, src, Action::SplitArguments).unwrap(), "fn f() {\n    a(1, b(\n        |2,\n        3,\n    ));\n}\n");
        let commented = "fn f() {\n    a(\n        |1, // one\n        2,\n    );\n}\n";
        assert!(run(Language::Rust, commented, Action::JoinArguments).is_err());
        // A one-item tuple keeps its comma.
        let tuple = "fn f() {\n    let t = (\n        |1,\n    );\n}\n";
        assert_eq!(run(Language::Rust, tuple, Action::JoinArguments).unwrap(), "fn f() {\n    let t = (|1,);\n}\n");
    }

    // spec: structural-edits.AC-004
    #[test]
    fn rust_macro_arguments_are_lists_too() {
        // Inside println! the call is only tokens to the parser; its arguments still split,
        // with no trailing comma since a macro decides its own syntax.
        let src = "fn f() {\n    println!(\"{}\", total(|a, b + 1, 3));\n}\n";
        let split = run(Language::Rust, src, Action::SplitArguments).unwrap();
        assert_eq!(split, "fn f() {\n    println!(\"{}\", total(\n        |a,\n        b + 1,\n        3\n    ));\n}\n");
        assert_eq!(run(Language::Rust, &split, Action::JoinArguments).unwrap(), src);
        assert_eq!(run(Language::Rust, src, Action::MoveArgumentRight).unwrap(), "fn f() {\n    println!(\"{}\", total(b + 1, |a, 3));\n}\n");
        // vec![..] as well.
        let v = "fn f() {\n    let v = vec![|1, 2];\n}\n";
        assert_eq!(run(Language::Rust, v, Action::MoveArgumentRight).unwrap(), "fn f() {\n    let v = vec![2, |1];\n}\n");
    }

    // spec: structural-edits.AC-005
    #[test]
    fn move_argument_left_and_right() {
        let src = "fn f() {\n    g(alpha, be|ta, gamma);\n}\n";
        assert_eq!(run(Language::Rust, src, Action::MoveArgumentRight).unwrap(), "fn f() {\n    g(alpha, gamma, be|ta);\n}\n");
        assert_eq!(run(Language::Rust, src, Action::MoveArgumentLeft).unwrap(), "fn f() {\n    g(be|ta, alpha, gamma);\n}\n");
        // At an end there is nothing to swap with.
        let end = "fn f() {\n    g(alpha, beta, gam|ma);\n}\n";
        assert!(run(Language::Rust, end, Action::MoveArgumentRight).is_err());
        // Parameters in Go, split over lines: the lines stay as they are.
        let go = "package m\n\nfunc f(\n\ta int,\n\tb| string,\n) {\n}\n";
        assert_eq!(run(Language::Go, go, Action::MoveArgumentLeft).unwrap(), "package m\n\nfunc f(\n\tb| string,\n\ta int,\n) {\n}\n");
    }

    // spec: structural-edits.AC-006
    #[test]
    fn move_statement_carries_doc_comments_and_attributes() {
        let src = "/// Adds.\n#[inline]\nfn a|dd() {}\n\n/// Takes.\nfn take() {}\n";
        assert_eq!(run(Language::Rust, src, Action::MoveStatementDown).unwrap(), "/// Takes.\nfn take() {}\n\n/// Adds.\n#[inline]\nfn a|dd() {}\n");
        assert!(run(Language::Rust, src, Action::MoveStatementUp).is_err());
        // Statements in a Go function, and Java methods with their javadoc.
        let go = "package m\n\nfunc f() {\n\ta()\n\tb|()\n}\n";
        assert_eq!(run(Language::Go, go, Action::MoveStatementUp).unwrap(), "package m\n\nfunc f() {\n\tb|()\n\ta()\n}\n");
        let java = "class C {\n    /** One. */\n    void one() {}\n\n    @Override\n    public String to|String() { return \"\"; }\n}\n";
        assert_eq!(
            run(Language::Java, java, Action::MoveStatementUp).unwrap(),
            "class C {\n    @Override\n    public String to|String() { return \"\"; }\n\n    /** One. */\n    void one() {}\n}\n"
        );
    }

    // spec: structural-edits.AC-007
    #[test]
    fn match_arms_keep_their_commas_when_moved() {
        let src = "fn f(x: u8) -> u8 {\n    match x {\n        1 => 10,\n        _ => 0|\n    }\n}\n";
        let moved = run(Language::Rust, src, Action::MoveStatementUp).unwrap();
        assert_eq!(moved, "fn f(x: u8) -> u8 {\n    match x {\n        _ => 0|,\n        1 => 10,\n    }\n}\n");
    }

    // spec: structural-edits.AC-008
    #[test]
    fn remove_surrounding_keeps_the_body_one_level_out() {
        let src = "fn f() {\n    if ready {\n        a();\n        b|();\n    }\n}\n";
        assert_eq!(run(Language::Rust, src, Action::RemoveSurrounding).unwrap(), "fn f() {\n    a();\n    b|();\n}\n");
        let go = "package m\n\nfunc f() {\n\tfor i := range v {\n\t\tuse|(i)\n\t}\n}\n";
        assert_eq!(run(Language::Go, go, Action::RemoveSurrounding).unwrap(), "package m\n\nfunc f() {\n\tuse|(i)\n}\n");
        // An if with an else, or Go's `if x := f(); x`, would lose code: not offered.
        let with_else = "fn f() {\n    if ready {\n        a|();\n    } else {\n        b();\n    }\n}\n";
        assert!(run(Language::Rust, with_else, Action::RemoveSurrounding).is_err());
        let go_init = "package m\n\nfunc f() {\n\tif err := g(); err != nil {\n\t\tre|turn\n\t}\n}\n";
        assert!(run(Language::Go, go_init, Action::RemoveSurrounding).is_err());
        // A Java try whose catch does something keeps it; an empty one goes.
        let java = "class C { void f() {\n    try {\n        g|();\n    } catch (Exception e) {\n    }\n} }\n";
        assert_eq!(run(Language::Java, java, Action::RemoveSurrounding).unwrap(), "class C { void f() {\n    g|();\n} }\n");
        let java = "class C { void f() {\n    try {\n        g|();\n    } catch (Exception e) {\n        log(e);\n    }\n} }\n";
        assert!(run(Language::Java, java, Action::RemoveSurrounding).is_err());
    }

    // spec: structural-edits.AC-010
    // spec: headless-structural-edits.AC-005
    #[test]
    fn refactor_quick_fix_lists_the_edits_without_a_language_server() {
        use crate::config::Config;
        use crate::icons::Icons;
        let dir = std::env::temp_dir().join(format!("codeos-structural-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("main.rs");
        let text = "fn main() {\n    total(width, height);\n}\n";
        std::fs::write(&path, text).unwrap();
        let position = format!("{}:2:12", path.display());
        // A server command that does not exist: no language server answers.
        let lsp = [("rust".to_string(), vec!["codeos-no-such-server".to_string()])].into();
        let config = Config { icons: Icons::None, vim: true, lsp, problems: Vec::new(), format_on_save: false, theme: "dark".into(), wrap: false, inlay_hints: true, transparent: false, relative_numbers: false, inline_diagnostics: true, highlight_references: true, semantic_highlighting: true, sticky_scroll: true, test_lens: true, spell: crate::spell::Scope::Markdown, persistent_undo: true, quality: Default::default(), markdown_viewer: Vec::new() };
        let mut app = App::new(dir.clone(), Some(path), crate::keymap::Keymap::defaults(), Vec::new(), config);
        app.editor().unwrap().set_cursor(text.find("width").unwrap());
        app.run(Action::CodeActions);
        let labels: Vec<String> = app.palette.as_ref().expect("the list opens").items.iter().map(|i| i.label.clone()).collect();
        // The only statement in main has none to swap with, so Move Statement is left out.
        assert_eq!(labels, ["Put Arguments on Separate Lines", "Move Argument Right"]);
        // `codeos edit structural list` at the same position names the same edits.
        let listed = crate::structcli::query("list", &position, None, None).unwrap();
        let titles: Vec<&str> = listed.json["actions"].as_array().unwrap().iter().map(|a| a["title"].as_str().unwrap()).filter(|t| !t.starts_with("Surround")).collect();
        assert_eq!(titles, labels);
        // Choosing one applies it.
        app.palette_accept(false);
        assert_eq!(app.current().unwrap().file.text.to_string(), "fn main() {\n    total(\n        width,\n        height,\n    );\n}\n");
        std::fs::remove_dir_all(&dir).ok();
    }

    // spec: structural-edits.AC-009
    #[test]
    fn surround_with_wraps_the_lines_and_marks_the_placeholders() {
        let src = "fn f() {\n    a();\n    b();\n}\n";
        let (a, b) = (src.find("a()").unwrap(), src.find("b();").unwrap() + 2);
        let (start, end, exp) = surround(Language::Rust, src, a, b, "    ", 0).unwrap();
        let out = format!("{}{}{}", &src[..start], exp.text, &src[end..]);
        assert_eq!(out, "fn f() {\n    if condition {\n        a();\n        b();\n    }\n}\n");
        // The placeholder is the condition, in characters from the start of the lines.
        let (n, s, e) = exp.stops[0];
        assert_eq!((n, &exp.text[s..e]), (1, "condition"));
        // Surround then Remove Surrounding gives the lines back.
        let at = out.find("b()").unwrap();
        let mut marked = out.clone();
        marked.insert(at, '|');
        assert_eq!(run(Language::Rust, &marked, Action::RemoveSurrounding).unwrap(), "fn f() {\n    a();\n    |b();\n}\n");
        // Java's try puts the cursor in the catch.
        let java = "class C { void f() {\n    g();\n} }\n";
        let at = java.find("g()").unwrap();
        let (start, end, exp) = surround(Language::Java, java, at, at + 1, "    ", 3).unwrap();
        let out = format!("{}{}{}", &java[..start], exp.text, &java[end..]);
        assert_eq!(out, "class C { void f() {\n    try {\n        g();\n    } catch (Exception e) {\n        \n    }\n} }\n");
    }
}
