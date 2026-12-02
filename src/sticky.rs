//! Sticky scroll: the header lines of the scopes (function, impl, class, module, ...) the
//! top visible line is inside, whose own line has scrolled out of view.

use crate::syntax::Language;
use tree_sitter::{Point, Tree};

/// The most header lines pinned at the top of an editor.
pub const MAX_PINNED: usize = 3;

/// The node kinds that open a scope worth pinning, per language.
fn kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => &["function_item", "impl_item", "trait_item", "mod_item", "struct_item", "enum_item"],
        Language::Go => &["function_declaration", "method_declaration"],
        Language::Python => &["function_definition", "class_definition"],
        Language::JavaScript | Language::TypeScript | Language::Tsx => &[
            "function_declaration",
            "generator_function_declaration",
            "method_definition",
            "class_declaration",
            "abstract_class_declaration",
            "interface_declaration",
            "enum_declaration",
            "internal_module",
            "module",
        ],
        Language::Bend => &["fun_function_definition", "imp_function_definition", "hvm_definition", "object_definition"],
        _ => &[],
    }
}

/// The lines of the scopes enclosing `top`, outermost first, whose first line is above `top`.
/// `col` is the byte column of the first non-blank character of line `top`. At most
/// `limit` lines are returned: the innermost scopes.
pub fn headers(language: Language, tree: &Tree, top: usize, col: usize, limit: usize) -> Vec<usize> {
    let kinds = kinds(language);
    if kinds.is_empty() || limit == 0 {
        return Vec::new();
    }
    let point = Point { row: top, column: col };
    let Some(mut node) = tree.root_node().descendant_for_point_range(point, point) else { return Vec::new() };
    let mut out: Vec<usize> = Vec::new();
    loop {
        if kinds.contains(&node.kind()) && node.start_position().row < top && node.end_position().row >= top {
            let row = node.start_position().row;
            if !out.contains(&row) {
                out.push(row);
            }
        }
        let Some(parent) = node.parent() else { break };
        node = parent;
    }
    // Collected innermost first.
    out.truncate(limit);
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax;

    fn at(language: Language, source: &str, top: usize, limit: usize) -> Vec<usize> {
        let tree = syntax::parse(language, source.as_bytes()).unwrap();
        let line = source.lines().nth(top).unwrap_or("");
        let col = line.len() - line.trim_start().len();
        headers(language, &tree, top, col, limit)
    }

    const RUST: &str = "struct A;\n\nimpl A {\n    fn one(&self) {\n        let a = 1;\n        let b = 2;\n    }\n\n    fn two(&self) {}\n}\n\nfn free() {\n    let x = 1;\n}\n";

    #[test]
    fn rust_stacks_impl_then_method() {
        assert_eq!(at(Language::Rust, RUST, 4, 3), [2, 3]);
        assert_eq!(at(Language::Rust, RUST, 5, 3), [2, 3]);
    }

    #[test]
    fn rust_headers_in_view_or_outside_scopes_are_not_pinned() {
        // Top line is the header itself: only the impl above it is pinned.
        assert_eq!(at(Language::Rust, RUST, 3, 3), [2]);
        // Between two methods, still inside the impl.
        assert_eq!(at(Language::Rust, RUST, 7, 3), [2]);
        // File level.
        assert!(at(Language::Rust, RUST, 0, 3).is_empty());
        assert_eq!(at(Language::Rust, RUST, 12, 3), [11]);
    }

    #[test]
    fn limit_keeps_the_innermost() {
        let src = "mod m {\n    impl A {\n        fn f() {\n            let a = 1;\n        }\n    }\n}\n";
        assert_eq!(at(Language::Rust, src, 3, 3), [0, 1, 2]);
        assert_eq!(at(Language::Rust, src, 3, 2), [1, 2]);
    }

    #[test]
    fn python_class_and_method() {
        let src = "import os\n\nclass A:\n    def f(self):\n        x = 1\n        y = 2\n\ndef g():\n    return 1\n";
        assert_eq!(at(Language::Python, src, 4, 3), [2, 3]);
        assert_eq!(at(Language::Python, src, 8, 3), [7]);
        assert!(at(Language::Python, src, 0, 3).is_empty());
    }

    #[test]
    fn typescript_class_method_and_function() {
        let src = "export class A {\n  run(x: number) {\n    const a = 1;\n    return a;\n  }\n}\n\nfunction g() {\n  return 2;\n}\n";
        assert_eq!(at(Language::TypeScript, src, 2, 3), [0, 1]);
        assert_eq!(at(Language::TypeScript, src, 8, 3), [7]);
    }

    #[test]
    fn languages_without_a_grammar_pin_nothing() {
        assert!(kinds(Language::Swift).is_empty());
    }
}
