use tree_sitter::{Node, Tree};

use super::ast::{
    ATTRIBUTE_KIND, child_by_kind, is_comment_node_kind, non_comment_children, walk_named_tree,
};
use super::literals::decode_ast_string_literal;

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

/// Extract the string value of a name-value Rust attribute such as `#[path = "foo.rs"]`.
pub(crate) fn rust_name_value_attribute(
    attr_item: Node<'_>,
    source: &str,
    expected_key: &str,
) -> Option<String> {
    let attr = child_by_kind(attr_item, ATTRIBUTE_KIND)?;
    let mut inner = attr.walk();
    let key = attr
        .named_children(&mut inner)
        .next()?
        .utf8_text(source.as_bytes())
        .ok()?;
    if key != expected_key {
        return None;
    }
    let mut found = None;
    walk_named_tree(attr, |node| {
        if found.is_some() {
            return false;
        }
        if matches!(node.kind(), "string_literal" | "raw_string_literal") {
            found = decode_ast_string_literal(node, source);
            return false;
        }
        true
    });
    found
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

pub(super) fn split_token_tree_args<'tree>(tree: Node<'tree>) -> Vec<Vec<Node<'tree>>> {
    let mut args = Vec::new();
    let mut cur = Vec::new();
    for idx in 1..tree.child_count().saturating_sub(1) {
        let Some(child) = tree.child(idx) else {
            continue;
        };
        if is_comment_node_kind(child.kind()) {
            continue;
        }
        if child.kind() == "," {
            args.push(std::mem::take(&mut cur));
        } else {
            cur.push(child);
        }
    }
    if !cur.is_empty() {
        args.push(cur);
    }
    args
}

pub(super) fn paren_token_tree_inner<'tree>(node: Node<'tree>) -> Option<Vec<Node<'tree>>> {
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

impl RustTestSpan {
    pub const fn contains_line(self, line: usize) -> bool {
        line >= self.start_line && line <= self.end_line
    }

    pub const fn contains_span(self, inner: Self) -> bool {
        inner.start_line >= self.start_line && inner.end_line <= self.end_line
    }
}

/// Single-pass summary of Rust inline test items, test functions, and test attribute spans.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RustTestSummary {
    pub items: Vec<RustTestSpan>,
    pub functions: Vec<RustTestSpan>,
    pub test_attr_spans: Vec<(usize, usize)>,
}

impl RustTestSummary {
    pub fn item_line_spans(&self) -> Vec<(usize, usize)> {
        self.items
            .iter()
            .map(|item| (item.start_line, item.end_line))
            .collect()
    }

    pub fn combined_spans(&self) -> Vec<(usize, usize)> {
        self.items
            .iter()
            .chain(self.functions.iter())
            .map(|s| (s.start_line, s.end_line))
            .collect()
    }

    pub fn is_test_attr_line(&self, line: usize) -> bool {
        self.test_attr_spans
            .iter()
            .any(|&(start, end)| line >= start && line <= end)
    }
}

pub(crate) fn collect_rust_test_summary_in_tree(tree: &Tree, source: &str) -> RustTestSummary {
    let mut summary = RustTestSummary::default();
    collect_rust_tests_single_pass(tree.root_node(), source, false, &mut summary);
    summary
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

struct RustTestItemInfo {
    start_line: usize,
    kind: RustTestItemKind,
    attr_spans: Vec<(usize, usize)>,
}

fn collect_rust_tests_single_pass(
    node: Node<'_>,
    source: &str,
    inside_test_item: bool,
    out: &mut RustTestSummary,
) {
    let is_item = matches!(node.kind(), "mod_item" | "function_item");
    if is_item && has_disabling_rust_cfg_attribute(node, source) {
        return;
    }
    let mut next_inside = inside_test_item;
    if is_item && let Some(info) = rust_test_item_info(node, source) {
        let span = RustTestSpan {
            start_line: info.start_line,
            end_line: node.end_position().row + 1,
            kind: info.kind,
        };
        out.test_attr_spans.extend(info.attr_spans);
        if !inside_test_item {
            out.items.push(span);
            next_inside = true;
        }
        if info.kind == RustTestItemKind::TestFunction {
            out.functions.push(span);
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_rust_tests_single_pass(child, source, next_inside, out);
    }
}

fn rust_test_item_info(node: Node<'_>, source: &str) -> Option<RustTestItemInfo> {
    let (mut earliest, mut saw_test, mut saw_cfg) = (None::<usize>, false, false);
    let mut attr_spans = Vec::new();
    for attr in preceding_rust_attributes(node) {
        let start = attr.start_position().row + 1;
        let end = attr.end_position().row + 1;
        earliest = Some(earliest.map_or(start, |cur| cur.min(start)));
        if is_rust_test_attribute_node(attr, source) {
            saw_test = true;
            attr_spans.push((start, end));
        } else if is_rust_cfg_test_attribute_node(attr, source) {
            saw_cfg = true;
            attr_spans.push((start, end));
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
    Some(RustTestItemInfo {
        start_line: earliest.unwrap_or(node.start_position().row + 1),
        kind,
        attr_spans,
    })
}

pub(super) fn is_rust_inline_test_item(node: Node<'_>, source: &str) -> bool {
    node.is_named()
        && !matches!(node.kind(), "attribute_item" | "inner_attribute_item")
        && !is_comment_node_kind(node.kind())
        && has_rust_inline_test_attribute(node, source)
}

/// Collect 0-based line ranges and byte ranges of inline Rust test items
/// (including all preceding attributes attached to each test item).
pub(crate) fn collect_rust_inline_test_spans(
    root: Node<'_>,
    source: &str,
) -> (Vec<std::ops::Range<usize>>, Vec<std::ops::Range<usize>>) {
    let mut row_ranges = Vec::new();
    let mut byte_ranges = Vec::new();
    super::ast::walk_named_tree(root, |node| {
        if is_rust_inline_test_item(node, source) {
            let mut start_row = node.start_position().row;
            let mut start_byte = node.start_byte();
            for attr in preceding_rust_attributes(node) {
                start_row = start_row.min(attr.start_position().row);
                start_byte = start_byte.min(attr.start_byte());
            }
            row_ranges.push(start_row..(node.end_position().row + 1));
            byte_ranges.push(start_byte..node.end_byte());
            false
        } else {
            true
        }
    });
    (row_ranges, byte_ranges)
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

        let nested = "#[cfg(test)]\nfn helper() {}\n#[cfg(test)]\n#[test]\nfn gated() {}\n#[cfg(test)]\nmod t {\n  #[tokio::test]\n  async fn inner() {}\n  #[cfg(false)]\n  #[test]\n  fn disabled() {}\n}\n";
        let nt = parse_rs(nested);
        let summary = collect_rust_test_summary_in_tree(&nt, nested);
        let span = |s, e, kind| RustTestSpan {
            start_line: s,
            end_line: e,
            kind,
        };
        assert_eq!(
            summary.items,
            vec![
                span(1, 2, RustTestItemKind::CfgTestHelper),
                span(3, 5, RustTestItemKind::TestFunction),
                span(6, 13, RustTestItemKind::TestModule),
            ]
        );
        assert_eq!(
            summary.functions,
            vec![
                span(3, 5, RustTestItemKind::TestFunction),
                span(8, 9, RustTestItemKind::TestFunction),
            ]
        );
        assert!(summary.is_test_attr_line(1));
        assert!(summary.is_test_attr_line(4));
        assert!(summary.is_test_attr_line(8));
        assert!(!summary.is_test_attr_line(2));
    }
}
