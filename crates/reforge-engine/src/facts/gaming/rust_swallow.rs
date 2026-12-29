use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Node;

use crate::facts::context::{collect_comment_only_lines, collect_line_comments};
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
    let comment_only_lines = collect_comment_only_lines(parsed, spec);
    let ctx = RustSwallowContext {
        source,
        spec,
        path,
        line_comments: &line_comments,
        comment_only_lines: &comment_only_lines,
    };
    ctx.walk(parsed.tree.root_node(), out);
}

struct RustSwallowContext<'a> {
    source: &'a str,
    spec: &'static LanguageSpec,
    path: &'a str,
    line_comments: &'a BTreeMap<usize, Vec<String>>,
    comment_only_lines: &'a BTreeSet<usize>,
}

impl RustSwallowContext<'_> {
    fn walk(&self, node: Node<'_>, out: &mut Vec<GamingFinding>) {
        if (self.spec.is_inline_test_module)(node, self.source) || is_comment_node_kind(node.kind())
        {
            return;
        }
        if is_rust_drop_trait_method(node, self.source) {
            return;
        }

        let line = node.start_position().row + 1;
        if !self.has_nearby_substantive_comment(line) {
            let finding = match node.kind() {
                "match_arm" => check_rust_err_arm(node, self.source),
                "if_expression" => check_rust_if_let_ok(node, self.source),
                "expression_statement" => check_rust_dot_ok_stmt(node, self.source),
                "let_declaration" => check_rust_let_underscore(node, self.source),
                _ => None,
            };
            if let Some(msg) = finding {
                push_gaming(out, GamingKind::SilentSwallow, self.path, line, msg);
            }
        }

        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.walk(child, out);
        }
    }

    fn has_nearby_substantive_comment(&self, line: usize) -> bool {
        if self
            .line_comments
            .get(&line)
            .is_some_and(|items| items.iter().any(|text| is_substantive_comment(text)))
        {
            return true;
        }
        let mut prev = line;
        while prev > 1 {
            prev -= 1;
            if !self.comment_only_lines.contains(&prev) {
                break;
            }
            if self
                .line_comments
                .get(&prev)
                .is_some_and(|items| items.iter().any(|text| is_substantive_comment(text)))
            {
                return true;
            }
        }
        false
    }
}

fn is_rust_drop_trait_method(node: Node<'_>, source: &str) -> bool {
    if node.kind() != FUNCTION_ITEM
        || node
            .child_by_field_name("name")
            .and_then(|n| n.utf8_text(source.as_bytes()).ok())
            .map(str::trim)
            != Some("drop")
    {
        return false;
    }
    let mut current = node.parent();
    while let Some(parent) = current {
        if parent.kind() == "impl_item" {
            return parent
                .child_by_field_name("trait")
                .and_then(|tr| tr.utf8_text(source.as_bytes()).ok())
                .map(str::trim)
                .is_some_and(|tr| tr == "Drop" || tr.ends_with("::Drop"));
        }
        current = parent.parent();
    }
    false
}

fn check_rust_err_arm(arm: Node<'_>, source: &str) -> Option<String> {
    let pattern = arm.child_by_field_name("pattern")?;
    if pattern.child_by_field_name("condition").is_some() {
        return None;
    }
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
    let leaf = crate::lang::terminal_callee_name(normalized);
    if has_infallible_method_prefix(leaf) || BENIGN_RUST_DISCARD_LEAVES.contains(&leaf) {
        return true;
    }
    let receiver = normalized.rsplit_once('.').map(|(recv, _)| recv.trim());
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
