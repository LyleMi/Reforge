use tree_sitter::Node;

use crate::index::ParsedSourceFile;
use crate::lang::{comment_body, is_comment_node_kind};

use super::multi_lang::is_substantive_comment;
use super::{GamingFinding, GamingKind, push_gaming};

pub(super) fn extract_js_silent_swallows(
    path: &str,
    parsed: &ParsedSourceFile,
    out: &mut Vec<GamingFinding>,
) {
    let source = parsed.file.source.as_ref();
    walk_js_catches(parsed.tree.root_node(), source, path, out);
}

fn walk_js_catches(node: Node<'_>, source: &str, path: &str, out: &mut Vec<GamingFinding>) {
    if node.kind() == "catch_clause"
        && let Some(msg) = classify_catch_node(node, source)
    {
        push_gaming(
            out,
            GamingKind::SilentSwallow,
            path,
            node.start_position().row + 1,
            msg,
        );
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk_js_catches(child, source, path, out);
    }
}

fn classify_catch_node(catch_node: Node<'_>, source: &str) -> Option<String> {
    let body = catch_node.child_by_field_name("body")?;
    let mut statements = Vec::new();
    let mut cursor = body.walk();
    for child in body.children(&mut cursor) {
        if is_comment_node_kind(child.kind()) {
            if let Ok(raw) = child.utf8_text(source.as_bytes())
                && is_substantive_comment(&comment_body(raw))
            {
                return None;
            }
            continue;
        }
        if !child.is_named() || child.kind() == "empty_statement" {
            continue;
        }
        statements.push(child);
    }

    if statements.is_empty() {
        return Some(
            "empty catch block silently swallows errors without handling or substantive comment"
                .to_string(),
        );
    }
    if statements.len() == 1
        && let Ok(text) = statements[0].utf8_text(source.as_bytes())
    {
        let normalized = text.trim().trim_end_matches(';').trim();
        if normalized.starts_with("void ") || normalized == "undefined" {
            return Some(format!(
                "catch block silently discards error with no-op `{normalized}`"
            ));
        }
    }
    None
}
