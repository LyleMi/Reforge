//! Core AST types, node/field constants, and tree helpers (leaf layer of `crate::lang`).

use tree_sitter::Node;

mod callables;
mod params;

pub(crate) use callables::{callable_body_node, callable_parameters_node, js_expression_name};
pub(super) use callables::{
    extract_declared_callable, extract_js_ts_callable, extract_lean_callable,
};
pub(super) use params::{
    csharp_parameter_names, go_parameter_names, java_parameter_names, js_ts_parameter_names,
    lean_parameter_names, python_parameter_names, rust_parameter_names,
};

pub(crate) const BODY_FIELD: &str = "body";
pub(crate) const NAME_FIELD: &str = "name";
pub(crate) const PARAMETERS_FIELD: &str = "parameters";

pub(crate) const ARROW_FUNCTION: &str = "arrow_function";
pub(crate) const FUNCTION_DECLARATION: &str = "function_declaration";
pub(crate) const FUNCTION_DEFINITION: &str = "function_definition";
pub(crate) const FUNCTION_ITEM: &str = "function_item";
pub(crate) const METHOD_DECLARATION: &str = "method_declaration";
pub(crate) const METHOD_DEFINITION: &str = "method_definition";

pub(crate) const IDENTIFIER_KIND: &str = "identifier";
pub(crate) const ATTRIBUTE_KIND: &str = "attribute";
pub(crate) const FIELD_IDENTIFIER_KIND: &str = "field_identifier";
pub(crate) const PROPERTY_IDENTIFIER_KIND: &str = "property_identifier";
pub(crate) const SHORTHAND_PROPERTY_IDENTIFIER_KIND: &str = "shorthand_property_identifier";

#[derive(Debug, Clone)]
pub(crate) struct CallableNode<'tree> {
    pub(crate) name: Option<String>,
    pub(crate) parameters: Option<Node<'tree>>,
    pub(crate) body: Node<'tree>,
}

pub(crate) fn is_binding_identifier_kind(kind: &str) -> bool {
    matches!(
        kind,
        IDENTIFIER_KIND
            | FIELD_IDENTIFIER_KIND
            | PROPERTY_IDENTIFIER_KIND
            | SHORTHAND_PROPERTY_IDENTIFIER_KIND
    )
}

pub(crate) fn is_comment_node_kind(kind: &str) -> bool {
    kind.contains("comment")
}

pub(crate) fn node_line_span(node: Node<'_>) -> usize {
    node.end_position()
        .row
        .saturating_sub(node.start_position().row)
        + 1
}

pub(crate) fn unwrap_python_decorated_def(node: Node<'_>) -> Option<Node<'_>> {
    match node.kind() {
        "decorated_definition" => node
            .child_by_field_name("definition")
            .filter(|inner| matches!(inner.kind(), FUNCTION_DEFINITION | "class_definition")),
        FUNCTION_DEFINITION | "class_definition" => Some(node),
        _ => None,
    }
}

pub(crate) fn node_text<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    node.utf8_text(source.as_bytes()).ok()
}

pub(crate) fn node_trimmed_text<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    node_text(node, source)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

/// Extract trimmed UTF-8 text for `node`, replacing any embedded comment nodes with spaces.
pub(crate) fn node_text_without_comments(node: Node<'_>, source: &str) -> Option<String> {
    let raw = node_text(node, source)?;
    let range = node.byte_range();
    let comments: Vec<std::ops::Range<usize>> = if raw.contains("/*")
        || raw.contains("//")
        || raw.contains('#')
        || raw.contains("--")
        || raw.contains("/-")
    {
        collect_comment_nodes_in(node)
            .into_iter()
            .map(|c| c.byte_range())
            .collect()
    } else {
        Vec::new()
    };
    if comments.is_empty() {
        let trimmed = raw.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    let mut out = String::with_capacity(raw.len());
    let mut cursor = range.start;
    for comment in comments {
        if comment.start > cursor
            && let Some(slice) = source.get(cursor..comment.start)
        {
            out.push_str(slice);
        }
        out.push(' ');
        cursor = cursor.max(comment.end);
    }
    if cursor < range.end
        && let Some(tail) = source.get(cursor..range.end)
    {
        out.push_str(tail);
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Extract non-empty UTF-8 text for `node` with embedded comments and whitespace removed.
pub(crate) fn node_compact_text(node: Node<'_>, source: &str) -> Option<String> {
    node_text_without_comments(node, source)
        .map(|text| {
            text.chars()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>()
        })
        .filter(|text| !text.is_empty())
}

pub(crate) fn identifier_like(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|character| character == '_' || character.is_ascii_alphanumeric())
}

/// Return the primary constructor parameter list of a Java or C# `record_declaration`.
pub(crate) fn record_parameter_list<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    (node.kind() == "record_declaration").then(|| {
        node.child_by_field_name(PARAMETERS_FIELD)
            .or_else(|| child_by_kind(node, "parameter_list"))
    })?
}

/// Count direct positional parameters in a Java (`formal_parameters`) or C# (`parameter_list`)
/// `record_declaration` primary constructor.
pub(crate) fn count_record_parameters(node: Node<'_>) -> usize {
    let Some(params) = record_parameter_list(node) else {
        return 0;
    };
    match params.kind() {
        "formal_parameters" => {
            count_direct_named_children(params, &["formal_parameter", "spread_parameter"])
        }
        "parameter_list" => count_direct_named_children(params, &["parameter"]),
        _ => 0,
    }
}

/// Extract the direct operator token of a binary/comparison/logical expression node
/// (checking `operator`/`op` fields first, then falling back to direct unnamed tokens).
pub(crate) fn direct_binary_operator<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    if let Some(op_node) = node
        .child_by_field_name("operator")
        .or_else(|| node.child_by_field_name("op"))
    {
        return node_trimmed_text(op_node, source);
    }
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .filter(|child| !child.is_named() && !is_comment_node_kind(child.kind()))
        .find_map(|child| node_trimmed_text(child, source))
}

pub(crate) fn is_equality_operator(op: &str) -> bool {
    matches!(op, "==" | "!=" | "===" | "!==")
}

/// Collect named AST nodes appearing inside C# `switch_section` `case <expr>:` labels
/// (including `*_switch_label` wrapper nodes).
pub(crate) fn csharp_switch_section_case_nodes<'tree>(node: Node<'tree>) -> Vec<Node<'tree>> {
    let mut out = Vec::new();
    let mut cursor = node.walk();
    let mut in_case = false;
    for child in node.children(&mut cursor) {
        if !child.is_named() {
            if child.kind() == "case" {
                in_case = true;
            } else if child.kind() == ":" {
                in_case = false;
            }
        } else if in_case || child.kind().ends_with("switch_label") {
            out.push(child);
        }
    }
    out
}

pub(crate) fn non_comment_children<'tree>(node: Node<'tree>) -> Vec<Node<'tree>> {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .filter(|child| !is_comment_node_kind(child.kind()))
        .collect()
}

pub(crate) fn non_comment_named_children<'tree>(node: Node<'tree>) -> Vec<Node<'tree>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|child| !is_comment_node_kind(child.kind()))
        .collect()
}

pub(crate) fn first_non_comment_named_child<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .find(|child| !is_comment_node_kind(child.kind()))
}

pub(crate) fn count_direct_named_children(node: Node<'_>, kinds: &[&str]) -> usize {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|child| kinds.contains(&child.kind()))
        .count()
}

/// Depth-first pre-order traversal of named nodes in natural source order.
/// Return `true` from `visit` to descend into `node`'s named children.
pub(crate) fn walk_named_tree<'tree>(
    root: Node<'tree>,
    mut visit: impl FnMut(Node<'tree>) -> bool,
) {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if visit(node) {
            push_named_children(node, &mut stack);
        }
    }
}

/// Returns `true` when any named node in `root`'s subtree satisfies `pred`.
pub(crate) fn any_named_descendant<'tree>(
    root: Node<'tree>,
    mut pred: impl FnMut(Node<'tree>) -> bool,
) -> bool {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if pred(node) {
            return true;
        }
        push_named_children(node, &mut stack);
    }
    false
}

/// Collect all Tree-sitter comment nodes within `root` in natural source order.
pub(crate) fn collect_comment_nodes_in<'tree>(root: Node<'tree>) -> Vec<Node<'tree>> {
    let mut nodes = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if is_comment_node_kind(node.kind()) {
            nodes.push(node);
            continue;
        }
        let start = stack.len();
        let mut cursor = node.walk();
        stack.extend(node.children(&mut cursor));
        stack[start..].reverse();
    }
    nodes
}

/// Return the `trait` node of the nearest enclosing Rust `impl Trait for Type` block.
pub(crate) fn enclosing_rust_impl_trait<'tree>(mut node: Node<'tree>) -> Option<Node<'tree>> {
    while let Some(parent) = node.parent() {
        if parent.kind() == "impl_item" {
            return parent.child_by_field_name("trait");
        }
        node = parent;
    }
    None
}

/// Extract `(operator_text, operand_node)` for unary prefix/not expressions across languages.
pub(crate) fn unary_op_and_operand<'tree, 'src>(
    expr: Node<'tree>,
    source: &'src str,
) -> Option<(&'src str, Node<'tree>)> {
    if !matches!(
        expr.kind(),
        "not_operator" | "unary_expression" | "unary_operator" | "prefix_unary_expression"
    ) {
        return None;
    }
    let op = if expr.kind() == "not_operator" {
        "!"
    } else {
        node_text(
            expr.child_by_field_name("operator")
                .or_else(|| expr.child(0))?,
            source,
        )?
    };
    let mut cursor = expr.walk();
    let operand = expr
        .child_by_field_name("argument")
        .or_else(|| expr.child_by_field_name("operand"))
        .or_else(|| expr.named_children(&mut cursor).next())?;
    Some((op, operand))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RustVisibility {
    Public,
    Crate,
    Super,
    SelfOnly,
    Restricted,
}

fn rust_visibility_node<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .find(|child| child.kind() == "visibility_modifier")
}

pub(crate) fn rust_visibility(node: Node<'_>, source: &str) -> Option<RustVisibility> {
    let vis = rust_visibility_node(node)?;
    let Some(scope) = first_non_comment_named_child(vis) else {
        return Some(RustVisibility::Public);
    };
    let kind = scope.kind();
    let trimmed = node_trimmed_text(scope, source).unwrap_or("");
    if kind == "crate" || trimmed == "crate" {
        Some(RustVisibility::Crate)
    } else if kind == "super" || trimmed == "super" {
        Some(RustVisibility::Super)
    } else if kind == "self" || trimmed == "self" {
        Some(RustVisibility::SelfOnly)
    } else {
        Some(RustVisibility::Restricted)
    }
}

/// Extract the non-comment path segments of a Rust `visibility_modifier` scope
/// (e.g. `pub(in /* note */ crate::a::b)` -> `["crate", "a", "b"]`,
/// `pub(in super::/* c */x)` -> `["super", "x"]`).
pub(crate) fn rust_visibility_scope_segments(node: Node<'_>, source: &str) -> Option<Vec<String>> {
    let scope = first_non_comment_named_child(rust_visibility_node(node)?)?;
    let mut segments = Vec::new();
    push_rust_scoped_segments(scope, source, &mut segments);
    (!segments.is_empty()).then_some(segments)
}

pub(crate) fn child_by_kind<'tree>(node: Node<'tree>, kind: &str) -> Option<Node<'tree>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .find(|child| child.kind() == kind)
}

/// Push named children of `node` onto a LIFO traversal `stack` in reverse order
/// so popping visits children in natural source order.
pub(crate) fn push_named_children<'tree>(node: Node<'tree>, stack: &mut Vec<Node<'tree>>) {
    let start = stack.len();
    let mut cursor = node.walk();
    stack.extend(node.named_children(&mut cursor));
    stack[start..].reverse();
}

/// Expand the `argument` node of a Rust `use_declaration` into its individual
/// normalized segment lists (with `"*"` as the trailing segment for wildcard
/// imports), skipping any intervening comment nodes everywhere.
pub(crate) fn expand_rust_use_argument(argument: Node<'_>, source: &str) -> Vec<Vec<String>> {
    let mut collector = RustUseCollector {
        source,
        prefix: Vec::new(),
        paths: Vec::new(),
    };
    collector.visit(argument);
    collector.paths
}

struct RustUseCollector<'a> {
    source: &'a str,
    prefix: Vec<String>,
    paths: Vec<Vec<String>>,
}

impl RustUseCollector<'_> {
    fn visit(&mut self, node: Node<'_>) {
        if is_comment_node_kind(node.kind()) {
            return;
        }
        let saved_len = self.prefix.len();
        if let Some(list) = node.child_by_field_name("list") {
            if let Some(path) = node.child_by_field_name("path") {
                self.push_scoped_segments(path);
            }
            self.visit(list);
        } else if node.child_by_field_name("alias").is_some() {
            if let Some(path) = node.child_by_field_name("path") {
                self.visit(path);
            }
        } else if node.kind() == "use_list" {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                self.visit(child);
            }
        } else if node.kind() == "use_wildcard" {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                self.push_scoped_segments(child);
            }
            self.prefix.push("*".to_string());
            self.paths.push(self.prefix.clone());
        } else if node.kind() == "scoped_identifier" || node.child_by_field_name("path").is_some() {
            if let Some(path) = node.child_by_field_name("path") {
                self.push_scoped_segments(path);
            }
            if let Some(name) = node.child_by_field_name("name") {
                self.push_scoped_segments(name);
            }
            if !self.prefix.is_empty() {
                self.paths.push(self.prefix.clone());
            }
        } else if node.named_child_count() == 0
            && let Ok(text) = node.utf8_text(self.source.as_bytes())
        {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                if trimmed == "self" && !self.prefix.is_empty() {
                    self.paths.push(self.prefix.clone());
                } else {
                    self.prefix.push(trimmed.to_string());
                    self.paths.push(self.prefix.clone());
                }
            }
        }
        self.prefix.truncate(saved_len);
    }

    fn push_scoped_segments(&mut self, node: Node<'_>) {
        push_rust_scoped_segments(node, self.source, &mut self.prefix);
    }
}

fn push_rust_scoped_segments(node: Node<'_>, source: &str, out: &mut Vec<String>) {
    if is_comment_node_kind(node.kind()) {
        return;
    }
    if node.kind() == "scoped_identifier" || node.child_by_field_name("path").is_some() {
        if let Some(path) = node.child_by_field_name("path") {
            push_rust_scoped_segments(path, source, out);
        }
        if let Some(name) = node.child_by_field_name("name") {
            push_rust_scoped_segments(name, source, out);
        }
        return;
    }
    if let Ok(text) = node.utf8_text(source.as_bytes()) {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            out.push(trimmed.to_string());
        }
    }
}

pub(crate) fn node_name_text(node: Node<'_>, source: &str) -> Option<String> {
    node.child_by_field_name(NAME_FIELD)?
        .utf8_text(source.as_bytes())
        .ok()
        .map(str::to_string)
}

pub(crate) fn normalize_identifier(text: &str) -> String {
    text.trim_matches(|ch: char| !ch.is_alphanumeric() && ch != '_')
        .to_string()
}

pub(crate) fn count_named_descendants(node: Node<'_>, kind: &str) -> usize {
    let mut count = usize::from(node.kind() == kind);
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        count += count_named_descendants(child, kind);
    }
    count
}

/// Returns `true` when `node` carries any of `tokens` as a Java `modifiers` keyword
/// or C# `modifier` child (ignoring annotations and comments).
pub(crate) fn has_modifier_token(node: Node<'_>, source: &str, tokens: &[&str]) -> bool {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .any(|child| match child.kind() {
            "modifiers" => {
                // In Java, modifier keywords are unnamed children of `modifiers`, while
                // annotations and comments are named children and must be ignored.
                let mut mod_cursor = child.walk();
                child.children(&mut mod_cursor).any(|m| {
                    !m.is_named()
                        && m.utf8_text(source.as_bytes())
                            .ok()
                            .map(str::trim)
                            .is_some_and(|text| tokens.contains(&text))
                })
            }
            "modifier" => child
                .utf8_text(source.as_bytes())
                .ok()
                .map(str::trim)
                .is_some_and(|text| tokens.contains(&text)),
            _ => false,
        })
}

pub(crate) fn lean_declaration_has_modifier(node: Node<'_>, source: &str, modifier: &str) -> bool {
    let decl = if node.kind() == "declaration" {
        node
    } else if let Some(parent) = node.parent().filter(|p| p.kind() == "declaration") {
        parent
    } else {
        return false;
    };
    let Some(mods) = child_by_kind(decl, "decl_modifiers") else {
        return false;
    };
    let mut cursor = mods.walk();
    mods.children(&mut cursor).any(|child| {
        if is_comment_node_kind(child.kind())
            || matches!(child.kind(), "doc_comment" | "attributes")
        {
            return false;
        }
        child
            .utf8_text(source.as_bytes())
            .ok()
            .is_some_and(|text| text.split_whitespace().any(|token| token == modifier))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_rust_visibility_and_comment_kinds() {
        let source = r#"
fn publish() {}
pub fn plain_pub() {}
pub async fn async_pub() {}
pub(crate) fn crate_pub() {}
pub(in crate) fn in_crate_pub() {}
pub(super) fn super_pub() {}
pub(self) fn self_pub() {}
pub(in crate::inner) fn scoped_pub() {}
"#;
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        let tree = parser.parse(source, None).unwrap();
        let mut cursor = tree.root_node().walk();
        let visibilities: Vec<(String, Option<RustVisibility>)> = tree
            .root_node()
            .named_children(&mut cursor)
            .filter(|node| node.kind() == FUNCTION_ITEM)
            .map(|node| {
                let name = node
                    .child_by_field_name(NAME_FIELD)
                    .unwrap()
                    .utf8_text(source.as_bytes())
                    .unwrap()
                    .to_string();
                (name, rust_visibility(node, source))
            })
            .collect();

        assert_eq!(
            visibilities,
            vec![
                ("publish".into(), None),
                ("plain_pub".into(), Some(RustVisibility::Public)),
                ("async_pub".into(), Some(RustVisibility::Public)),
                ("crate_pub".into(), Some(RustVisibility::Crate)),
                ("in_crate_pub".into(), Some(RustVisibility::Crate)),
                ("super_pub".into(), Some(RustVisibility::Super)),
                ("self_pub".into(), Some(RustVisibility::SelfOnly)),
                ("scoped_pub".into(), Some(RustVisibility::Restricted)),
            ]
        );
        assert!(is_comment_node_kind("line_comment"));
        assert!(is_comment_node_kind("doc_comment"));
        assert!(!is_comment_node_kind("string_literal"));
    }

    #[test]
    fn expands_rust_use_trees_while_skipping_comments() {
        let source = r#"
use crate::{
    /* note */ a,
    b::/* middle */ c::{self, d as alias_d},
    // trailing line comment
    e::*,
};
use ::ext_crate::Thing;
"#;
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        let tree = parser.parse(source, None).unwrap();

        let mut expanded = Vec::new();
        let mut cursor = tree.root_node().walk();
        for child in tree.root_node().named_children(&mut cursor) {
            if child.kind() == "use_declaration"
                && let Some(arg) = child.child_by_field_name("argument")
            {
                expanded.extend(expand_rust_use_argument(arg, source));
            }
        }

        assert_eq!(
            expanded,
            vec![
                vec!["crate", "a"],
                vec!["crate", "b", "c"],
                vec!["crate", "b", "c", "d"],
                vec!["crate", "e", "*"],
                vec!["ext_crate", "Thing"],
            ]
        );
    }
}
