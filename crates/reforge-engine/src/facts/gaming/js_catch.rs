use tree_sitter::Node;

use crate::lang::{
    LanguageFamily, child_by_kind, first_non_comment_named_child, is_comment_node_kind,
    node_trimmed_text, unary_op_and_operand, unwrap_argument_wrapper,
};

use super::{
    GamingFinding, GamingKind, is_substantive_comment_node, push_gaming,
    subtree_has_substantive_comment,
};

pub(super) fn visit_catch_node(
    node: Node<'_>,
    source: &str,
    path: &str,
    family: LanguageFamily,
    out: &mut Vec<GamingFinding>,
) {
    if node.kind() == "catch_clause"
        && let Some(msg) = classify_catch(node, source, family)
    {
        push_gaming(
            out,
            GamingKind::SilentSwallow,
            path,
            node.start_position().row + 1,
            msg,
        );
    }
}

fn classify_catch(catch_node: Node<'_>, source: &str, family: LanguageFamily) -> Option<String> {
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
    } else if stmts.len() == 1 && family == LanguageFamily::JavaScriptTypeScript {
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
            if is_substantive_comment_node(sib, source) {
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
    let expr = unwrap_argument_wrapper(first_non_comment_named_child(stmt)?);
    let norm = node_trimmed_text(stmt, source)?
        .trim_end_matches(';')
        .trim();
    let is_undef = expr.kind() == "undefined"
        || (expr.kind() == "identifier" && node_trimmed_text(expr, source) == Some("undefined"));
    let is_void_noop = expr.kind() == "unary_expression"
        && unary_op_and_operand(expr, source).is_some_and(|(op, arg)| {
            if op.trim() != "void" {
                return false;
            }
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
        });
    (is_undef || is_void_noop)
        .then(|| format!("catch block silently discards error with no-op `{norm}`"))
}
