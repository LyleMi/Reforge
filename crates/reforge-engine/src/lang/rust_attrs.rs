use tree_sitter::Node;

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
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        prev = sibling.prev_sibling();
    }
    attributes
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
}
