use tree_sitter::{Node, Tree};

use super::ast::{child_by_kind, is_comment_node_kind};

pub(crate) fn is_rust_inline_test_module(node: Node<'_>, source: &str) -> bool {
    node.kind() == "mod_item" && has_rust_cfg_test_attribute(node, source)
}

pub(crate) fn has_rust_cfg_test_attribute(node: Node<'_>, source: &str) -> bool {
    rust_attributes_before(node, source)
        .into_iter()
        .any(|attribute| is_rust_cfg_test_attribute(&attribute))
}

pub(crate) fn rust_attributes_before(node: Node<'_>, source: &str) -> Vec<String> {
    let mut attributes = Vec::new();
    let mut prev = node.prev_sibling();
    while let Some(sibling) = prev {
        match sibling.kind() {
            "attribute_item" => {
                if let Ok(text) = sibling.utf8_text(source.as_bytes()) {
                    attributes.push(text.to_string());
                }
            }
            kind if is_comment_node_kind(kind) => {}
            _ => break,
        }
        prev = sibling.prev_sibling();
    }
    attributes
}

/// Returns `true` when a Rust attribute string marks a test item
/// (`#[test]`, `#[*::test]`, `#[rstest]`, `#[proptest]`), rejecting
/// key-value forms like `#[attr = foo::test]`.
pub(crate) fn is_rust_test_attribute(attribute: &str) -> bool {
    let compact: String = attribute.chars().filter(|ch| !ch.is_whitespace()).collect();
    let Some(inner) = compact
        .strip_prefix("#[")
        .and_then(|value| value.strip_suffix(']'))
    else {
        return false;
    };
    let head = inner.split(['(', '=']).next().unwrap_or(inner);
    if inner.as_bytes().get(head.len()) == Some(&b'=') {
        return false;
    }
    matches!(
        head,
        "test" | "rstest" | "rstest::rstest" | "proptest" | "proptest::proptest"
    ) || head.ends_with("::test")
}

fn is_rust_cfg_test_attribute(attribute: &str) -> bool {
    let compact = attribute
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect::<String>();
    let Some(inner) = compact
        .strip_prefix("#[cfg(")
        .and_then(|value| value.strip_suffix(")]"))
    else {
        return false;
    };
    cfg_predicate_mentions_positive_test(inner)
}

fn cfg_predicate_mentions_positive_test(expr: &str) -> bool {
    let expr = expr.trim_matches(',');
    if expr == "test" {
        return true;
    }
    if expr.starts_with("not(") && expr.ends_with(')') {
        return false;
    }
    if let Some(inner) = expr
        .strip_prefix("all(")
        .or_else(|| expr.strip_prefix("any("))
        .and_then(|value| value.strip_suffix(')'))
    {
        return split_top_level_cfg_args(inner)
            .into_iter()
            .any(cfg_predicate_mentions_positive_test);
    }
    false
}

#[derive(Clone, Copy)]
enum QuoteState {
    Normal,
    Quoted,
    Escaped,
}

fn split_top_level_cfg_args(input: &str) -> Vec<&str> {
    let mut args = Vec::new();
    let mut depth: usize = 0;
    let mut state = QuoteState::Normal;
    let mut start: usize = 0;

    for (index, ch) in input.char_indices() {
        match (state, ch) {
            (QuoteState::Escaped, _) => state = QuoteState::Quoted,
            (QuoteState::Quoted, '\\') => state = QuoteState::Escaped,
            (QuoteState::Quoted, '"') => state = QuoteState::Normal,
            (QuoteState::Normal, '"') => state = QuoteState::Quoted,
            (QuoteState::Normal, '(') => depth += 1,
            (QuoteState::Normal, ')') => depth = depth.saturating_sub(1),
            (QuoteState::Normal, ',') if depth == 0 => {
                if start < index {
                    args.push(&input[start..index]);
                }
                start = index + 1;
            }
            _ => {}
        }
    }
    if start < input.len() {
        args.push(&input[start..]);
    }
    args
}

/// 1-based inclusive `(start_line, end_line)` spans of inline Rust test items
/// (`#[cfg(test)]`, `#[cfg(all(test, ...))]`, `#[test]`, `*::test`, `#[rstest]`,
/// `#[proptest]` on `mod_item` / `function_item`).
pub(crate) fn inline_rust_test_spans_in_tree(tree: &Tree, source: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    collect_rust_test_spans(tree.root_node(), source, &mut spans);
    spans
}

fn collect_rust_test_spans(node: Node<'_>, source: &str, out: &mut Vec<(usize, usize)>) {
    if matches!(node.kind(), "mod_item" | "function_item")
        && let Some(start_line) = rust_test_item_start_line(node, source)
    {
        let end_line = node.end_position().row + 1;
        out.push((start_line, end_line));
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_rust_test_spans(child, source, out);
    }
}

fn rust_test_item_start_line(node: Node<'_>, source: &str) -> Option<usize> {
    let mut earliest_attr: Option<usize> = None;
    let mut saw_test_attr = has_rust_cfg_test_attribute(node, source);
    let mut prev = node.prev_sibling();
    while let Some(sibling) = prev {
        match sibling.kind() {
            "attribute_item" => {
                let row = sibling.start_position().row + 1;
                earliest_attr = Some(earliest_attr.map_or(row, |cur| cur.min(row)));
                if !saw_test_attr
                    && let Ok(text) = sibling.utf8_text(source.as_bytes())
                    && is_rust_test_attribute(text)
                {
                    saw_test_attr = true;
                }
            }
            kind if is_comment_node_kind(kind) => {}
            _ => break,
        }
        prev = sibling.prev_sibling();
    }
    saw_test_attr.then(|| earliest_attr.unwrap_or_else(|| node.start_position().row + 1))
}

/// Check whether a parsed stub tree for a Rust line declares a test attribute.
pub(crate) fn is_rust_test_attribute_in_tree(tree: &Tree, snippet: &str) -> bool {
    let root = tree.root_node();
    let mut cursor = root.walk();
    for child in root.named_children(&mut cursor) {
        if matches!(child.kind(), "mod_item" | "function_item")
            && rust_test_item_start_line(child, snippet).is_some()
        {
            return true;
        }
        if child.kind() == "attribute_item"
            && let Ok(text) = child.utf8_text(snippet.as_bytes())
            && is_rust_test_attribute(text)
        {
            return true;
        }
        if child.kind() == "ERROR"
            && child_by_kind(child, "attribute_item")
                .and_then(|attr| attr.utf8_text(snippet.as_bytes()).ok())
                .is_some_and(is_rust_test_attribute)
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_attributes_before_crosses_comments_and_handles_cfg_not() {
        let source = r#"
#[cfg(test)]
// unit test module
/* block comment */
#[allow(dead_code)]
mod tests {}

#[cfg(not(test))]
mod prod_not_test {}

#[cfg(not(any(test, debug_assertions)))]
mod prod_not_any {}

#[cfg(all(unix, not(test)))]
mod prod_all_not {}

#[cfg(all(not(windows), test))]
mod unix_tests {}
"#;
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        let tree = parser.parse(source, None).unwrap();
        let mut cursor = tree.root_node().walk();
        let mods = tree
            .root_node()
            .named_children(&mut cursor)
            .filter(|node| node.kind() == "mod_item")
            .map(|node| {
                let name = node
                    .child_by_field_name("name")
                    .unwrap()
                    .utf8_text(source.as_bytes())
                    .unwrap()
                    .to_string();
                (name, has_rust_cfg_test_attribute(node, source))
            })
            .collect::<Vec<_>>();

        assert_eq!(
            mods,
            vec![
                ("tests".into(), true),
                ("prod_not_test".into(), false),
                ("prod_not_any".into(), false),
                ("prod_all_not".into(), false),
                ("unix_tests".into(), true),
            ]
        );
    }

    #[test]
    fn matches_rust_test_attributes_and_rejects_key_value_forms() {
        for attr in [
            "#[test]",
            "#[ test ]",
            "#[tokio::test]",
            "#[tokio::test(flavor = \"multi_thread\")]",
            "#[async_std::test]",
            "#[rstest]",
            "#[rstest::rstest(x => [1, 2])]",
            "#[proptest]",
            "#[proptest::proptest]",
        ] {
            assert!(is_rust_test_attribute(attr), "expected match for {attr}");
        }
        for attr in [
            "#[attr = foo::test]",
            "#[test = \"foo\"]",
            "#[doc = \"tokio::test\"]",
            "#[cfg(test)]",
            "#[cfg(not(test))]",
            "#[allow(dead_code)]",
        ] {
            assert!(
                !is_rust_test_attribute(attr),
                "expected no match for {attr}"
            );
        }
    }
}
