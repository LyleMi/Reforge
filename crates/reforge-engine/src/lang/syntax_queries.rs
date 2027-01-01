//! Pure Tree-sitter AST query helpers for symbol spans and comment/string stripping
//! (top-level consumer inside `crate::lang`).

use std::ops::Range;

use tree_sitter::{Node, Tree};

use super::ast::{collect_comment_nodes_in, is_comment_node_kind};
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
    collect_comment_nodes_in(tree.root_node())
}

fn strip_lean_block_open(text: &str) -> Option<&str> {
    text.strip_prefix("/--")
        .or_else(|| text.strip_prefix("/-!"))
        .or_else(|| text.strip_prefix("/-"))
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
    if let Some(inner) = strip_lean_block_open(trimmed).and_then(|rest| rest.strip_suffix("-/")) {
        return inner.trim().to_string();
    }
    for prefix in ["///", "//!", "//", "--", "#"] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest.trim().to_string();
        }
    }
    trimmed.to_string()
}

pub(crate) fn clean_block_comment_line(line: &str, is_c_block: bool) -> String {
    let trimmed = line.trim();
    let stripped = if is_c_block {
        let without_open = trimmed.strip_prefix("/*").unwrap_or(trimmed).trim_start();
        let without_close = without_open
            .strip_suffix("*/")
            .unwrap_or(without_open)
            .trim_end();
        without_close.trim_start_matches('*').trim()
    } else {
        let without_open = strip_lean_block_open(trimmed)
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
pub(crate) fn strip_comments_and_strings_in_tree(
    tree: &Tree,
    spec: &LanguageSpec,
    source: &str,
) -> String {
    let mut ranges = Vec::new();
    collect_comment_and_string_ranges(tree.root_node(), spec, &mut ranges);
    blank_byte_ranges(source, &ranges)
}

fn collect_comment_and_string_ranges(
    node: Node<'_>,
    spec: &LanguageSpec,
    out: &mut Vec<Range<usize>>,
) {
    let kind = node.kind();
    if is_comment_node_kind(kind) || (node.is_named() && is_char_literal_kind(kind)) {
        out.push(node.byte_range());
        return;
    }
    if node.is_named() && is_string_literal_kind(kind) {
        if spec.can_contain_interpolation(kind) {
            collect_interpolated_string_ranges(node, spec, out);
        } else {
            out.push(node.byte_range());
        }
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_comment_and_string_ranges(child, spec, out);
    }
}

/// Collect blankable ranges inside a string literal in a single post-order pass.
/// Returns `true` when the subtree contained at least one interpolation node.
fn collect_interpolated_string_ranges(
    node: Node<'_>,
    spec: &LanguageSpec,
    out: &mut Vec<Range<usize>>,
) -> bool {
    let saved_len = out.len();
    let mut has_interpolation = false;
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if spec.is_interpolation_node_kind(child.kind()) {
            has_interpolation = true;
            collect_comment_and_string_ranges(child, spec, out);
        } else if child.named_child_count() > 0 {
            has_interpolation |= collect_interpolated_string_ranges(child, spec, out);
        } else {
            out.push(child.byte_range());
        }
    }
    if !has_interpolation {
        out.truncate(saved_len);
        out.push(node.byte_range());
    }
    has_interpolation
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::LanguageFamily;

    fn parse_and_strip(
        language: tree_sitter::Language,
        family: LanguageFamily,
        source: &str,
    ) -> String {
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&language).unwrap();
        let tree = parser.parse(source, None).unwrap();
        strip_comments_and_strings_in_tree(&tree, family.spec(), source)
    }

    #[test]
    fn preserves_executable_code_inside_interpolated_strings_while_blanking_literal_text() {
        let ts = "const s = `prefix ${test.skip(\"a\", () => {})} suffix`;\nconst plain = `test.skip(\"b\")`;\n";
        let ts_stripped = parse_and_strip(
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            LanguageFamily::JavaScriptTypeScript,
            ts,
        );
        assert_eq!(ts_stripped.len(), ts.len());
        assert!(ts_stripped.contains("test.skip("), "{ts_stripped}");
        assert!(!ts_stripped.contains("prefix"), "{ts_stripped}");
        assert!(!ts_stripped.contains("suffix"), "{ts_stripped}");
        assert!(!ts_stripped.contains("\"a\""), "{ts_stripped}");
        assert!(!ts_stripped.contains("\"b\""), "{ts_stripped}");
        assert_eq!(
            ts_stripped.matches("test.skip(").count(),
            1,
            "{ts_stripped}"
        );

        let py = "x = f\"prefix {pytest.skip('reason')} suffix\"\ny = f\"pytest.skip('plain')\"\n";
        let py_stripped = parse_and_strip(
            tree_sitter_python::LANGUAGE.into(),
            LanguageFamily::Python,
            py,
        );
        assert_eq!(py_stripped.len(), py.len());
        assert!(py_stripped.contains("pytest.skip("), "{py_stripped}");
        assert!(!py_stripped.contains("prefix"), "{py_stripped}");
        assert!(!py_stripped.contains("reason"), "{py_stripped}");
        assert_eq!(
            py_stripped.matches("pytest.skip(").count(),
            1,
            "{py_stripped}"
        );

        let cs = "class T { string S() => $\"prefix {Run(\"inner\")} suffix\"; }\n";
        let cs_stripped = parse_and_strip(
            tree_sitter_c_sharp::LANGUAGE.into(),
            LanguageFamily::CSharp,
            cs,
        );
        assert_eq!(cs_stripped.len(), cs.len());
        assert!(cs_stripped.contains("Run("), "{cs_stripped}");
        assert!(!cs_stripped.contains("prefix"), "{cs_stripped}");
        assert!(!cs_stripped.contains("inner"), "{cs_stripped}");

        let nested_ts = "const s = `outer ${`inner ${call(\"secret\")}`}`;\n";
        let nested_stripped = parse_and_strip(
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            LanguageFamily::JavaScriptTypeScript,
            nested_ts,
        );
        assert_eq!(nested_stripped.len(), nested_ts.len());
        assert!(nested_stripped.contains("call("), "{nested_stripped}");
        assert!(!nested_stripped.contains("outer"), "{nested_stripped}");
        assert!(!nested_stripped.contains("inner"), "{nested_stripped}");
        assert!(!nested_stripped.contains("secret"), "{nested_stripped}");
    }
}
