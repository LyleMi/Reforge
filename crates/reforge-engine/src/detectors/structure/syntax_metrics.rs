use std::collections::BTreeSet;

use tree_sitter::Node;

use crate::lang::lean::is_lean_callable_kind;
use crate::lang::{
    ARROW_FUNCTION, BODY_FIELD, FUNCTION_DECLARATION, FUNCTION_DEFINITION, FUNCTION_ITEM,
    GENERATOR_FUNCTION_DECLARATION, IDENTIFIER_KIND, LanguageFamily, METHOD_DECLARATION,
    METHOD_DEFINITION, NAME_FIELD, PARAMETERS_FIELD, child_by_kind,
};

use super::{StructureTraversal, python_calls};

pub(super) struct FunctionParts<'tree> {
    pub(super) name: String,
    pub(super) is_anonymous: bool,
    pub(super) parameters: Option<Node<'tree>>,
    pub(super) body: Node<'tree>,
}

pub(super) fn function_parts<'tree>(
    node: Node<'tree>,
    traversal: StructureTraversal<'_>,
) -> Option<FunctionParts<'tree>> {
    let kind = node.kind();
    let source = traversal.source;
    match traversal.family {
        LanguageFamily::JavaScriptTypeScript if is_javascript_callable(kind) => {
            let explicit_name = function_name(node, source);
            let binding_name = callable_binding_name(node, source);
            let is_anonymous = explicit_name.is_none() && binding_name.is_none();
            Some(FunctionParts {
                name: explicit_name
                    .or(binding_name)
                    .unwrap_or_else(|| "<anonymous>".to_string()),
                is_anonymous,
                parameters: node.child_by_field_name(PARAMETERS_FIELD),
                body: node.child_by_field_name(BODY_FIELD)?,
            })
        }
        LanguageFamily::Kotlin if kind == FUNCTION_DECLARATION => named_function_parts(
            node,
            source,
            child_by_kind(node, "function_value_parameters"),
            child_by_kind(node, "function_body")?,
        ),
        LanguageFamily::PowerShell if kind == "function_statement" => Some(FunctionParts {
            name: child_by_kind(node, "function_name")?
                .utf8_text(source.as_bytes())
                .ok()?
                .to_string(),
            is_anonymous: false,
            parameters: child_by_kind(node, "function_parameter_declaration").or_else(|| {
                child_by_kind(node, "script_block")
                    .and_then(|block| child_by_kind(block, "param_block"))
            }),
            body: child_by_kind(node, "script_block")?,
        }),
        LanguageFamily::Lean if is_lean_callable_kind(kind) => named_function_parts(
            node,
            source,
            child_by_kind(node, "binders"),
            lean_body_node(node)?,
        ),
        family if is_standard_function_node(family, kind) => named_function_parts(
            node,
            source,
            (family != LanguageFamily::Bash)
                .then(|| node.child_by_field_name(PARAMETERS_FIELD))
                .flatten(),
            node.child_by_field_name(BODY_FIELD)?,
        ),
        _ => None,
    }
}

fn is_standard_function_node(family: LanguageFamily, kind: &str) -> bool {
    matches!(
        (family, kind),
        (LanguageFamily::Rust, FUNCTION_ITEM)
            | (
                LanguageFamily::Python | LanguageFamily::Bash,
                FUNCTION_DEFINITION
            )
            | (
                LanguageFamily::Go,
                FUNCTION_DECLARATION | METHOD_DECLARATION
            )
            | (LanguageFamily::Java, METHOD_DECLARATION)
            | (
                LanguageFamily::CSharp,
                METHOD_DECLARATION | "constructor_declaration" | "local_function_statement"
            )
            | (
                LanguageFamily::Php,
                FUNCTION_DEFINITION | METHOD_DECLARATION
            )
            | (LanguageFamily::Ruby, "method" | "singleton_method")
    )
}

fn lean_body_node(node: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = node.walk();
    node.children_by_field_name(BODY_FIELD, &mut cursor)
        .find(|child| child.is_named())
        .or_else(|| child_by_kind(node, "where_struct"))
        .or_else(|| child_by_kind(node, "match_alt").map(|_| node))
}

fn function_name(node: Node<'_>, source: &str) -> Option<String> {
    node.child_by_field_name(NAME_FIELD)
        .and_then(|name| name.utf8_text(source.as_bytes()).ok())
        .map(ToString::to_string)
}

fn named_function_parts<'tree>(
    node: Node<'tree>,
    source: &str,
    parameters: Option<Node<'tree>>,
    body: Node<'tree>,
) -> Option<FunctionParts<'tree>> {
    Some(FunctionParts {
        name: function_name(node, source)?,
        is_anonymous: false,
        parameters,
        body,
    })
}

fn callable_binding_name(node: Node<'_>, source: &str) -> Option<String> {
    let declarator = node
        .parent()
        .filter(|parent| parent.kind() == "variable_declarator")?;
    if declarator.child_by_field_name("value")?.id() != node.id() {
        return None;
    }
    let name = declarator.child_by_field_name(NAME_FIELD)?;
    (name.kind() == IDENTIFIER_KIND)
        .then(|| name.utf8_text(source.as_bytes()).ok().map(str::to_string))
        .flatten()
}

pub(super) fn is_module_scope_callable(node: Node<'_>, family: LanguageFamily) -> bool {
    if family == LanguageFamily::Python {
        return node.kind() == FUNCTION_DEFINITION
            && node
                .parent()
                .is_some_and(|parent| parent.kind() == "module");
    }
    if family != LanguageFamily::JavaScriptTypeScript || node.kind() == METHOD_DEFINITION {
        return false;
    }
    let mut parent = node.parent();
    if matches!(node.kind(), ARROW_FUNCTION | "function_expression") {
        let Some(declarator) = parent.filter(|parent| parent.kind() == "variable_declarator")
        else {
            return false;
        };
        parent = declarator.parent();
    }
    while parent.is_some_and(|node| {
        matches!(
            node.kind(),
            "lexical_declaration" | "variable_declaration" | "export_statement"
        )
    }) {
        parent = parent.and_then(|node| node.parent());
    }
    parent.is_some_and(|node| node.kind() == "program")
}

pub(super) fn direct_identifier_calls(
    body: Node<'_>,
    traversal: StructureTraversal<'_>,
) -> BTreeSet<String> {
    if traversal.family == LanguageFamily::Python {
        return python_calls::calls(body, traversal.source);
    }
    if traversal.family != LanguageFamily::JavaScriptTypeScript {
        return BTreeSet::new();
    }
    let mut calls = BTreeSet::new();
    collect_direct_identifier_calls(body, traversal.source, &mut calls, true);
    calls
}

fn collect_direct_identifier_calls(
    node: Node<'_>,
    source: &str,
    calls: &mut BTreeSet<String>,
    is_root: bool,
) {
    if !is_root && is_javascript_callable(node.kind()) {
        return;
    }
    if node.kind() == "call_expression"
        && let Some(callee) = node.child_by_field_name("function")
        && callee.kind() == IDENTIFIER_KIND
        && let Ok(name) = callee.utf8_text(source.as_bytes())
    {
        calls.insert(name.to_string());
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_direct_identifier_calls(child, source, calls, false);
    }
}

fn is_javascript_callable(kind: &str) -> bool {
    matches!(
        kind,
        FUNCTION_DECLARATION
            | GENERATOR_FUNCTION_DECLARATION
            | METHOD_DEFINITION
            | ARROW_FUNCTION
            | "function_expression"
    )
}

pub(super) fn collect_local_call_bindings(
    node: Node<'_>,
    traversal: StructureTraversal<'_>,
    bindings: &mut BTreeSet<String>,
    is_root: bool,
) {
    if traversal.family == LanguageFamily::Python {
        python_calls::bindings(node, traversal.source, bindings);
        return;
    }
    if traversal.family != LanguageFamily::JavaScriptTypeScript {
        return;
    }
    if !is_root && is_javascript_callable(node.kind()) {
        if matches!(
            node.kind(),
            FUNCTION_DECLARATION | GENERATOR_FUNCTION_DECLARATION
        ) && let Some(name) = function_name(node, traversal.source)
        {
            bindings.insert(name);
        }
        return;
    }
    if node.kind() == "variable_declarator"
        && let Some(name) = node.child_by_field_name(NAME_FIELD)
        && name.kind() == IDENTIFIER_KIND
        && let Ok(name) = name.utf8_text(traversal.source.as_bytes())
    {
        bindings.insert(name.to_string());
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_local_call_bindings(child, traversal, bindings, false);
    }
}

pub(super) fn complexity(node: Node<'_>, traversal: StructureTraversal<'_>) -> usize {
    let mut score = 1;
    add_complexity(node, traversal, &mut score);
    score
}

fn add_complexity(node: Node<'_>, traversal: StructureTraversal<'_>, score: &mut usize) {
    if is_decision_node(node, traversal) {
        *score += 1;
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        add_complexity(child, traversal, score);
    }
}

pub(super) fn max_nesting_depth(node: Node<'_>, current_depth: usize) -> usize {
    let next_depth = current_depth + usize::from(is_nesting_node(node));
    let mut max_depth = next_depth;
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        max_depth = max_depth.max(max_nesting_depth(child, next_depth));
    }
    max_depth
}

fn is_decision_node(node: Node<'_>, traversal: StructureTraversal<'_>) -> bool {
    if !node.is_named() {
        return false;
    }
    let kind = node.kind();
    if is_branch_decision_kind(kind) {
        return true;
    }
    if matches!(kind, "conjunction_expression" | "disjunction_expression") {
        return true;
    }
    if kind == "list" && traversal.family == LanguageFamily::Bash {
        return direct_logical_operator(node, traversal);
    }
    if kind != "binary_expression" && kind != "boolean_operator" && kind != "binary_op" {
        return false;
    }
    direct_logical_operator(node, traversal)
}

/// Inspect ONLY the direct operator child of a `binary_expression` /
/// `boolean_operator` / `binary_op` node so nested `&&`/`||` inside
/// sub-expressions or string literals are never double-counted on enclosing
/// arithmetic/comparison nodes.
fn direct_logical_operator(node: Node<'_>, traversal: StructureTraversal<'_>) -> bool {
    let bytes = traversal.source.as_bytes();
    if let Some(op_node) = node
        .child_by_field_name("operator")
        .or_else(|| node.child_by_field_name("op"))
        && let Ok(text) = op_node.utf8_text(bytes)
    {
        return is_logical_operator_token(text.trim(), traversal.family);
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if !child.is_named()
            && let Ok(text) = child.utf8_text(bytes)
            && is_logical_operator_token(text.trim(), traversal.family)
        {
            return true;
        }
    }
    false
}

fn is_logical_operator_token(op: &str, family: LanguageFamily) -> bool {
    match op {
        "&&" | "||" => true,
        "and" | "or" => matches!(
            family,
            LanguageFamily::Python | LanguageFamily::Ruby | LanguageFamily::Php
        ),
        "∧" | "∨" | "/\\" | "\\/" => family == LanguageFamily::Lean,
        _ if family == LanguageFamily::PowerShell => {
            op.eq_ignore_ascii_case("-and") || op.eq_ignore_ascii_case("-or")
        }
        _ => false,
    }
}

fn is_branch_decision_kind(kind: &str) -> bool {
    matches!(
        kind,
        "if_expression"
            | "if_statement"
            | "elif_clause"
            | "for_expression"
            | "for_statement"
            | "foreach_statement"
            | "while_expression"
            | "while_statement"
            | "do_statement"
            | "loop_expression"
            | "match_expression"
            | "switch_statement"
            | "switch_case"
            | "case_clause"
            | "case_item"
            | "catch_clause"
            | "except_clause"
            | "conditional_expression"
            | "if"
            | "unless"
            | "for"
            | "while"
            | "case"
            | "when"
            | "rescue"
            | "case_statement"
            | "if_then_else"
            | "match"
            | "for_loop"
            | "do_try"
            | "by_cases"
            | "induction"
            | "tactic_case"
    )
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
    matches!(
        kind,
        "if_expression"
            | "if_statement"
            | "for_expression"
            | "for_statement"
            | "foreach_statement"
            | "while_expression"
            | "while_statement"
            | "do_statement"
            | "loop_expression"
            | "match_expression"
            | "switch_statement"
            | "try_statement"
            | "if"
            | "unless"
            | "for"
            | "while"
            | "case"
            | "case_statement"
            | "if_then_else"
            | "match"
            | "for_loop"
            | "do_try"
            | "induction"
    )
}
