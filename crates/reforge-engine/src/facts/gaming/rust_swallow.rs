use std::collections::BTreeMap;

use tree_sitter::Node;

use crate::facts::context::collect_line_comments;
use crate::index::ParsedSourceFile;
use crate::lang::{FUNCTION_ITEM, LanguageSpec, comment_body, is_comment_node_kind};

use super::multi_lang::is_substantive_comment;
use super::{GamingFinding, GamingKind, push_gaming};

const BENIGN_RUST_DISCARD_LEAVES: &[&str] = &[
    "drop",
    "forget",
    "remove_file",
    "remove_dir",
    "remove_dir_all",
    "kill",
    "close",
    "shutdown",
    "unpark",
    "notify_one",
    "notify_waiters",
    "broadcast",
    "try_send",
    "blocking_send",
    "insert",
    "remove",
    "push",
    "pop",
    "replace",
    "swap",
    "take",
    "extend",
    "retain",
    "clear",
    "drain",
    "append",
    "entry",
    "or_insert",
    "or_default",
    "fetch_add",
    "fetch_sub",
    "store",
    "compare_exchange",
    "new",
    "from",
    "into",
    "clone",
    "default",
    "len",
    "count",
    "iter",
    "Ok",
    "Some",
];

pub(super) fn extract_rust_silent_swallows(
    path: &str,
    parsed: &ParsedSourceFile,
    spec: &'static LanguageSpec,
    out: &mut Vec<GamingFinding>,
) {
    let source = parsed.file.source.as_ref();
    let line_comments = collect_line_comments(parsed, spec);
    walk_rust_swallows(
        parsed.tree.root_node(),
        source,
        spec,
        path,
        &line_comments,
        out,
    );
}

fn walk_rust_swallows(
    node: Node<'_>,
    source: &str,
    spec: &'static LanguageSpec,
    path: &str,
    line_comments: &BTreeMap<usize, Vec<String>>,
    out: &mut Vec<GamingFinding>,
) {
    if (spec.is_inline_test_module)(node, source) || is_comment_node_kind(node.kind()) {
        return;
    }
    if node.kind() == FUNCTION_ITEM
        && node
            .child_by_field_name("name")
            .and_then(|n| n.utf8_text(source.as_bytes()).ok())
            .map(str::trim)
            == Some("drop")
    {
        return;
    }

    let line = node.start_position().row + 1;
    if !line_has_substantive_comment(line, line_comments) {
        let finding = match node.kind() {
            "match_arm" => check_rust_err_arm(node, source),
            "if_expression" => check_rust_if_let_ok(node, source),
            "expression_statement" => check_rust_dot_ok_stmt(node, source),
            "let_declaration" => check_rust_let_underscore(node, source),
            _ => None,
        };
        if let Some(msg) = finding {
            push_gaming(out, GamingKind::SilentSwallow, path, line, msg);
        }
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk_rust_swallows(child, source, spec, path, line_comments, out);
    }
}

fn line_has_substantive_comment(line: usize, line_comments: &BTreeMap<usize, Vec<String>>) -> bool {
    line_comments
        .get(&line)
        .is_some_and(|items| items.iter().any(|text| is_substantive_comment(text)))
}

fn check_rust_err_arm(arm: Node<'_>, source: &str) -> Option<String> {
    let pattern = arm.child_by_field_name("pattern")?;
    let pat_binding = find_err_discard_binding(pattern, source)?;
    let value = arm.child_by_field_name("value")?;
    let is_empty = match value.kind() {
        "unit_expression" => true,
        "block" => block_is_silent(value, source),
        _ => false,
    };
    is_empty.then(|| {
        format!("Rust `Err({pat_binding})` match arm silently discards errors without explanation")
    })
}

fn find_err_discard_binding(node: Node<'_>, source: &str) -> Option<String> {
    if node.kind() == "tuple_struct_pattern"
        && let Some(pat) = single_tuple_struct_pattern_arg(node, source, "Err")
        && is_rust_discard_binding(pat)
    {
        return Some(pat.to_string());
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if let Some(found) = find_err_discard_binding(child, source) {
            return Some(found);
        }
    }
    None
}

fn single_tuple_struct_pattern_arg<'a>(
    pattern: Node<'_>,
    source: &'a str,
    variant: &str,
) -> Option<&'a str> {
    let ty_node = pattern.child_by_field_name("type")?;
    let ty = ty_node.utf8_text(source.as_bytes()).ok()?.trim();
    if ty != variant && !ty.ends_with(&format!("::{variant}")) {
        return None;
    }
    let full = pattern.utf8_text(source.as_bytes()).ok()?.trim();
    let (_, rest) = full.split_once('(')?;
    let inner = rest.strip_suffix(')')?.trim();
    (!inner.contains(',')).then_some(inner)
}

fn is_rust_discard_binding(pat: &str) -> bool {
    pat == "_"
        || (pat.starts_with('_')
            && pat
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_'))
}

fn check_rust_if_let_ok(node: Node<'_>, source: &str) -> Option<String> {
    if node.child_by_field_name("alternative").is_some() {
        return None;
    }
    let condition = node.child_by_field_name("condition")?;
    if condition.kind() != "let_condition" {
        return None;
    }
    let pattern = condition.child_by_field_name("pattern")?;
    if !is_ok_discard_pattern(pattern, source) {
        return None;
    }
    let consequence = node.child_by_field_name("consequence")?;
    block_is_silent(consequence, source).then(|| {
        "Rust `if let Ok(...)` with empty body silently discards errors without explanation".into()
    })
}

fn is_ok_discard_pattern(pattern: Node<'_>, source: &str) -> bool {
    if pattern.kind() != "tuple_struct_pattern" {
        return false;
    }
    single_tuple_struct_pattern_arg(pattern, source, "Ok")
        .is_some_and(|pat| pat == "()" || is_rust_discard_binding(pat))
}

fn block_is_silent(block: Node<'_>, source: &str) -> bool {
    let mut cursor = block.walk();
    for child in block.children(&mut cursor) {
        if is_comment_node_kind(child.kind()) {
            if let Ok(raw) = child.utf8_text(source.as_bytes())
                && is_substantive_comment(&comment_body(raw))
            {
                return false;
            }
            continue;
        }
        if child.is_named() {
            return false;
        }
    }
    true
}

fn check_rust_dot_ok_stmt(stmt: Node<'_>, source: &str) -> Option<String> {
    let expr = stmt.named_child(0)?;
    check_dot_ok_call(expr, source)
}

fn check_rust_let_underscore(decl: Node<'_>, source: &str) -> Option<String> {
    let pattern = decl.child_by_field_name("pattern")?;
    if pattern.utf8_text(source.as_bytes()).ok().map(str::trim) != Some("_") {
        return None;
    }
    let value = decl.child_by_field_name("value")?;
    if let Some(msg) = check_dot_ok_call(value, source) {
        return Some(msg);
    }
    let inner = unwrap_await(value);
    if inner.kind() != "call_expression" {
        return None;
    }
    let callee = inner
        .child_by_field_name("function")?
        .utf8_text(source.as_bytes())
        .ok()?
        .trim();
    if callee.is_empty() || is_benign_rust_discard_expr(callee) {
        return None;
    }
    Some(format!(
        "Rust `let _ = ...;` silently discards the return value/error of `{callee}(...)` without explanation"
    ))
}

fn check_dot_ok_call(expr: Node<'_>, source: &str) -> Option<String> {
    if expr.kind() != "call_expression" {
        return None;
    }
    let func = expr.child_by_field_name("function")?;
    if func.kind() != "field_expression" {
        return None;
    }
    if func
        .child_by_field_name("field")?
        .utf8_text(source.as_bytes())
        .ok()?
        .trim()
        != "ok"
    {
        return None;
    }
    let args = expr.child_by_field_name("arguments")?;
    if args.named_child_count() != 0 {
        return None;
    }
    let receiver = unwrap_await(func.child_by_field_name("value")?);
    let callee_node = if receiver.kind() == "call_expression" {
        receiver.child_by_field_name("function").unwrap_or(receiver)
    } else {
        receiver
    };
    let callee = callee_node.utf8_text(source.as_bytes()).ok()?.trim();
    if callee.is_empty() || is_benign_rust_discard_expr(callee) {
        return None;
    }
    Some("Rust statement `.ok();` silently discards a Result error without explanation".into())
}

fn unwrap_await(node: Node<'_>) -> Node<'_> {
    if node.kind() == "await_expression"
        && let Some(inner) = node.named_child(0)
    {
        return inner;
    }
    node
}

fn is_benign_rust_discard_expr(callee: &str) -> bool {
    let normalized = callee.trim();
    let (receiver, leaf_raw) = match normalized.rsplit_once('.') {
        Some((recv, method)) => (Some(recv.trim()), method.trim()),
        None => (
            None,
            normalized.rsplit("::").next().unwrap_or(normalized).trim(),
        ),
    };
    let leaf = leaf_raw.split("::<").next().unwrap_or(leaf_raw).trim();
    if has_infallible_method_prefix(leaf) || BENIGN_RUST_DISCARD_LEAVES.contains(&leaf) {
        return true;
    }
    leaf == "send" && receiver.is_some_and(is_channel_send_receiver)
}

fn has_infallible_method_prefix(leaf: &str) -> bool {
    ["with_", "as_", "to_", "is_", "has_"]
        .iter()
        .any(|prefix| leaf.starts_with(prefix))
}

fn is_channel_send_receiver(recv: &str) -> bool {
    let recv_leaf = recv
        .rsplit(['.', ':', ' '])
        .next()
        .unwrap_or(recv)
        .to_ascii_lowercase();
    recv_leaf == "tx"
        || recv_leaf.ends_with("_tx")
        || recv_leaf.contains("sender")
        || recv_leaf.contains("chan")
        || recv_leaf.contains("notify")
        || recv_leaf.contains("bus")
}
