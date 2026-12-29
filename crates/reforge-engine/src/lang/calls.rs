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

/// Find the closing `>` matching an opening `<` of a generic argument list,
/// returning `None` when the `<` is actually a comparison operator rather than
/// a balanced generic list.
fn find_matching_generic_close(bytes: &[u8], open_angle: usize) -> Option<usize> {
    if bytes.get(open_angle) != Some(&b'<') {
        return None;
    }
    let mut idx = open_angle + 1;
    let mut angle_depth = 1usize;
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut brace_depth = 0usize;

    while idx < bytes.len() {
        let rest = &bytes[idx..];
        if rest.starts_with(b"->") || rest.starts_with(b"=>") {
            idx += 2;
            continue;
        }
        let at_top = paren_depth == 0 && bracket_depth == 0 && brace_depth == 0;
        if at_top
            && (rest.starts_with(b"&&")
                || rest.starts_with(b"||")
                || rest.starts_with(b"==")
                || rest.starts_with(b"!=")
                || rest.starts_with(b"<=")
                || rest.starts_with(b">="))
        {
            return None;
        }
        match bytes[idx] {
            b'<' if at_top => angle_depth += 1,
            b'>' if at_top => {
                angle_depth -= 1;
                if angle_depth == 0 {
                    return Some(idx);
                }
            }
            b'(' => paren_depth += 1,
            b')' => {
                if paren_depth == 0 {
                    return None;
                }
                paren_depth -= 1;
            }
            b'[' => bracket_depth += 1,
            b']' => {
                if bracket_depth == 0 {
                    return None;
                }
                bracket_depth -= 1;
            }
            b'{' => brace_depth += 1,
            b'}' => {
                if brace_depth == 0 {
                    return None;
                }
                brace_depth -= 1;
            }
            b';' if brace_depth == 0 => return None,
            _ => {}
        }
        idx += 1;
    }
    None
}

/// Find the top-level `" as "` separator inside a Rust UFCS `<T as Trait>` head.
fn split_top_level_ufcs_as(inner: &str) -> Option<(&str, &str)> {
    let bytes = inner.as_bytes();
    let mut angle_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut brace_depth = 0usize;
    let mut idx = 0usize;
    while idx < bytes.len() {
        let rest = &bytes[idx..];
        if rest.starts_with(b"->") || rest.starts_with(b"=>") {
            idx += 2;
            continue;
        }
        match bytes[idx] {
            b'<' => angle_depth += 1,
            b'>' => angle_depth = angle_depth.saturating_sub(1),
            b'(' => paren_depth += 1,
            b')' => paren_depth = paren_depth.saturating_sub(1),
            b'[' => bracket_depth += 1,
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            b'{' => brace_depth += 1,
            b'}' => brace_depth = brace_depth.saturating_sub(1),
            _ if angle_depth == 0
                && paren_depth == 0
                && bracket_depth == 0
                && brace_depth == 0
                && rest.starts_with(b" as ") =>
            {
                return Some((&inner[..idx], &inner[idx + 4..]));
            }
            _ => {}
        }
        idx += 1;
    }
    None
}

/// Strip balanced generic/turbofish argument lists (`::<...>` and `<...>`) from
/// a callee expression while preserving comparison expressions like
/// `(x < 1 ? a : b).foo` and normalizing Rust UFCS `<T as Trait>::foo` to
/// `Trait::foo`.
pub(crate) fn strip_generic_args(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx..].starts_with(b"::<")
            && let Some(close) = find_matching_generic_close(bytes, idx + 2)
        {
            idx = close + 1;
            continue;
        }
        if bytes[idx] == b'<'
            && let Some(close) = find_matching_generic_close(bytes, idx)
        {
            if out.trim().is_empty() && bytes[close + 1..].starts_with(b"::") {
                let inner = &text[idx + 1..close];
                let head = match split_top_level_ufcs_as(inner) {
                    Some((_, trait_part)) => trait_part.trim(),
                    None => inner.trim(),
                };
                out.push_str(strip_generic_args(head).trim());
            }
            idx = close + 1;
            continue;
        }
        let ch = text[idx..].chars().next().unwrap();
        out.push(ch);
        idx += ch.len_utf8();
    }
    out
}

/// Return the rightmost terminal identifier of a qualified callee expression,
/// skipping balanced generic/turbofish arguments on receivers and stripping
/// trailing generics from the final segment across `::`, `.`, and `->`.
pub(crate) fn terminal_callee_name(callee: &str) -> &str {
    let bytes = callee.as_bytes();
    let mut idx = 0usize;
    let mut segment_start = 0usize;
    let mut segment_end: Option<usize> = None;

    while idx < bytes.len() {
        if bytes[idx..].starts_with(b"::<")
            && let Some(close) = find_matching_generic_close(bytes, idx + 2)
        {
            if segment_end.is_none() {
                segment_end = Some(idx);
            }
            idx = close + 1;
            continue;
        }
        if bytes[idx] == b'<'
            && let Some(close) = find_matching_generic_close(bytes, idx)
        {
            if segment_end.is_none() {
                segment_end = Some(idx);
            }
            idx = close + 1;
            continue;
        }
        if bytes[idx..].starts_with(b"::") || bytes[idx..].starts_with(b"->") {
            idx += 2;
            segment_start = idx;
            segment_end = None;
            continue;
        }
        if bytes[idx] == b'.' {
            idx += 1;
            segment_start = idx;
            segment_end = None;
            continue;
        }
        idx += 1;
    }

    let end = segment_end.unwrap_or(callee.len());
    callee[segment_start..end].trim()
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
        assert_eq!(terminal_callee_name("Vec::<u8>::new"), "new");
        assert_eq!(terminal_callee_name("std::mem::drop::<std::fs::File>"), "drop");
        assert_eq!(terminal_callee_name("parse::<Config>(raw).starts_with"), "starts_with");
        assert_eq!(terminal_callee_name("List<string>.Contains"), "Contains");
        assert_eq!(terminal_callee_name("(x < 1 ? a : b).starts_with"), "starts_with");
        assert_eq!(terminal_callee_name("<T as MyTrait<u8>>::banned_call"), "banned_call");
        assert_eq!(strip_generic_args("<T as MyTrait<u8>>::banned_call"), "MyTrait::banned_call");
        assert_eq!(
            strip_generic_args("(x < 1 ? a : b).banned_call"),
            "(x < 1 ? a : b).banned_call"
        );
    }
}
