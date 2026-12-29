//! Pure Tree-sitter AST query helpers for symbol spans and comment/string stripping
//! (top-level consumer inside `crate::lang`).

use std::ops::Range;

use tree_sitter::{Node, Tree};

use super::ast::is_comment_node_kind;
use super::literals::blank_byte_ranges;
use super::node_kinds::{ATTRIBUTE_ANNOTATION_KINDS, is_char_literal_kind, is_string_literal_kind};
use super::specs::LanguageSpec;

/// 1-based inclusive line count of the callable or type declaration starting at
/// `start_line` (accounting for leading attributes/decorators).
pub(crate) fn symbol_line_span_in_tree(
    tree: &Tree,
    spec: &LanguageSpec,
    start_line: usize,
) -> Option<usize> {
    if start_line == 0 {
        return None;
    }
    let mut best_primary = None;
    let mut best_fallback = None;
    walk_symbol_span(
        tree.root_node(),
        spec,
        start_line,
        &mut best_primary,
        &mut best_fallback,
    );
    best_primary.or(best_fallback)
}

fn walk_symbol_span(
    node: Node<'_>,
    spec: &LanguageSpec,
    start_line: usize,
    best_primary: &mut Option<usize>,
    best_fallback: &mut Option<usize>,
) {
    let node_start = node.start_position().row + 1;
    let node_end = node.end_position().row + 1;

    if spec.is_callable_or_type_kind(node.kind()) {
        let effective_start = leading_declaration_start_line(node, node_start);
        if start_line >= effective_start && start_line <= node_start {
            let span = node_end.saturating_sub(start_line) + 1;
            update_max(best_primary, span);
        }
    } else if node.parent().is_some() && node.is_named() && node_start == start_line {
        let span = node_end.saturating_sub(start_line) + 1;
        if span > 1 {
            update_max(best_fallback, span);
        }
    }

    if node_end < start_line {
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk_symbol_span(child, spec, start_line, best_primary, best_fallback);
    }
}

fn leading_declaration_start_line(node: Node<'_>, node_start: usize) -> usize {
    let mut earliest = node_start;
    let mut prev = node.prev_sibling();
    while let Some(sibling) = prev {
        if ATTRIBUTE_ANNOTATION_KINDS.contains(&sibling.kind()) {
            earliest = earliest.min(sibling.start_position().row + 1);
        } else if !is_comment_node_kind(sibling.kind()) {
            break;
        }
        prev = sibling.prev_sibling();
    }
    if let Some(parent) = node.parent()
        && matches!(parent.kind(), "decorated_definition" | "export_statement")
    {
        earliest = earliest.min(parent.start_position().row + 1);
    }
    earliest
}

fn update_max(slot: &mut Option<usize>, candidate: usize) {
    *slot = Some(slot.map_or(candidate, |prev| prev.max(candidate)));
}

/// Collect all Tree-sitter comment nodes in source order.
pub(crate) fn collect_comment_nodes(tree: &Tree) -> Vec<Node<'_>> {
    let mut nodes = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if is_comment_node_kind(node.kind()) {
            nodes.push(node);
            continue;
        }
        let mut cursor = node.walk();
        let children: Vec<_> = node.children(&mut cursor).collect();
        stack.extend(children.into_iter().rev());
    }
    nodes
}

/// Strip leading/trailing comment delimiters from a raw Tree-sitter comment node text.
pub(crate) fn comment_body(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(inner) = trimmed
        .strip_prefix("/*")
        .and_then(|rest| rest.strip_suffix("*/"))
    {
        return inner
            .lines()
            .map(|line| line.trim().trim_start_matches('*').trim())
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
    }
    if let Some(inner) = trimmed
        .strip_prefix("/--")
        .or_else(|| trimmed.strip_prefix("/-!"))
        .or_else(|| trimmed.strip_prefix("/-"))
        .and_then(|rest| rest.strip_suffix("-/"))
    {
        return inner.trim().to_string();
    }
    for prefix in ["///", "//!", "//", "--", "#"] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest.trim().to_string();
        }
    }
    trimmed.to_string()
}

fn clean_block_comment_line(line: &str, is_c_block: bool) -> String {
    let trimmed = line.trim();
    let stripped = if is_c_block {
        let without_open = trimmed.strip_prefix("/*").unwrap_or(trimmed).trim_start();
        let without_close = without_open
            .strip_suffix("*/")
            .unwrap_or(without_open)
            .trim_end();
        without_close.trim_start_matches('*').trim()
    } else {
        let without_open = trimmed
            .strip_prefix("/--")
            .or_else(|| trimmed.strip_prefix("/-!"))
            .or_else(|| trimmed.strip_prefix("/-"))
            .unwrap_or(trimmed)
            .trim_start();
        without_open
            .strip_suffix("-/")
            .unwrap_or(without_open)
            .trim()
    };
    stripped.to_string()
}

/// Extract `(1-based line, comment text)` pairs from a parsed Tree-sitter tree.
pub(crate) fn extract_comment_lines_in_tree(tree: &Tree, source: &str) -> Vec<(usize, String)> {
    let mut lines = Vec::new();
    for node in collect_comment_nodes(tree) {
        let Ok(raw) = node.utf8_text(source.as_bytes()) else {
            continue;
        };
        let start_line = node.start_position().row + 1;
        let trimmed = raw.trim();
        let is_c_block = trimmed.starts_with("/*");
        let is_lean_block = trimmed.starts_with("/-");
        for (offset, line) in raw.lines().enumerate() {
            let text = if is_c_block || is_lean_block {
                clean_block_comment_line(line, is_c_block)
            } else {
                comment_body(line)
            };
            if !text.is_empty() {
                lines.push((start_line + offset, text));
            }
        }
    }
    lines
}

/// Replace all Tree-sitter comment nodes with spaces while preserving line endings.
pub(crate) fn strip_comments_in_tree(tree: &Tree, source: &str) -> String {
    let ranges: Vec<Range<usize>> = collect_comment_nodes(tree)
        .into_iter()
        .map(|node| node.byte_range())
        .collect();
    blank_byte_ranges(source, &ranges)
}

/// Replace all Tree-sitter comment and string-literal nodes with spaces while
/// preserving line endings.
pub(crate) fn strip_comments_and_strings_in_tree(tree: &Tree, source: &str) -> String {
    let mut ranges = Vec::new();
    collect_comment_and_string_ranges(tree.root_node(), &mut ranges);
    blank_byte_ranges(source, &ranges)
}

fn collect_comment_and_string_ranges(node: Node<'_>, out: &mut Vec<Range<usize>>) {
    let kind = node.kind();
    if is_comment_node_kind(kind) || is_string_literal_kind(kind) || is_char_literal_kind(kind) {
        out.push(node.byte_range());
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_comment_and_string_ranges(child, out);
    }
}
