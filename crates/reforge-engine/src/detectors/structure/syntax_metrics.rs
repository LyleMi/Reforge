use tree_sitter::Node;

use crate::lang::{BRANCH_DECISION_KINDS, CallableBinding, LanguageSpec, NESTING_CONTAINER_KINDS};

use super::aggregation::node_line_span;
use super::{StructureTraversal, TypeMetric};

pub(super) struct FunctionParts<'tree> {
    pub(super) name: String,
    pub(super) parameters: Option<Node<'tree>>,
    pub(super) body: Node<'tree>,
}

pub(super) fn function_parts<'tree>(
    node: Node<'tree>,
    traversal: StructureTraversal<'_>,
) -> Option<FunctionParts<'tree>> {
    let spec = traversal.family.spec();
    let callable = spec.extract_callable(node, traversal.source)?;
    let is_anonymous = matches!(
        callable.binding,
        CallableBinding::Anonymous | CallableBinding::MemberExpression
    );
    let name = if is_anonymous {
        "<anonymous>".to_string()
    } else {
        callable.name.unwrap_or_else(|| "<anonymous>".to_string())
    };
    Some(FunctionParts {
        name,
        parameters: callable.parameters,
        body: callable.body,
    })
}

pub(super) fn type_metric(node: Node<'_>, traversal: StructureTraversal<'_>) -> Option<TypeMetric> {
    let spec = traversal.family.spec();
    let name = spec.extract_type_name(node, traversal.source)?;
    Some(TypeMetric {
        name,
        line: node.start_position().row + 1,
        lines: node_line_span(node),
        members: count_type_members(node, spec),
    })
}

/// Count direct type members without recursing into method/function bodies or
/// nested type declarations (preventing Python local assignments `x = 1` inside
/// methods from inflating class member counts).
fn count_type_members(node: Node<'_>, spec: &LanguageSpec) -> usize {
    let mut count = 0;
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        let kind = child.kind();
        if spec.type_member_kinds.contains(&kind) {
            count += 1;
            continue;
        }
        if spec.type_kinds.contains(&kind) {
            continue;
        }
        count += count_type_members(child, spec);
    }
    count
}

pub(super) fn complexity(node: Node<'_>, traversal: StructureTraversal<'_>) -> usize {
    let mut score = 1;
    add_complexity(node, traversal, traversal.family.spec(), &mut score, true);
    score
}

fn add_complexity(
    node: Node<'_>,
    traversal: StructureTraversal<'_>,
    spec: &LanguageSpec,
    score: &mut usize,
    is_root: bool,
) {
    if !is_root && is_nested_callable_boundary(node, spec) {
        return;
    }
    if is_decision_node(node, traversal.source, spec) {
        *score += 1;
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        add_complexity(child, traversal, spec, score, false);
    }
}

pub(super) fn max_nesting_depth(
    node: Node<'_>,
    current_depth: usize,
    traversal: StructureTraversal<'_>,
) -> usize {
    max_nesting_depth_inner(node, current_depth, traversal.family.spec(), true)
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
    for child in node.children(&mut cursor) {
        max_depth = max_depth.max(max_nesting_depth_inner(child, next_depth, spec, false));
    }
    max_depth
}

fn is_nested_callable_boundary(node: Node<'_>, spec: &LanguageSpec) -> bool {
    let kind = node.kind();
    spec.callable_kinds.contains(&kind) || matches!(kind, "closure_expression" | "lambda")
}

fn is_decision_node(node: Node<'_>, source: &str, spec: &LanguageSpec) -> bool {
    if !node.is_named() {
        return false;
    }
    let kind = node.kind();
    if BRANCH_DECISION_KINDS.contains(&kind)
        || matches!(kind, "conjunction_expression" | "disjunction_expression")
    {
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
/// `case_item`/`when` inside `switch`/`case`, `elif_clause` inside `if_statement`,
/// or `else if` chains whose parent is `else_clause` or Lean `if_then_else` `else` field).
fn is_nesting_node(node: Node<'_>) -> bool {
    if !node.is_named() {
        return false;
    }
    let kind = node.kind();
    if matches!(kind, "if_expression" | "if_statement")
        && node
            .parent()
            .is_some_and(|parent| parent.kind() == "else_clause")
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
