use tree_sitter::Node;

use crate::lang::{
    ANONYMOUS_CALLABLE_KINDS, ATTRIBUTE_ANNOTATION_KINDS, BRANCH_DECISION_KINDS, LanguageSpec,
    NESTING_CONTAINER_KINDS, count_record_parameters, direct_binary_operator,
};

/// Count direct type members without recursing into method/function bodies,
/// nested type declarations, or initializer/expression/anonymous-class blocks.
/// Also counts positional record components for Java and C# `record_declaration`.
pub(super) fn count_type_members(node: Node<'_>, spec: &LanguageSpec) -> usize {
    let parent_kind = node.kind();
    let mut count = if parent_kind == "record_declaration" {
        count_record_parameters(node)
    } else {
        0
    };
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        let kind = child.kind();
        if spec.type_member_kinds.contains(&kind) {
            count += 1;
            continue;
        }
        if parent_kind == "record_declaration"
            && matches!(kind, "formal_parameters" | "parameter_list")
        {
            continue;
        }
        if is_type_member_traversal_boundary(kind, parent_kind, spec) {
            continue;
        }
        count += count_type_members(child, spec);
    }
    count
}

fn is_type_member_traversal_boundary(kind: &str, parent_kind: &str, spec: &LanguageSpec) -> bool {
    spec.type_kinds.contains(&kind)
        || spec.callable_kinds.contains(&kind)
        || ANONYMOUS_CALLABLE_KINDS.contains(&kind)
        || ATTRIBUTE_ANNOTATION_KINDS.contains(&kind)
        || matches!(
            kind,
            "static_initializer"
                | "class_static_block"
                | "object_creation_expression"
                | "anonymous_object_creation_expression"
                | "new_expression"
                | "class"
                | "initializer_expression"
                | "superclasses"
                | "argument_list"
                | "modifiers"
        )
        || (kind == "block" && matches!(parent_kind, "class_body" | "enum_body_declarations"))
}

/// Compute `(cyclomatic_complexity, max_nesting_depth)` in a single AST pass over a
/// function body while respecting nested-callable boundaries.
pub(super) fn body_complexity_and_nesting(
    body: Node<'_>,
    is_root: bool,
    source: &str,
    spec: &LanguageSpec,
    want_complexity: bool,
    want_nesting: bool,
) -> (usize, usize) {
    if !want_complexity && !want_nesting {
        return (0, 0);
    }
    let mut visitor = BodyMetricsVisitor {
        source,
        spec,
        want_complexity,
        want_nesting,
        score: usize::from(want_complexity),
        max_depth: 0,
    };
    visitor.walk(body, 0, is_root);
    (visitor.score, visitor.max_depth)
}

struct BodyMetricsVisitor<'a> {
    source: &'a str,
    spec: &'a LanguageSpec,
    want_complexity: bool,
    want_nesting: bool,
    score: usize,
    max_depth: usize,
}

impl BodyMetricsVisitor<'_> {
    fn walk(&mut self, node: Node<'_>, current_depth: usize, is_root: bool) {
        if !is_root && self.spec.callable_kinds.contains(&node.kind()) {
            return;
        }
        if self.want_complexity && is_decision_node(node, self.source, self.spec) {
            self.score += 1;
        }
        let next_depth = if self.want_nesting {
            let depth = current_depth + usize::from(is_nesting_node(node));
            self.max_depth = self.max_depth.max(depth);
            depth
        } else {
            0
        };

        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.walk(child, next_depth, false);
        }
    }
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
    direct_binary_operator(node, source).is_some_and(|op| spec.is_logical_op(op))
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
