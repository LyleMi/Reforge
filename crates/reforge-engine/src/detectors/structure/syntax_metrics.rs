use tree_sitter::Node;

use crate::lang::{BRANCH_DECISION_KINDS, LanguageSpec, NESTING_CONTAINER_KINDS};

use super::TypeMetric;

pub(super) struct FunctionParts<'tree> {
    pub(super) name: String,
    pub(super) parameters: Option<Node<'tree>>,
    pub(super) body: Node<'tree>,
}

pub(super) fn node_line_span(node: Node<'_>) -> usize {
    node.end_position()
        .row
        .saturating_sub(node.start_position().row)
        + 1
}

pub(super) fn function_parts<'tree>(
    node: Node<'tree>,
    source: &str,
    spec: &'static LanguageSpec,
) -> Option<FunctionParts<'tree>> {
    let callable = spec.extract_callable(node, source)?;
    Some(FunctionParts {
        name: callable.name.unwrap_or_else(|| "<anonymous>".to_string()),
        parameters: callable.parameters,
        body: callable.body,
    })
}

pub(super) fn type_metric(node: Node<'_>, source: &str, spec: &LanguageSpec) -> Option<TypeMetric> {
    let name = spec.extract_type_name(node, source)?;
    Some(TypeMetric {
        name,
        line: node.start_position().row + 1,
        lines: node_line_span(node),
        members: count_type_members(node, spec),
    })
}

/// Count direct type members without recursing into method/function bodies,
/// nested type declarations, or initializer/expression/anonymous-class blocks.
/// Also counts positional record components for Java and C# `record_declaration`.
fn count_type_members(node: Node<'_>, spec: &LanguageSpec) -> usize {
    let mut count = 0;
    let parent_kind = node.kind();
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        let kind = child.kind();
        if spec.type_member_kinds.contains(&kind) {
            count += 1;
            continue;
        }
        if parent_kind == "record_declaration" {
            if kind == "formal_parameters" {
                count +=
                    count_direct_named_children(child, &["formal_parameter", "spread_parameter"]);
                continue;
            }
            if kind == "parameter_list" {
                count += count_direct_named_children(child, &["parameter"]);
                continue;
            }
        }
        if is_type_member_traversal_boundary(kind, parent_kind, spec) {
            continue;
        }
        count += count_type_members(child, spec);
    }
    count
}

fn count_direct_named_children(node: Node<'_>, kinds: &[&str]) -> usize {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|child| kinds.contains(&child.kind()))
        .count()
}

fn is_type_member_traversal_boundary(kind: &str, parent_kind: &str, spec: &LanguageSpec) -> bool {
    spec.type_kinds.contains(&kind)
        || spec.callable_kinds.contains(&kind)
        || matches!(
            kind,
            "static_initializer"
                | "class_static_block"
                | "object_creation_expression"
                | "anonymous_object_creation_expression"
                | "new_expression"
                | "class"
                | "closure_expression"
                | "lambda"
                | "lambda_expression"
                | "anonymous_method_expression"
                | "func_literal"
                | "initializer_expression"
                | "superclasses"
                | "argument_list"
                | "decorator"
                | "modifiers"
                | "attribute_list"
                | "attribute_item"
        )
        || (kind == "block" && matches!(parent_kind, "class_body" | "enum_body_declarations"))
}

pub(super) fn complexity(
    node: Node<'_>,
    is_root: bool,
    source: &str,
    spec: &LanguageSpec,
) -> usize {
    let mut score = 1;
    add_complexity(node, source, spec, &mut score, is_root);
    score
}

fn add_complexity(
    node: Node<'_>,
    source: &str,
    spec: &LanguageSpec,
    score: &mut usize,
    is_root: bool,
) {
    if !is_root && is_nested_callable_boundary(node, spec) {
        return;
    }
    if is_decision_node(node, source, spec) {
        *score += 1;
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        add_complexity(child, source, spec, score, false);
    }
}

pub(super) fn max_nesting_depth(node: Node<'_>, is_root: bool, spec: &LanguageSpec) -> usize {
    max_nesting_depth_inner(node, 0, spec, is_root)
}

fn max_nesting_depth_inner(
    node: Node<'_>,
    current_depth: usize,
    spec: &LanguageSpec,
    is_root: bool,
) -> usize {
    if !is_root && is_nested_callable_boundary(node, spec) {
        return current_depth;
    }
    let next_depth = current_depth + usize::from(is_nesting_node(node));
    let mut max_depth = next_depth;
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        max_depth = max_depth.max(max_nesting_depth_inner(child, next_depth, spec, false));
    }
    max_depth
}

fn is_nested_callable_boundary(node: Node<'_>, spec: &LanguageSpec) -> bool {
    spec.callable_kinds.contains(&node.kind())
}

fn is_decision_node(node: Node<'_>, source: &str, spec: &LanguageSpec) -> bool {
    if !node.is_named() {
        return false;
    }
    let kind = node.kind();
    if BRANCH_DECISION_KINDS.contains(&kind) {
        return true;
    }
    if matches!(kind, "binary_expression" | "boolean_operator" | "binary_op") {
        return direct_logical_operator(node, source, spec);
    }
    false
}

/// Inspect ONLY the direct operator child of a `binary_expression` /
/// `boolean_operator` / `binary_op` node so nested `&&`/`||` inside
/// sub-expressions or string literals are never double-counted on enclosing
/// arithmetic/comparison nodes.
fn direct_logical_operator(node: Node<'_>, source: &str, spec: &LanguageSpec) -> bool {
    let bytes = source.as_bytes();
    if let Some(op_node) = node
        .child_by_field_name("operator")
        .or_else(|| node.child_by_field_name("op"))
        && let Ok(text) = op_node.utf8_text(bytes)
    {
        return spec.is_logical_op(text.trim());
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if !child.is_named()
            && let Ok(text) = child.utf8_text(bytes)
            && spec.is_logical_op(text.trim())
        {
            return true;
        }
    }
    false
}

/// Only count structural nesting containers — never child branch clauses
/// (`catch_clause`/`except_clause` inside `try_statement`, `case_clause`/
/// `switch_case` inside `switch`/`match`, `elif_clause` inside `if_statement`,
/// or `else if` chains whose parent is `else_clause`, `if_statement`'s
/// `alternative` field in Go/Java/C#, or Lean `if_then_else`'s `else` field).
fn is_nesting_node(node: Node<'_>) -> bool {
    if !node.is_named() {
        return false;
    }
    let kind = node.kind();
    if matches!(kind, "if_expression" | "if_statement")
        && node.parent().is_some_and(|parent| {
            parent.kind() == "else_clause"
                || (parent.kind() == "if_statement"
                    && parent
                        .child_by_field_name("alternative")
                        .is_some_and(|alt| alt.id() == node.id()))
        })
    {
        return false;
    }
    if kind == "if_then_else"
        && node.parent().is_some_and(|parent| {
            parent.kind() == "if_then_else"
                && parent
                    .child_by_field_name("else")
                    .is_some_and(|else_branch| else_branch.id() == node.id())
        })
    {
        return false;
    }
    NESTING_CONTAINER_KINDS.contains(&kind)
}
