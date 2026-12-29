//! Per-language callable extraction hooks and custom top-level import counters.
//! Depends only on `ast` (strictly acyclic).

use tree_sitter::Node;

use super::{
    ARROW_FUNCTION, BODY_FIELD, CallableBinding, CallableNode, FUNCTION_DECLARATION,
    FUNCTION_DEFINITION, FUNCTION_ITEM, GENERATOR_FUNCTION_DECLARATION, IDENTIFIER_KIND,
    METHOD_DECLARATION, METHOD_DEFINITION, NAME_FIELD, PARAMETERS_FIELD, PROPERTY_IDENTIFIER_KIND,
    child_by_kind, count_named_descendants, node_name_text,
};

fn declared_callable<'tree>(
    node: Node<'tree>,
    source: &str,
    parameters: Option<Node<'tree>>,
    body: Node<'tree>,
) -> Option<CallableNode<'tree>> {
    Some(CallableNode {
        name: Some(node_name_text(node, source)?),
        binding: CallableBinding::Declared,
        parameters,
        body,
    })
}

pub(crate) fn extract_rust_callable<'tree>(
    node: Node<'tree>,
    source: &str,
) -> Option<CallableNode<'tree>> {
    if node.kind() != FUNCTION_ITEM {
        return None;
    }
    declared_callable(
        node,
        source,
        node.child_by_field_name(PARAMETERS_FIELD),
        node.child_by_field_name(BODY_FIELD)?,
    )
}

pub(crate) fn is_js_ts_callable_kind(kind: &str) -> bool {
    matches!(
        kind,
        FUNCTION_DECLARATION
            | GENERATOR_FUNCTION_DECLARATION
            | METHOD_DEFINITION
            | ARROW_FUNCTION
            | "function_expression"
    )
}

pub(crate) fn extract_js_ts_callable<'tree>(
    node: Node<'tree>,
    source: &str,
) -> Option<CallableNode<'tree>> {
    let kind = node.kind();
    if !is_js_ts_callable_kind(kind) {
        return None;
    }
    let body = node.child_by_field_name(BODY_FIELD)?;
    let parameters = node.child_by_field_name(PARAMETERS_FIELD);

    if !matches!(kind, ARROW_FUNCTION | "function_expression") {
        let explicit = node_name_text(node, source);
        let binding = if explicit.is_some() {
            CallableBinding::Declared
        } else {
            CallableBinding::Anonymous
        };
        return Some(CallableNode {
            name: explicit,
            binding,
            parameters,
            body,
        });
    }

    if let Some(explicit) = node_name_text(node, source) {
        return Some(CallableNode {
            name: Some(explicit),
            binding: CallableBinding::Declared,
            parameters,
            body,
        });
    }

    let (name, binding) =
        js_expression_binding(node, source).unwrap_or((None, CallableBinding::Anonymous));
    Some(CallableNode {
        name,
        binding,
        parameters,
        body,
    })
}

fn js_expression_binding(
    node: Node<'_>,
    source: &str,
) -> Option<(Option<String>, CallableBinding)> {
    let parent = node.parent()?;
    if parent.child_by_field_name("value")?.id() != node.id() {
        return None;
    }
    match parent.kind() {
        "variable_declarator" => {
            let name = parent.child_by_field_name(NAME_FIELD)?;
            let text = (name.kind() == IDENTIFIER_KIND)
                .then(|| name.utf8_text(source.as_bytes()).ok().map(str::to_string))
                .flatten()?;
            Some((Some(text), CallableBinding::Variable))
        }
        "public_field_definition" | "field_definition" => {
            let text = parent
                .child_by_field_name(NAME_FIELD)?
                .utf8_text(source.as_bytes())
                .ok()?
                .to_string();
            Some((Some(text), CallableBinding::MemberExpression))
        }
        "pair" => {
            let key = parent.child_by_field_name("key")?;
            let text = matches!(key.kind(), PROPERTY_IDENTIFIER_KIND | IDENTIFIER_KIND)
                .then(|| key.utf8_text(source.as_bytes()).ok().map(str::to_string))
                .flatten()?;
            Some((Some(text), CallableBinding::MemberExpression))
        }
        _ => None,
    }
}

pub(crate) fn extract_python_callable<'tree>(
    node: Node<'tree>,
    source: &str,
) -> Option<CallableNode<'tree>> {
    if node.kind() != FUNCTION_DEFINITION {
        return None;
    }
    declared_callable(
        node,
        source,
        node.child_by_field_name(PARAMETERS_FIELD),
        node.child_by_field_name(BODY_FIELD)?,
    )
}

pub(crate) fn extract_go_callable<'tree>(
    node: Node<'tree>,
    source: &str,
) -> Option<CallableNode<'tree>> {
    if !matches!(node.kind(), FUNCTION_DECLARATION | METHOD_DECLARATION) {
        return None;
    }
    declared_callable(
        node,
        source,
        node.child_by_field_name(PARAMETERS_FIELD),
        node.child_by_field_name(BODY_FIELD)?,
    )
}

pub(crate) fn extract_java_callable<'tree>(
    node: Node<'tree>,
    source: &str,
) -> Option<CallableNode<'tree>> {
    if !matches!(
        node.kind(),
        METHOD_DECLARATION | "constructor_declaration" | "compact_constructor_declaration"
    ) {
        return None;
    }
    declared_callable(
        node,
        source,
        node.child_by_field_name(PARAMETERS_FIELD),
        node.child_by_field_name(BODY_FIELD)?,
    )
}

pub(crate) fn extract_csharp_callable<'tree>(
    node: Node<'tree>,
    source: &str,
) -> Option<CallableNode<'tree>> {
    if !matches!(
        node.kind(),
        METHOD_DECLARATION | "constructor_declaration" | "local_function_statement"
    ) {
        return None;
    }
    declared_callable(
        node,
        source,
        node.child_by_field_name(PARAMETERS_FIELD),
        node.child_by_field_name(BODY_FIELD)?,
    )
}

pub(crate) fn lean_callable_body(node: Node<'_>) -> Option<Node<'_>> {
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

// ---------------------------------------------------------------------------
// Custom top-level import counters
// ---------------------------------------------------------------------------

pub(crate) fn count_js_ts_imports(root: Node<'_>, source: &str) -> usize {
    let mut count = 0;
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        if child.kind() == "import_statement" {
            count += 1;
        } else {
            count += count_commonjs_requires(child, source);
        }
    }
    count
}

fn count_commonjs_requires(node: Node<'_>, source: &str) -> usize {
    let kind = node.kind();
    if is_js_ts_callable_kind(kind) || kind == "class_declaration" {
        return 0;
    }
    let mut count = 0;
    if kind == "call_expression"
        && let Some(callee) = node.child_by_field_name("function")
        && callee.kind() == IDENTIFIER_KIND
        && callee.utf8_text(source.as_bytes()).ok() == Some("require")
    {
        count += 1;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        count += count_commonjs_requires(child, source);
    }
    count
}

pub(crate) fn count_go_imports(root: Node<'_>, _source: &str) -> usize {
    let mut count = 0;
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        if child.kind() == "import_declaration" {
            count += count_named_descendants(child, "import_spec").max(1);
        }
    }
    count
}
