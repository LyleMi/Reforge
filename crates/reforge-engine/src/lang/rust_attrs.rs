use tree_sitter::{Node, Tree};

use super::ast::is_comment_node_kind;

pub(crate) fn preceding_rust_attributes(node: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    std::iter::successors(node.prev_sibling(), |s| s.prev_sibling())
        .take_while(|s| s.kind() == "attribute_item" || is_comment_node_kind(s.kind()))
        .filter(|s| s.kind() == "attribute_item")
}

pub(crate) fn has_rust_inline_test_attribute(node: Node<'_>, source: &str) -> bool {
    preceding_rust_attributes(node).any(|attr| {
        is_rust_cfg_test_attribute_node(attr, source) || is_rust_test_attribute_node(attr, source)
    })
}

/// Extract `(path_node, optional_paren_inner_tokens)` from an outer or inner Rust attribute.
pub(crate) fn rust_attribute_name_and_args<'tree>(
    attr_item: Node<'tree>,
) -> Option<(Node<'tree>, Option<Vec<Node<'tree>>>)> {
    if !matches!(attr_item.kind(), "attribute_item" | "inner_attribute_item")
        || attr_item.has_error()
    {
        return None;
    }
    let mut cursor = attr_item.walk();
    let attr = attr_item
        .named_children(&mut cursor)
        .find(|child| child.kind() == "attribute")?;
    let children = non_comment_children(attr);
    let &path = children.first()?;
    match children.len() {
        1 => Some((path, None)),
        2 => Some((path, Some(paren_token_tree_inner(children[1])?))),
        _ => None,
    }
}

fn is_rust_test_attribute_node(attr_item: Node<'_>, source: &str) -> bool {
    if attr_item.kind() != "attribute_item" {
        return false;
    }
    let Some((path, _)) = rust_attribute_name_and_args(attr_item) else {
        return false;
    };
    let mut segs = Vec::new();
    if !collect_path_segments(path, source, &mut segs) {
        return false;
    }
    match segs.as_slice() {
        [only] => matches!(*only, "test" | "rstest" | "proptest"),
        [first, last] => {
            *last == "test"
                || (*first == "rstest" && *last == "rstest")
                || (*first == "proptest" && *last == "proptest")
        }
        [.., last] => *last == "test",
        [] => false,
    }
}

fn cfg_attribute_inner_tokens<'tree>(
    attr_item: Node<'tree>,
    source: &str,
) -> Option<Vec<Node<'tree>>> {
    if attr_item.kind() != "attribute_item" {
        return None;
    }
    let (path, Some(inner)) = rust_attribute_name_and_args(attr_item)? else {
        return None;
    };
    (path.kind() == "identifier" && path.utf8_text(source.as_bytes()).ok() == Some("cfg"))
        .then_some(inner)
}

fn is_rust_cfg_test_attribute_node(attr_item: Node<'_>, source: &str) -> bool {
    cfg_attribute_inner_tokens(attr_item, source)
        .is_some_and(|inner| cfg_tokens_are_test_only(&inner, source))
}

fn non_comment_children<'tree>(node: Node<'tree>) -> Vec<Node<'tree>> {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .filter(|child| !is_comment_node_kind(child.kind()))
        .collect()
}

fn paren_token_tree_inner<'tree>(node: Node<'tree>) -> Option<Vec<Node<'tree>>> {
    if node.kind() != "token_tree" {
        return None;
    }
    let children = non_comment_children(node);
    (children.len() >= 2 && children.first()?.kind() == "(" && children.last()?.kind() == ")")
        .then(|| children[1..children.len() - 1].to_vec())
}

fn collect_path_segments<'a>(node: Node<'_>, source: &'a str, out: &mut Vec<&'a str>) -> bool {
    if node.is_error() || node.is_missing() {
        return false;
    }
    match node.kind() {
        "identifier" | "crate" | "self" | "super" => {
            let Ok(text) = node.utf8_text(source.as_bytes()) else {
                return false;
            };
            if text.is_empty() {
                return false;
            }
            out.push(text);
            true
        }
        "scoped_identifier" => {
            if let Some(prefix) = node.child_by_field_name("path")
                && !collect_path_segments(prefix, source, out)
            {
                return false;
            }
            node.child_by_field_name("name")
                .is_some_and(|name| collect_path_segments(name, source, out))
        }
        _ => false,
    }
}

fn cfg_call_parts<'tree, 'src>(
    tokens: &[Node<'tree>],
    source: &'src str,
) -> Option<(&'src str, Vec<Node<'tree>>)> {
    let [ident, args] = tokens else {
        return None;
    };
    if ident.kind() != "identifier" {
        return None;
    }
    Some((
        ident.utf8_text(source.as_bytes()).ok()?,
        paren_token_tree_inner(*args)?,
    ))
}

fn cfg_tokens_are_test_only(tokens: &[Node<'_>], source: &str) -> bool {
    if let [ident] = tokens {
        return ident.kind() == "identifier"
            && ident.utf8_text(source.as_bytes()).ok() == Some("test");
    }
    let Some((name, inner)) = cfg_call_parts(tokens, source) else {
        return false;
    };
    let mut args = inner
        .split(|n| n.kind() == ",")
        .filter(|arg| !arg.is_empty())
        .peekable();
    match name {
        "all" => args.any(|arg| cfg_tokens_are_test_only(arg, source)),
        "any" => args.peek().is_some() && args.all(|arg| cfg_tokens_are_test_only(arg, source)),
        _ => false,
    }
}

/// Classification of an inline Rust test item discovered in a source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RustTestItemKind {
    TestModule,
    TestFunction,
    CfgTestHelper,
}

/// 1-based inclusive line span and kind of an inline Rust test item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RustTestSpan {
    pub start_line: usize,
    pub end_line: usize,
    pub kind: RustTestItemKind,
}

pub(crate) fn inline_rust_test_items_in_tree(tree: &Tree, source: &str) -> Vec<RustTestSpan> {
    let mut items = Vec::new();
    collect_rust_tests(tree.root_node(), source, false, &mut items);
    items
}

pub(crate) fn inline_rust_test_spans_in_tree(tree: &Tree, source: &str) -> Vec<(usize, usize)> {
    inline_rust_test_items_in_tree(tree, source)
        .into_iter()
        .map(|item| (item.start_line, item.end_line))
        .collect()
}

pub(crate) fn rust_test_functions_in_tree(tree: &Tree, source: &str) -> Vec<RustTestSpan> {
    let mut items = Vec::new();
    collect_rust_tests(tree.root_node(), source, true, &mut items);
    items
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CfgTestEval {
    Active,
    Disabled,
    FeatureGated,
    Platform,
}

fn eval_cfg_tokens_for_tests(tokens: &[Node<'_>], source: &str) -> CfgTestEval {
    if let [token] = tokens {
        return match token.utf8_text(source.as_bytes()).ok() {
            Some("test" | "true") => CfgTestEval::Active,
            Some("false") => CfgTestEval::Disabled,
            Some("unix" | "windows" | "debug_assertions") => CfgTestEval::Platform,
            Some(name) if name.starts_with("target_") => CfgTestEval::Platform,
            _ => CfgTestEval::FeatureGated,
        };
    }
    if let [ident, eq, ..] = tokens
        && ident.kind() == "identifier"
        && eq.utf8_text(source.as_bytes()).ok() == Some("=")
    {
        return if ident.utf8_text(source.as_bytes()).ok() == Some("feature") {
            CfgTestEval::FeatureGated
        } else {
            CfgTestEval::Platform
        };
    }
    let Some((name, inner)) = cfg_call_parts(tokens, source) else {
        return CfgTestEval::Platform;
    };
    let evals: Vec<CfgTestEval> = inner
        .split(|n| n.kind() == ",")
        .filter(|arg| !arg.is_empty())
        .map(|arg| eval_cfg_tokens_for_tests(arg, source))
        .collect();
    match name {
        "not" => match evals.first().copied() {
            Some(CfgTestEval::Active) => CfgTestEval::Disabled,
            Some(CfgTestEval::Disabled) => CfgTestEval::Active,
            _ => CfgTestEval::Platform,
        },
        "all" => {
            if evals.is_empty() {
                CfgTestEval::Active
            } else if evals.contains(&CfgTestEval::Disabled) {
                CfgTestEval::Disabled
            } else if evals.contains(&CfgTestEval::FeatureGated) {
                CfgTestEval::FeatureGated
            } else if evals.contains(&CfgTestEval::Active) {
                CfgTestEval::Active
            } else {
                CfgTestEval::Platform
            }
        }
        "any" => {
            if evals.is_empty() || evals.iter().all(|e| *e == CfgTestEval::Disabled) {
                CfgTestEval::Disabled
            } else if evals.contains(&CfgTestEval::Active) {
                CfgTestEval::Active
            } else if evals
                .iter()
                .all(|e| matches!(e, CfgTestEval::Disabled | CfgTestEval::FeatureGated))
            {
                CfgTestEval::FeatureGated
            } else {
                CfgTestEval::Platform
            }
        }
        _ => CfgTestEval::Platform,
    }
}

fn has_disabling_rust_cfg_attribute(node: Node<'_>, source: &str) -> bool {
    preceding_rust_attributes(node).any(|attr| {
        cfg_attribute_inner_tokens(attr, source).is_some_and(|inner| {
            matches!(
                eval_cfg_tokens_for_tests(&inner, source),
                CfgTestEval::Disabled | CfgTestEval::FeatureGated
            )
        })
    })
}

fn collect_rust_tests(
    node: Node<'_>,
    source: &str,
    functions_only: bool,
    out: &mut Vec<RustTestSpan>,
) {
    let is_item = matches!(node.kind(), "mod_item" | "function_item");
    if is_item && has_disabling_rust_cfg_attribute(node, source) {
        return;
    }
    if is_item
        && let Some((start_line, kind)) = rust_test_item_info(node, source)
        && (!functions_only || kind == RustTestItemKind::TestFunction)
    {
        out.push(RustTestSpan {
            start_line,
            end_line: node.end_position().row + 1,
            kind,
        });
        if !functions_only {
            return;
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_rust_tests(child, source, functions_only, out);
    }
}

fn rust_test_item_info(node: Node<'_>, source: &str) -> Option<(usize, RustTestItemKind)> {
    let (mut earliest, mut saw_test, mut saw_cfg) = (None::<usize>, false, false);
    for attr in preceding_rust_attributes(node) {
        let row = attr.start_position().row + 1;
        earliest = Some(earliest.map_or(row, |cur| cur.min(row)));
        if is_rust_test_attribute_node(attr, source) {
            saw_test = true;
        } else if is_rust_cfg_test_attribute_node(attr, source) {
            saw_cfg = true;
        }
    }
    if !saw_test && !saw_cfg {
        return None;
    }
    let kind = if node.kind() == "mod_item" {
        RustTestItemKind::TestModule
    } else if saw_test {
        RustTestItemKind::TestFunction
    } else {
        RustTestItemKind::CfgTestHelper
    };
    Some((earliest.unwrap_or(node.start_position().row + 1), kind))
}

/// Check whether a parsed stub tree for a Rust line declares a test attribute.
pub(crate) fn is_rust_test_attribute_in_tree(tree: &Tree, snippet: &str) -> bool {
    let is_attr = |n: Node<'_>| {
        n.kind() == "attribute_item"
            && (is_rust_test_attribute_node(n, snippet)
                || is_rust_cfg_test_attribute_node(n, snippet))
    };
    let root = tree.root_node();
    let mut cursor = root.walk();
    root.named_children(&mut cursor).any(|child| {
        (matches!(child.kind(), "mod_item" | "function_item")
            && rust_test_item_info(child, snippet).is_some())
            || is_attr(child)
            || (child.kind() == "ERROR" && child.named_children(&mut child.walk()).any(&is_attr))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_rs(source: &str) -> Tree {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        parser.parse(source, None).unwrap()
    }

    #[test]
    fn handles_cfg_predicates_test_attributes_and_nested_test_collection() {
        let cfg_src = r##"
#[cfg(test)] // comment
#[allow(dead_code)]
mod t1 {}
#[cfg(not(test))] mod p1 {}
#[cfg(all(not(windows), test))] mod t2 {}
#[cfg(any(test, feature = "x"))] mod p2 {}
#[cfg(any(test, all(test, unix)))] mod t3 {}
#[cfg(any())] mod p3 {}
#[cfg(all(feature = r#"foo\"#, test))] mod t4 {}
"##;
        let tree = parse_rs(cfg_src);
        let mods: Vec<_> = tree
            .root_node()
            .named_children(&mut tree.root_node().walk())
            .filter(|n| n.kind() == "mod_item")
            .map(|n| {
                (
                    n.child_by_field_name("name")
                        .unwrap()
                        .utf8_text(cfg_src.as_bytes())
                        .unwrap(),
                    has_rust_inline_test_attribute(n, cfg_src),
                )
            })
            .collect();
        assert_eq!(
            mods,
            vec![
                ("t1", true),
                ("p1", false),
                ("t2", true),
                ("p2", false),
                ("t3", true),
                ("p3", false),
                ("t4", true),
            ]
        );

        for (attr, expected) in [
            ("#[test]", true),
            ("#[::tokio::test(flavor = \"multi_thread\")]", true),
            ("#[rstest::rstest]", true),
            ("#[proptest]", true),
            ("#[attr = foo::test]", false),
            ("#[cfg(test)]", false),
        ] {
            let s = format!("{attr}\nfn __s__() {{}}");
            let t = parse_rs(&s);
            let matched = t
                .root_node()
                .named_children(&mut t.root_node().walk())
                .any(|n| is_rust_test_attribute_node(n, &s));
            assert_eq!(matched, expected, "{attr}");
        }
        assert!(is_rust_test_attribute_in_tree(
            &parse_rs("#[cfg(test)] ???"),
            "#[cfg(test)] ???"
        ));

        let nested = "#[cfg(test)]\nfn helper() {}\n#[cfg(test)]\n#[test]\nfn gated() {}\n#[cfg(test)]\nmod t {\n  #[tokio::test]\n  async fn inner() {}\n  #[cfg(false)]\n  #[test]\n  fn disabled() {}\n}\n";
        let nt = parse_rs(nested);
        let span = |s, e, kind| RustTestSpan {
            start_line: s,
            end_line: e,
            kind,
        };
        assert_eq!(
            inline_rust_test_items_in_tree(&nt, nested),
            vec![
                span(1, 2, RustTestItemKind::CfgTestHelper),
                span(3, 5, RustTestItemKind::TestFunction),
                span(6, 13, RustTestItemKind::TestModule),
            ]
        );
        assert_eq!(
            rust_test_functions_in_tree(&nt, nested),
            vec![
                span(3, 5, RustTestItemKind::TestFunction),
                span(8, 9, RustTestItemKind::TestFunction),
            ]
        );
    }
}
