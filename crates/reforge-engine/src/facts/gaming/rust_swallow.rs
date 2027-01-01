use tree_sitter::Node;

use crate::facts::context::FileCommentMap;
use crate::index::ParsedSourceFile;
use crate::lang::{
    FUNCTION_ITEM, LanguageSpec, comment_body, is_comment_node_kind, terminal_callee_name,
    unwrap_argument_wrapper,
};

use super::{GamingFinding, GamingKind, has_nearby_comment, is_substantive_comment, push_gaming};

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
    "unwrap",
    "expect",
];

pub(super) fn extract_rust_silent_swallows(
    path: &str,
    parsed: &ParsedSourceFile,
    spec: &'static LanguageSpec,
    comments: &FileCommentMap,
    out: &mut Vec<GamingFinding>,
) {
    RustSwallowContext {
        source: parsed.file.source.as_ref(),
        spec,
        path,
        comments,
    }
    .walk(parsed.tree.root_node(), out);
}

struct RustSwallowContext<'a> {
    source: &'a str,
    spec: &'static LanguageSpec,
    path: &'a str,
    comments: &'a FileCommentMap,
}

impl RustSwallowContext<'_> {
    fn walk(&self, node: Node<'_>, out: &mut Vec<GamingFinding>) {
        if self.spec.is_inline_test_item(node, self.source)
            || is_comment_node_kind(node.kind())
            || is_rust_drop_method(node, self.source)
        {
            return;
        }
        let finding = match node.kind() {
            "match_arm" => check_rust_err_arm(node, self.source),
            "if_expression" => check_rust_if_let_ok(node, self.source),
            "expression_statement" => node
                .named_child(0)
                .and_then(|e| check_dot_ok_call(e, self.source)),
            "let_declaration" => check_rust_let_underscore(node, self.source),
            _ => None,
        };
        if let Some(msg) = finding {
            let (start, end) = (node.start_position().row + 1, node.end_position().row + 1);
            if !has_nearby_comment(start, end, self.comments, None, is_substantive_comment) {
                push_gaming(out, GamingKind::SilentSwallow, self.path, start, msg);
            }
        }
        let mut c = node.walk();
        for ch in node.named_children(&mut c) {
            self.walk(ch, out);
        }
    }
}

fn is_rust_drop_method(node: Node<'_>, source: &str) -> bool {
    if node.kind() != FUNCTION_ITEM
        || node
            .child_by_field_name("name")
            .and_then(|n| n.utf8_text(source.as_bytes()).ok())
            .map(str::trim)
            != Some("drop")
    {
        return false;
    }
    let mut cur = node.parent();
    while let Some(p) = cur {
        if p.kind() == "impl_item" {
            return p
                .child_by_field_name("trait")
                .and_then(|t| t.utf8_text(source.as_bytes()).ok())
                .map(str::trim)
                .is_some_and(|t| t == "Drop" || t.ends_with("::Drop"));
        }
        cur = p.parent();
    }
    false
}

fn check_rust_err_arm(arm: Node<'_>, source: &str) -> Option<String> {
    let pattern = arm.child_by_field_name("pattern")?;
    if pattern.child_by_field_name("condition").is_some() {
        return None;
    }
    let binding = find_err_discard_binding(pattern, source)?;
    let value = arm.child_by_field_name("value")?;
    let empty = value.kind() == "unit_expression"
        || (value.kind() == "block" && block_is_silent(value, source));
    empty.then(|| {
        format!("Rust `Err({binding})` match arm silently discards errors without explanation")
    })
}

fn find_err_discard_binding(node: Node<'_>, source: &str) -> Option<String> {
    if node.kind() == "tuple_struct_pattern"
        && let Some(pat) = single_tuple_pattern_arg(node, source, "Err")
        && is_discard_binding(pat)
    {
        return Some(pat.to_string());
    }
    let mut c = node.walk();
    node.named_children(&mut c)
        .find_map(|ch| find_err_discard_binding(ch, source))
}

fn single_tuple_pattern_arg<'a>(
    pattern: Node<'_>,
    source: &'a str,
    variant: &str,
) -> Option<&'a str> {
    let ty_node = pattern.child_by_field_name("type")?;
    let ty = ty_node.utf8_text(source.as_bytes()).ok()?.trim();
    if ty != variant && !ty.ends_with(&format!("::{variant}")) {
        return None;
    }
    let mut c = pattern.walk();
    let mut args = pattern.children(&mut c).filter(|ch| {
        ch.id() != ty_node.id()
            && !is_comment_node_kind(ch.kind())
            && (ch.is_named() || matches!(ch.kind(), "_" | ".."))
    });
    let arg = args.next()?;
    if args.next().is_some() {
        return None;
    }
    if arg.kind() == "remaining_field_pattern" {
        return Some("..");
    }
    if arg.kind() == "tuple_pattern" {
        let mut tc = arg.walk();
        if arg
            .named_children(&mut tc)
            .all(|ch| is_comment_node_kind(ch.kind()))
        {
            return Some("()");
        }
    }
    arg.utf8_text(source.as_bytes()).ok().map(str::trim)
}

fn is_discard_binding(pat: &str) -> bool {
    pat == "_"
        || pat == ".."
        || (pat.starts_with('_')
            && pat
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_'))
}

fn check_rust_if_let_ok(node: Node<'_>, source: &str) -> Option<String> {
    if node.child_by_field_name("alternative").is_some() {
        return None;
    }
    let cond = node
        .child_by_field_name("condition")
        .filter(|c| c.kind() == "let_condition")?;
    let pat = cond
        .child_by_field_name("pattern")
        .filter(|p| p.kind() == "tuple_struct_pattern")?;
    let is_ok_discard = single_tuple_pattern_arg(pat, source, "Ok")
        .is_some_and(|p| p == "()" || is_discard_binding(p));
    (is_ok_discard && block_is_silent(node.child_by_field_name("consequence")?, source)).then(
        || {
            "Rust `if let Ok(...)` with empty body silently discards errors without explanation"
                .into()
        },
    )
}

fn block_is_silent(block: Node<'_>, source: &str) -> bool {
    let mut c = block.walk();
    for ch in block.children(&mut c) {
        if is_comment_node_kind(ch.kind()) {
            if ch
                .utf8_text(source.as_bytes())
                .ok()
                .is_some_and(|raw| is_substantive_comment(&comment_body(raw)))
            {
                return false;
            }
        } else if ch.is_named() {
            return false;
        }
    }
    true
}

fn check_rust_let_underscore(decl: Node<'_>, source: &str) -> Option<String> {
    if decl
        .child_by_field_name("pattern")?
        .utf8_text(source.as_bytes())
        .ok()
        .map(str::trim)
        != Some("_")
    {
        return None;
    }
    let value = unwrap_argument_wrapper(decl.child_by_field_name("value")?);
    if let Some(msg) = check_dot_ok_call(value, source) {
        return Some(msg);
    }
    let inner = unwrap_argument_wrapper(unwrap_await(value));
    if inner.kind() != "call_expression" {
        return None;
    }
    let callee = inner
        .child_by_field_name("function")?
        .utf8_text(source.as_bytes())
        .ok()?
        .trim();
    (!callee.is_empty() && !is_benign_discard(callee)).then(|| {
        format!("Rust `let _ = ...;` silently discards the return value/error of `{callee}(...)` without explanation")
    })
}

fn check_dot_ok_call(expr: Node<'_>, source: &str) -> Option<String> {
    if expr.kind() != "call_expression" {
        return None;
    }
    let func = expr
        .child_by_field_name("function")
        .filter(|f| f.kind() == "field_expression")?;
    let method = func
        .child_by_field_name("field")?
        .utf8_text(source.as_bytes())
        .ok()?
        .trim();
    if !matches!(method, "ok" | "is_ok" | "is_err")
        || expr.child_by_field_name("arguments")?.named_child_count() != 0
    {
        return None;
    }
    let recv = unwrap_await(func.child_by_field_name("value")?);
    let callee_node = if recv.kind() == "call_expression" {
        recv.child_by_field_name("function").unwrap_or(recv)
    } else {
        recv
    };
    let callee = callee_node.utf8_text(source.as_bytes()).ok()?.trim();
    (!callee.is_empty() && !is_benign_discard(callee)).then(|| {
        format!(
            "Rust statement `.{method}();` silently discards a Result error without explanation"
        )
    })
}

fn unwrap_await(node: Node<'_>) -> Node<'_> {
    if node.kind() == "await_expression" {
        node.named_child(0).unwrap_or(node)
    } else {
        node
    }
}

fn is_benign_discard(callee: &str) -> bool {
    let norm = callee.trim();
    let leaf = terminal_callee_name(norm);
    if (!matches!(leaf, "is_ok" | "is_err")
        && ["with_", "as_", "to_", "is_", "has_"]
            .iter()
            .any(|p| leaf.starts_with(p)))
        || BENIGN_RUST_DISCARD_LEAVES.contains(&leaf)
    {
        return true;
    }
    leaf == "send"
        && norm.rsplit_once('.').is_some_and(|(recv, _)| {
            let rl = recv
                .trim()
                .rsplit(['.', ':', ' '])
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            rl == "tx"
                || rl.ends_with("_tx")
                || rl.contains("sender")
                || rl.contains("chan")
                || rl.contains("notify")
                || rl.contains("bus")
        })
}
