//! Text objects from the syntax tree, as nvim-treesitter-textobjects and mini.ai have them:
//! `af`/`if` a function or method, `ac`/`ic` a class, struct, impl, interface or type,
//! `aa`/`ia` an argument or parameter. Node kinds are matched by name across the grammars
//! in syntax.rs, so every language with a grammar gets them without a query of its own.

use tree_sitter::Node;

use crate::editor::Editor;

/// Functions, methods and closures, in every grammar.
const FUNCTIONS: &[&str] = &[
    "function_item",
    "function_signature_item",
    "closure_expression",
    "function_declaration",
    "method_declaration",
    "func_literal",
    "function_definition",
    "lambda",
    "function_expression",
    "arrow_function",
    "method_definition",
    "generator_function_declaration",
    "generator_function",
    "function",
    "method_signature",
    "abstract_method_signature",
    "fun_function_definition",
    "imp_function_definition",
];

/// Classes and the other type definitions.
const CLASSES: &[&str] = &[
    "struct_item",
    "enum_item",
    "union_item",
    "impl_item",
    "trait_item",
    "type_item",
    "type_declaration",
    "class_definition",
    "class_declaration",
    "class",
    "abstract_class_declaration",
    "interface_declaration",
    "enum_declaration",
    "type_alias_declaration",
    "object_definition",
    "imp_type_definition",
    "fun_type_definition",
];

/// Lists whose items are arguments or parameters.
const LISTS: &[&str] = &[
    "arguments",
    "argument_list",
    "parameters",
    "parameter_list",
    "formal_parameters",
    "type_arguments",
    "type_parameters",
    "type_parameter_list",
    "closure_parameters",
    "lambda_parameters",
];

/// The range (characters, end exclusive) of a syntax text object around `pos`: `ch` is f, c
/// or a. A count goes that many objects outward. With none around the cursor, the next one
/// after it is taken, as mini.ai does.
pub fn find(e: &mut Editor, pos: usize, inner: bool, ch: char, count: usize) -> Option<(usize, usize)> {
    let text = e.file.text.clone();
    let tree = e.file.tree()?.clone();
    let byte = text.char_to_byte(pos.min(text.len_chars()));
    let kinds = match ch {
        'f' => FUNCTIONS,
        'c' => CLASSES,
        'a' => LISTS,
        _ => return None,
    };
    let here = tree.root_node().descendant_for_byte_range(byte, byte)?;
    let mut found: Vec<Node> = Vec::new();
    let mut n = Some(here);
    while let Some(node) = n {
        // An argument list counts only when it has items to pick from.
        if kinds.contains(&node.kind()) && (ch != 'a' || !items(node).is_empty()) {
            found.push(node);
        }
        n = node.parent();
    }
    let node = match found.get(count.max(1) - 1) {
        Some(&node) => node,
        None if found.is_empty() => next_after(tree.root_node(), byte, kinds, ch == 'a')?,
        None => return None,
    };
    let (a, b) = if ch == 'a' { argument(node, byte, inner)? } else if inner { body(node, &text)? } else { (node.start_byte(), node.end_byte()) };
    Some((text.byte_to_char(a), text.byte_to_char(b)))
}

/// The named children of an argument list, comments left out.
fn items(list: Node) -> Vec<Node> {
    let mut cursor = list.walk();
    list.named_children(&mut cursor).filter(|n| !n.kind().contains("comment")).collect()
}

/// The first node of one of `kinds` that starts after `byte`, in file order.
fn next_after<'t>(root: Node<'t>, byte: usize, kinds: &[&str], list: bool) -> Option<Node<'t>> {
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if node.start_byte() > byte && kinds.contains(&node.kind()) && (!list || !items(node).is_empty()) {
            return Some(node);
        }
        // Into a node that reaches past `byte`, else on to the next one.
        if node.end_byte() > byte && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return None;
            }
        }
    }
}

/// The argument at `byte` in a list (or the next one, or the last). Around takes the comma
/// and space after it, or before it for the last argument.
fn argument(list: Node, byte: usize, inner: bool) -> Option<(usize, usize)> {
    let args = items(list);
    let i = args.iter().position(|a| byte < a.end_byte()).unwrap_or(args.len().checked_sub(1)?);
    let arg = args[i];
    if inner {
        return Some((arg.start_byte(), arg.end_byte()));
    }
    Some(match (args.get(i + 1), i.checked_sub(1).map(|p| args[p])) {
        (Some(next), _) => (arg.start_byte(), next.start_byte()),
        (None, Some(prev)) => (prev.end_byte(), arg.end_byte()),
        (None, None) => (arg.start_byte(), arg.end_byte()),
    })
}

/// Inside a function or class: its body without the braces. Braces on lines of their own
/// leave the lines between them, as `i{` does; on one line the blanks inside are trimmed.
fn body(node: Node, text: &ropey::Rope) -> Option<(usize, usize)> {
    let body = node.child_by_field_name("body").or_else(|| braced(node))?;
    let (s, e) = (body.start_byte(), body.end_byte());
    let ch = |b: usize| text.byte_to_char(b);
    let braces = text.char(ch(s)) == '{' && e > s + 1 && text.char(ch(e) - 1) == '}';
    if !braces {
        return Some((s, e));
    }
    let (open, close) = (ch(s), ch(e) - 1);
    let (open_line, close_line) = (text.char_to_line(open), text.char_to_line(close));
    if open_line != close_line && text.char(open + 1) == '\n' {
        let start = text.line_to_char(open_line + 1);
        let end = text.line_to_char(close_line).max(start);
        return Some((text.char_to_byte(start), text.char_to_byte(end)));
    }
    let inside = text.slice(open + 1..close).to_string();
    let lead = inside.len() - inside.trim_start().len();
    let trail = inside.len() - inside.trim_end().len();
    let (a, b) = (s + 1 + lead, (e - 1 - trail).max(s + 1 + lead));
    Some((a, b))
}

/// A node's braced part when it has no `body` field (a Go type's struct or interface): the
/// first node below it, breadth first, that starts with { and ends with }.
fn braced(node: Node) -> Option<Node> {
    let mut queue = std::collections::VecDeque::from([node]);
    while let Some(n) = queue.pop_front() {
        let count = n.child_count();
        if n != node && count >= 2 && n.child(0)?.kind() == "{" && n.child(count - 1)?.kind() == "}" {
            return Some(n);
        }
        let mut cursor = n.walk();
        queue.extend(n.children(&mut cursor));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::File;

    fn at(name: &str, src: &str, marker: &str, inner: bool, ch: char, count: usize) -> String {
        let pos = src.find(marker).unwrap();
        let mut file = File::untitled();
        file.set_path(std::path::PathBuf::from(name));
        let mut e = Editor::new(file);
        e.insert_at(0, src);
        let pos = e.file.text.byte_to_char(pos);
        match find(&mut e, pos, inner, ch, count) {
            Some((a, b)) => e.file.text.slice(a..b).to_string(),
            None => "<none>".into(),
        }
    }

    #[test]
    fn functions_in_each_grammar() {
        let rust = "impl A {\n    fn go(&self, x: u8) {\n        let y = x;\n    }\n}\n";
        assert_eq!(at("a.rs", rust, "let", false, 'f', 1), "fn go(&self, x: u8) {\n        let y = x;\n    }");
        assert_eq!(at("a.rs", rust, "let", true, 'f', 1), "        let y = x;\n");
        assert_eq!(at("a.rs", rust, "let", false, 'c', 1), rust.trim_end());
        assert_eq!(at("a.rs", rust, "let", true, 'c', 1), "    fn go(&self, x: u8) {\n        let y = x;\n    }\n");
        let go = "package a\n\ntype T struct {\n\tA int\n}\n\nfunc (t T) M() int { return 1 }\n";
        assert_eq!(at("a.go", go, "return", false, 'f', 1), "func (t T) M() int { return 1 }");
        assert_eq!(at("a.go", go, "return", true, 'f', 1), "return 1");
        assert_eq!(at("a.go", go, "A int", true, 'c', 1), "\tA int\n");
        let py = "class C:\n    def m(self, a, b=2):\n        return a\n";
        assert_eq!(at("a.py", py, "return", false, 'f', 1), "def m(self, a, b=2):\n        return a");
        assert_eq!(at("a.py", py, "return", true, 'f', 1), "return a");
        assert_eq!(at("a.py", py, "return", false, 'c', 1), py.trim_end());
        let ts = "const f = (a: number) => {\n  return a;\n};\nclass K { m() {} }\n";
        assert_eq!(at("a.ts", ts, "return", false, 'f', 1), "(a: number) => {\n  return a;\n}");
        assert_eq!(at("a.ts", ts, "m()", false, 'c', 1), "class K { m() {} }");
        let sh = "greet() {\n  echo hi\n}\n";
        assert_eq!(at("a.sh", sh, "echo", true, 'f', 1), "  echo hi\n");
    }

    #[test]
    fn counts_go_outward_and_none_around_takes_the_next() {
        let rust = "fn outer() {\n    let f = |x| x + 1;\n}\n";
        assert_eq!(at("a.rs", rust, "x + 1", false, 'f', 1), "|x| x + 1");
        assert_eq!(at("a.rs", rust, "x + 1", false, 'f', 2), rust.trim_end());
        assert_eq!(at("a.rs", rust, "x + 1", false, 'f', 3), "<none>");
        let two = "use a;\n\nfn b() {}\n";
        assert_eq!(at("a.rs", two, "use", false, 'f', 1), "fn b() {}");
    }

    #[test]
    fn arguments_with_and_without_their_comma() {
        let src = "fn main() { call(one, two(x, y), three); }\n";
        assert_eq!(at("a.rs", src, "one", true, 'a', 1), "one");
        assert_eq!(at("a.rs", src, "one", false, 'a', 1), "one, ");
        assert_eq!(at("a.rs", src, "three", false, 'a', 1), ", three");
        assert_eq!(at("a.rs", src, "y)", true, 'a', 1), "y");
        assert_eq!(at("a.rs", src, "y)", true, 'a', 2), "two(x, y)");
        let py = "def f(a, b=2):\n    pass\n";
        assert_eq!(at("a.py", py, "b=2", false, 'a', 1), ", b=2");
        let js = "f(a, b)\n";
        assert_eq!(at("a.js", js, "f(", true, 'a', 1), "a");
    }
}
