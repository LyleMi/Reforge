//! Canonical Tree-sitter AST helpers for call expressions, callees, and arguments.

use tree_sitter::Node;

use super::ast::{child_by_kind, is_comment_node_kind};
use super::node_kinds::{CALL_EXPRESSION_KINDS, METHOD_CALL_KINDS};

/// Returns `true` for call and macro invocation nodes, strictly excluding object
/// creation nodes (`new_expression`, `object_creation_expression`).
pub(crate) fn is_call_node_kind(kind: &str) -> bool {
    CALL_EXPRESSION_KINDS.contains(&kind)
        || METHOD_CALL_KINDS.contains(&kind)
        || matches!(kind, "scoped_call_expression" | "macro_invocation")
}

/// Returns `true` for call/macro invocation nodes as well as constructor/object
/// creation nodes (`new_expression`, `object_creation_expression`).
pub(crate) fn is_call_or_creation_node_kind(kind: &str) -> bool {
    is_call_node_kind(kind) || matches!(kind, "new_expression" | "object_creation_expression")
}

/// Extract the callee text for a call or macro invocation node, preserving
/// native PHP separators (`->` for `member_call_expression` and `::` for
/// `scoped_call_expression`). Returns `None` for object creations.
pub(crate) fn extract_callee_text(node: Node<'_>, source: &str) -> Option<String> {
    let kind = node.kind();
    if !is_call_node_kind(kind) {
        return None;
    }
    match kind {
        "macro_invocation" => node
            .child_by_field_name("macro")
            .and_then(|child| trimmed_node_text(child, source))
            .map(ToString::to_string),
        "method_invocation" => qualified_call_text(node, source, "name", &["object"], "."),
        "member_call_expression" => qualified_call_text(node, source, "name", &["object"], "->"),
        "nullsafe_member_call_expression" => {
            qualified_call_text(node, source, "name", &["object"], "?->")
        }
        "scoped_call_expression" => {
            qualified_call_text(node, source, "name", &["scope", "object"], "::")
        }
        "call" => {
            if let Some(func) = node.child_by_field_name("function") {
                return trimmed_node_text(func, source).map(ToString::to_string);
            }
            qualified_call_text(node, source, "method", &["receiver"], ".")
        }
        _ => node
            .child_by_field_name("function")
            .or_else(|| node.named_child(0))
            .and_then(|child| trimmed_node_text(child, source))
            .map(ToString::to_string),
    }
}

/// Extract the callee text for call/macro nodes or constructor/object creation
/// nodes (`new_expression`, `object_creation_expression`).
pub(crate) fn extract_call_or_creation_callee_text(node: Node<'_>, source: &str) -> Option<String> {
    if !is_call_or_creation_node_kind(node.kind()) {
        return None;
    }
    match node.kind() {
        "new_expression" => node
            .child_by_field_name("constructor")
            .and_then(|child| trimmed_node_text(child, source))
            .map(ToString::to_string),
        "object_creation_expression" => node
            .child_by_field_name("type")
            .or_else(|| node.child_by_field_name("name"))
            .or_else(|| node.named_child(0))
            .and_then(|child| trimmed_node_text(child, source))
            .map(ToString::to_string),
        _ => extract_callee_text(node, source),
    }
}

/// Return the rightmost terminal identifier of a qualified callee expression,
/// stripping generic/turbofish suffixes and splitting across `::`, `.`, and `->`.
pub(crate) fn terminal_callee_name(callee: &str) -> &str {
    let without_generics = callee.split("::<").next().unwrap_or(callee);
    let without_angles = without_generics
        .split('<')
        .next()
        .unwrap_or(without_generics);
    let after_colon = without_angles.rsplit("::").next().unwrap_or(without_angles);
    let after_dot = after_colon.rsplit('.').next().unwrap_or(after_colon);
    after_dot.rsplit("->").next().unwrap_or(after_dot).trim()
}

/// Locate the argument container node for a call expression across supported grammars.
pub(crate) fn call_arguments_node<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    if let Some(args) = node.child_by_field_name("arguments") {
        return Some(args);
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind() == "call_suffix" {
            return child_by_kind(child, "value_arguments").or(Some(child));
        }
        if matches!(
            child.kind(),
            "arguments" | "argument_list" | "value_arguments"
        ) {
            return Some(child);
        }
    }
    None
}

/// Extract non-comment argument expression nodes from a call, unwrapping
/// grammar argument and parenthesized wrapper nodes.
pub(crate) fn call_argument_nodes<'tree>(node: Node<'tree>) -> Vec<Node<'tree>> {
    let Some(args_node) = call_arguments_node(node) else {
        return Vec::new();
    };
    let mut cursor = args_node.walk();
    args_node
        .named_children(&mut cursor)
        .filter(|child| !is_comment_node_kind(child.kind()))
        .map(unwrap_argument_wrapper)
        .collect()
}

/// Unwrap grammar-level argument wrappers (`argument`, `value_argument`,
/// `parenthesized_expression`) to reach the inner expression node.
pub(crate) fn unwrap_argument_wrapper<'tree>(mut node: Node<'tree>) -> Node<'tree> {
    while matches!(
        node.kind(),
        "argument" | "value_argument" | "parenthesized_expression"
    ) {
        let mut cursor = node.walk();
        let Some(inner) = node
            .named_children(&mut cursor)
            .find(|child| !is_comment_node_kind(child.kind()))
        else {
            break;
        };
        node = inner;
    }
    node
}

fn qualified_call_text(
    node: Node<'_>,
    source: &str,
    name_field: &str,
    receiver_fields: &[&str],
    separator: &str,
) -> Option<String> {
    let name = node
        .child_by_field_name(name_field)
        .and_then(|child| trimmed_node_text(child, source))?;
    for &field in receiver_fields {
        if let Some(receiver) = node
            .child_by_field_name(field)
            .and_then(|child| trimmed_node_text(child, source))
        {
            return Some(format!("{receiver}{separator}{name}"));
        }
    }
    Some(name.to_string())
}

fn trimmed_node_text<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    node.utf8_text(source.as_bytes())
        .ok()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect_callees(
        language: tree_sitter::Language,
        source: &str,
        include_creations: bool,
    ) -> Vec<String> {
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&language).unwrap();
        let tree = parser.parse(source, None).unwrap();
        let mut out = Vec::new();
        let mut stack = vec![tree.root_node()];
        while let Some(node) = stack.pop() {
            let callee = if include_creations {
                extract_call_or_creation_callee_text(node, source)
            } else {
                extract_callee_text(node, source)
            };
            if let Some(text) = callee {
                out.push(text);
            }
            let mut cursor = node.walk();
            let children: Vec<_> = node.named_children(&mut cursor).collect();
            stack.extend(children.into_iter().rev());
        }
        out
    }

    #[test]
    fn distinguishes_object_creations_and_normalizes_terminal_callees() {
        let ts = "const err = new AssertionError('x'); expect(ok).toBe(true);";
        let ts_calls = collect_callees(
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            ts,
            false,
        );
        assert!(!ts_calls.iter().any(|c| c.contains("AssertionError")));
        let ts_with_new =
            collect_callees(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(), ts, true);
        assert!(ts_with_new.iter().any(|c| c == "AssertionError"));

        assert_eq!(terminal_callee_name("Assert::assertEquals"), "assertEquals");
        assert_eq!(terminal_callee_name("foo::<u32>"), "foo");
    }
}
