use crate::detectors::facts::context::strip_code_line_literals_and_comments_for_family;
use crate::lang::LanguageFamily;

use super::multi_lang::is_substantive_comment;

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

struct RustLineCtx<'a> {
    lines: &'a [&'a str],
    index: usize,
    code: &'a str,
}

pub(super) fn detect_rust_silent_swallow(lines: &[&str], index: usize) -> Option<String> {
    let trimmed = lines[index].trim();
    if trimmed.starts_with("//")
        || trimmed.starts_with("/*")
        || line_has_substantive_comment(trimmed)
    {
        return None;
    }
    let code =
        strip_code_line_literals_and_comments_for_family(trimmed, Some(LanguageFamily::Rust));
    let code_trimmed = code.trim();
    if code_trimmed.is_empty() {
        return None;
    }
    let ctx = RustLineCtx {
        lines,
        index,
        code: code_trimmed,
    };

    detect_rust_err_arm_swallow(&ctx)
        .or_else(|| detect_rust_if_let_ok_swallow(&ctx))
        .or_else(|| detect_rust_dot_ok_statement(&ctx))
        .or_else(|| detect_rust_let_underscore_call(&ctx))
}

fn detect_rust_err_arm_swallow(ctx: &RustLineCtx<'_>) -> Option<String> {
    let compact: String = ctx.code.chars().filter(|ch| !ch.is_whitespace()).collect();
    let mut search = compact.as_str();
    while let Some(pos) = search.find("Err(") {
        let after = &search[pos + 4..];
        let Some((pat, tail)) = after.split_once(')') else {
            break;
        };
        if is_rust_discard_binding(pat) {
            if tail.starts_with("=>{}") || tail.starts_with("=>()") {
                return Some(format!(
                    "Rust `Err({pat})` match arm silently discards errors without explanation"
                ));
            }
            if tail == "=>{" && rust_braced_arm_is_silent(ctx.lines, ctx.index) {
                return Some(format!(
                    "Rust `Err({pat})` match arm silently discards errors without explanation"
                ));
            }
        }
        search = after;
    }
    None
}

fn is_rust_discard_binding(pat: &str) -> bool {
    pat == "_"
        || (pat.starts_with('_')
            && pat
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_'))
}

fn detect_rust_if_let_ok_swallow(ctx: &RustLineCtx<'_>) -> Option<String> {
    let rest = ctx
        .code
        .strip_prefix("if let ")
        .or_else(|| ctx.code.strip_prefix("} else if let "))?;
    let rest = rest.trim_start().strip_prefix("Ok(")?;
    let (pat, after_pat) = rest.split_once(')')?;
    let pat = pat.trim();
    if pat != "()" && !is_rust_discard_binding(pat) {
        return None;
    }
    let after_eq = after_pat.trim_start().strip_prefix('=')?;
    let compact_tail: String = after_eq.chars().filter(|ch| !ch.is_whitespace()).collect();
    if compact_tail.ends_with("{}") && !compact_tail.contains("}else") {
        return Some(
            "Rust `if let Ok(...)` with empty body silently discards errors without explanation"
                .into(),
        );
    }
    if compact_tail.ends_with('{') && rust_if_let_body_is_silent_without_else(ctx.lines, ctx.index)
    {
        return Some(
            "Rust `if let Ok(...)` with empty body silently discards errors without explanation"
                .into(),
        );
    }
    None
}

fn rust_if_let_body_is_silent_without_else(lines: &[&str], index: usize) -> bool {
    for line in lines.iter().skip(index + 1).take(6) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "}" {
            return true;
        }
        if trimmed.starts_with("} else") {
            return false;
        }
        if trimmed.starts_with("//") || trimmed.starts_with("/*") {
            if is_substantive_comment(trimmed) {
                return false;
            }
            continue;
        }
        return false;
    }
    false
}

fn detect_rust_dot_ok_statement(ctx: &RustLineCtx<'_>) -> Option<String> {
    let expr = ctx
        .code
        .strip_prefix("let _ =")
        .map(str::trim)
        .unwrap_or(ctx.code);
    let expr = expr.strip_suffix(';')?.trim();
    let before_ok = expr.strip_suffix(".ok()")?.trim();
    if before_ok.is_empty() || is_non_discard_binding_statement(ctx.code) {
        return None;
    }
    let callee_base = before_ok.strip_suffix(".await").unwrap_or(before_ok).trim();
    let callee = if callee_base.ends_with(')')
        && let Some(open_idx) = find_outer_call_open_paren(callee_base)
    {
        callee_base[..open_idx].trim()
    } else {
        callee_base
    };
    if inside_rust_drop_impl(ctx.lines, ctx.index) || is_benign_rust_discard_expr(callee) {
        return None;
    }
    Some("Rust statement `.ok();` silently discards a Result error without explanation".into())
}

fn is_non_discard_binding_statement(trimmed: &str) -> bool {
    if trimmed.starts_with("let _ =") {
        return false;
    }
    trimmed.starts_with("let ")
        || trimmed.starts_with("return ")
        || trimmed.starts_with("const ")
        || trimmed.starts_with("static ")
        || trimmed.contains(" = ")
}

fn detect_rust_let_underscore_call(ctx: &RustLineCtx<'_>) -> Option<String> {
    let rhs = ctx.code.strip_prefix("let _ =")?.trim();
    let rhs = rhs.strip_suffix(';')?.trim();
    if rhs.is_empty() || rhs.ends_with('?') || rhs.starts_with('(') {
        return None;
    }
    let call_expr = rhs.strip_suffix(".await").unwrap_or(rhs).trim();
    if !call_expr.ends_with(')') || !call_expr.contains('(') {
        return None;
    }
    let open_idx = find_outer_call_open_paren(call_expr)?;
    let callee = call_expr[..open_idx].trim();
    if callee.is_empty() || callee.ends_with('!') {
        return None;
    }
    if inside_rust_drop_impl(ctx.lines, ctx.index) || is_benign_rust_discard_expr(callee) {
        return None;
    }
    Some(format!(
        "Rust `let _ = ...;` silently discards the return value/error of `{callee}(...)` without explanation"
    ))
}

fn find_outer_call_open_paren(call_expr: &str) -> Option<usize> {
    let bytes = call_expr.as_bytes();
    let mut depth = 0usize;
    for idx in (0..bytes.len()).rev() {
        match bytes[idx] {
            b')' => depth += 1,
            b'(' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

fn inside_rust_drop_impl(lines: &[&str], index: usize) -> bool {
    for line in lines[..index].iter().rev().take(35) {
        let trimmed = line.trim();
        if trimmed.starts_with("fn drop(") || trimmed.starts_with("fn drop ") {
            return true;
        }
        if trimmed.starts_with("fn ")
            || trimmed.starts_with("pub fn ")
            || trimmed.starts_with("pub(")
        {
            return false;
        }
    }
    false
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

fn line_has_substantive_comment(raw_line: &str) -> bool {
    if let Some((_, comment)) = raw_line.split_once("//")
        && is_substantive_comment(comment)
    {
        return true;
    }
    if let Some((_, rest)) = raw_line.split_once("/*") {
        let comment = rest.split("*/").next().unwrap_or(rest);
        if is_substantive_comment(comment) {
            return true;
        }
    }
    false
}

fn rust_braced_arm_is_silent(lines: &[&str], index: usize) -> bool {
    for line in lines.iter().skip(index + 1).take(6) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "}" || trimmed == "}," {
            return true;
        }
        if trimmed.starts_with("//") || trimmed.starts_with("/*") {
            if is_substantive_comment(trimmed) {
                return false;
            }
            continue;
        }
        return false;
    }
    false
}
