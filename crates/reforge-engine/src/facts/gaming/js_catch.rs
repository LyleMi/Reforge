use tree_sitter::Node;

use crate::index::ParsedSourceFile;
use crate::lang::{
    LanguageFamily, child_by_kind, comment_body, is_comment_node_kind, unwrap_argument_wrapper,
};

use super::{
    GamingFinding, GamingKind, is_substantive_comment, push_gaming, subtree_has_substantive_comment,
};

pub(super) fn extract_js_silent_swallows(
    path: &str,
    parsed: &ParsedSourceFile,
    out: &mut Vec<GamingFinding>,
) {
    walk_js_catches(
        parsed.tree.root_node(),
        parsed.file.source.as_ref(),
        path,
        out,
    );
}

fn walk_js_catches(node: Node<'_>, source: &str, path: &str, out: &mut Vec<GamingFinding>) {
    if node.kind() == "catch_clause"
        && let Some(msg) = classify_catch(node, source)
    {
        push_gaming(
            out,
            GamingKind::SilentSwallow,
            path,
            node.start_position().row + 1,
            msg,
        );
    }
    let mut c = node.walk();
    for ch in node.named_children(&mut c) {
        walk_js_catches(ch, source, path, out);
    }
}

fn classify_catch(catch_node: Node<'_>, source: &str) -> Option<String> {
    let body = catch_node
        .child_by_field_name("body")
        .or_else(|| child_by_kind(catch_node, "block"))?;
    let mut c = body.walk();
    let stmts: Vec<_> = body
        .children(&mut c)
        .filter(|ch| {
            ch.is_named() && !is_comment_node_kind(ch.kind()) && ch.kind() != "empty_statement"
        })
        .collect();
    let msg = if stmts.is_empty() {
        Some(
            "empty catch block silently swallows errors without handling or substantive comment"
                .into(),
        )
    } else if stmts.len() == 1 {
        check_noop_catch_stmt(stmts[0], source)
    } else {
        None
    }?;
    if subtree_has_substantive_comment(catch_node, source)
        || has_trailing_comment(catch_node, source)
    {
        return None;
    }
    Some(msg)
}

fn has_trailing_comment(catch_node: Node<'_>, source: &str) -> bool {
    let row = catch_node.end_position().row;
    let check_siblings = |node: Node<'_>| {
        let mut next = node.next_sibling();
        while let Some(sib) = next {
            if sib.start_position().row != row {
                break;
            }
            if is_comment_node_kind(sib.kind())
                && sib
                    .utf8_text(source.as_bytes())
                    .ok()
                    .is_some_and(|raw| is_substantive_comment(&comment_body(raw)))
            {
                return true;
            }
            next = sib.next_sibling();
        }
        false
    };
    check_siblings(catch_node)
        || (catch_node.next_sibling().is_none()
            && catch_node
                .parent()
                .filter(|p| p.kind() == "try_statement")
                .is_some_and(check_siblings))
}

fn check_noop_catch_stmt(stmt: Node<'_>, source: &str) -> Option<String> {
    if stmt.kind() != "expression_statement" {
        return None;
    }
    let mut c = stmt.walk();
    let expr = unwrap_argument_wrapper(
        stmt.named_children(&mut c)
            .find(|ch| !is_comment_node_kind(ch.kind()))?,
    );
    let norm = stmt
        .utf8_text(source.as_bytes())
        .ok()?
        .trim()
        .trim_end_matches(';')
        .trim();
    let is_undef = expr.kind() == "undefined"
        || (expr.kind() == "identifier"
            && expr.utf8_text(source.as_bytes()).ok().map(str::trim) == Some("undefined"));
    let is_void_noop = expr.kind() == "unary_expression" && {
        let is_void = expr
            .child_by_field_name("operator")
            .and_then(|o| o.utf8_text(source.as_bytes()).ok())
            .map(str::trim)
            == Some("void")
            || {
                let mut uc = expr.walk();
                expr.children(&mut uc).any(|ch| {
                    !ch.is_named()
                        && ch.utf8_text(source.as_bytes()).ok().map(str::trim) == Some("void")
                })
            };
        is_void
            && expr
                .child_by_field_name("argument")
                .or_else(|| expr.named_child(0))
                .is_some_and(|arg| {
                    let inner = unwrap_argument_wrapper(arg);
                    matches!(
                        inner.kind(),
                        "identifier"
                            | "undefined"
                            | "null"
                            | "true"
                            | "false"
                            | "number"
                            | "string"
                            | "this"
                    ) || (inner.kind() == "template_string"
                        && !LanguageFamily::JavaScriptTypeScript
                            .spec()
                            .has_interpolation_child(inner))
                })
    };
    (is_undef || is_void_noop)
        .then(|| format!("catch block silently discards error with no-op `{norm}`"))
}
