//! Per-language callable extraction hooks.
//! Depends only on `ast` (strictly acyclic).

use tree_sitter::Node;

use super::{
    ARROW_FUNCTION, BODY_FIELD, CallableNode, IDENTIFIER_KIND, NAME_FIELD, PARAMETERS_FIELD,
    PROPERTY_IDENTIFIER_KIND, child_by_kind, node_name_text,
};

pub(crate) fn callable_body_node(node: Node<'_>) -> Option<Node<'_>> {
    node.child_by_field_name(BODY_FIELD)
        .or_else(|| child_by_kind(node, "function_body"))
        .or_else(|| child_by_kind(node, "arrow_expression_clause"))
}

pub(crate) fn callable_parameters_node(node: Node<'_>) -> Option<Node<'_>> {
    node.child_by_field_name(PARAMETERS_FIELD)
        .or_else(|| child_by_kind(node, "formal_parameters"))
        .or_else(|| child_by_kind(node, "parameter_list"))
}

fn declared_callable<'tree>(
    node: Node<'tree>,
    source: &str,
    parameters: Option<Node<'tree>>,
    body: Node<'tree>,
) -> Option<CallableNode<'tree>> {
    Some(CallableNode {
        name: Some(node_name_text(node, source)?),
        parameters,
        body,
    })
}

pub(crate) fn extract_declared_callable<'tree>(
    node: Node<'tree>,
    source: &str,
    callable_kinds: &[&str],
) -> Option<CallableNode<'tree>> {
    if !callable_kinds.contains(&node.kind()) {
        return None;
    }
    declared_callable(
        node,
        source,
        node.child_by_field_name(PARAMETERS_FIELD),
        node.child_by_field_name(BODY_FIELD)?,
    )
}

pub(crate) fn extract_js_ts_callable<'tree>(
    node: Node<'tree>,
    source: &str,
    callable_kinds: &[&str],
) -> Option<CallableNode<'tree>> {
    let kind = node.kind();
    if !callable_kinds.contains(&kind) {
        return None;
    }
    let body = node.child_by_field_name(BODY_FIELD)?;
    let parameters = node
        .child_by_field_name(PARAMETERS_FIELD)
        .or_else(|| node.child_by_field_name("parameter"));

    if !matches!(
        kind,
        ARROW_FUNCTION | "function_expression" | "generator_function"
    ) {
        return Some(CallableNode {
            name: node_name_text(node, source),
            parameters,
            body,
        });
    }

    let name = node_name_text(node, source).or_else(|| js_expression_name(node, source));
    Some(CallableNode {
        name,
        parameters,
        body,
    })
}

pub(crate) fn js_expression_name(node: Node<'_>, source: &str) -> Option<String> {
    let parent = node.parent()?;
    if parent.child_by_field_name("value")?.id() != node.id() {
        return None;
    }
    match parent.kind() {
        "variable_declarator" => {
            let name = parent.child_by_field_name(NAME_FIELD)?;
            (name.kind() == IDENTIFIER_KIND)
                .then(|| name.utf8_text(source.as_bytes()).ok().map(str::to_string))
                .flatten()
        }
        "public_field_definition" | "field_definition" => parent
            .child_by_field_name(NAME_FIELD)?
            .utf8_text(source.as_bytes())
            .ok()
            .map(str::to_string),
        "pair" => {
            let key = parent.child_by_field_name("key")?;
            matches!(key.kind(), PROPERTY_IDENTIFIER_KIND | IDENTIFIER_KIND)
                .then(|| key.utf8_text(source.as_bytes()).ok().map(str::to_string))
                .flatten()
        }
        _ => None,
    }
}

fn lean_callable_body(node: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = node.walk();
    node.children_by_field_name(BODY_FIELD, &mut cursor)
        .find(|child| child.is_named())
        .or_else(|| child_by_kind(node, "where_struct"))
        .or_else(|| child_by_kind(node, "match_alt").map(|_| node))
}

pub(crate) fn extract_lean_callable<'tree>(
    node: Node<'tree>,
    source: &str,
    callable_kinds: &[&str],
) -> Option<CallableNode<'tree>> {
    if !callable_kinds.contains(&node.kind()) {
        return None;
    }
    declared_callable(
        node,
        source,
        child_by_kind(node, "binders"),
        lean_callable_body(node)?,
    )
}
