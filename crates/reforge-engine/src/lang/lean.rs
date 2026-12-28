use tree_sitter::Node;

use super::{BODY_FIELD, NAME_FIELD, child_by_kind};

pub(crate) const LEAN_LANGUAGE: &str = "lean";

pub(crate) fn is_lean_callable_kind(kind: &str) -> bool {
    matches!(
        kind,
        "def" | "theorem" | "abbrev" | "opaque" | "instance" | "where_aux_def"
    )
}

pub(crate) fn is_lean_type_kind(kind: &str) -> bool {
    matches!(kind, "structure" | "inductive")
}

pub(crate) fn lean_callable_name(node: Node<'_>, source: &str) -> Option<String> {
    node.child_by_field_name(NAME_FIELD)
        .and_then(|name| name.utf8_text(source.as_bytes()).ok())
        .map(str::to_string)
}

pub(crate) fn lean_callable_body(node: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = node.walk();
    let body_term = node
        .children_by_field_name(BODY_FIELD, &mut cursor)
        .find(|child| child.is_named());
    body_term
        .or_else(|| child_by_kind(node, "where_struct"))
        .or_else(|| child_by_kind(node, "match_alt").map(|_| node))
}

/// Inspect the enclosing `declaration` (if any) for Lean visibility/attribute modifiers.
pub(crate) fn lean_declaration_has_modifier(node: Node<'_>, source: &str, modifier: &str) -> bool {
    let decl = if node.kind() == "declaration" {
        node
    } else if let Some(parent) = node
        .parent()
        .filter(|parent| parent.kind() == "declaration")
    {
        parent
    } else {
        return false;
    };
    child_by_kind(decl, "decl_modifiers")
        .and_then(|mods| mods.utf8_text(source.as_bytes()).ok())
        .is_some_and(|text| text.split_whitespace().any(|token| token == modifier))
}

pub(crate) fn lean_declaration_has_attributes(node: Node<'_>) -> bool {
    let decl = if node.kind() == "declaration" {
        node
    } else if let Some(parent) = node
        .parent()
        .filter(|parent| parent.kind() == "declaration")
    {
        parent
    } else {
        return false;
    };
    child_by_kind(decl, "attributes").is_some()
}

pub(crate) fn lean_public_declaration(node: Node<'_>, source: &str) -> bool {
    if node.kind() != "declaration" {
        return false;
    }
    if lean_declaration_has_modifier(node, source, "private")
        || lean_declaration_has_modifier(node, source, "local")
    {
        return false;
    }
    let mut cursor = node.walk();
    node.named_children(&mut cursor).any(|child| {
        matches!(
            child.kind(),
            "def"
                | "theorem"
                | "abbrev"
                | "opaque"
                | "axiom"
                | "constant"
                | "structure"
                | "inductive"
                | "instance"
        )
    })
}
