//! Per-language public-API item counters wired into `LanguageSpec::count_public_items`.

use tree_sitter::Node;

use super::ast::{
    FUNCTION_DECLARATION, FUNCTION_DEFINITION, METHOD_DECLARATION, NAME_FIELD, RustVisibility,
    child_by_kind, lean_declaration_has_modifier, rust_visibility,
};

pub(crate) fn has_unrestricted_rust_pub_visibility(node: Node<'_>, source: &str) -> bool {
    rust_visibility(node, source) == Some(RustVisibility::Public)
}

pub(crate) fn count_js_ts_public_items(root: Node<'_>, _source: &str) -> usize {
    let mut cursor = root.walk();
    root.named_children(&mut cursor)
        .filter(|child| child.kind() == "export_statement")
        .count()
}

pub(crate) fn count_python_public_items(root: Node<'_>, source: &str) -> usize {
    let mut cursor = root.walk();
    root.named_children(&mut cursor)
        .filter(|child| {
            matches!(child.kind(), FUNCTION_DEFINITION | "class_definition")
                && child
                    .child_by_field_name(NAME_FIELD)
                    .and_then(|name| name.utf8_text(source.as_bytes()).ok())
                    .is_some_and(|name| !name.starts_with('_'))
        })
        .count()
}

pub(crate) fn count_go_public_items(root: Node<'_>, source: &str) -> usize {
    let mut count = 0;
    let mut cursor = root.walk();
    for child in root.named_children(&mut cursor) {
        match child.kind() {
            FUNCTION_DECLARATION | METHOD_DECLARATION => {
                if child
                    .child_by_field_name(NAME_FIELD)
                    .and_then(|name| name.utf8_text(source.as_bytes()).ok())
                    .is_some_and(|name| name.chars().next().is_some_and(char::is_uppercase))
                {
                    count += 1;
                }
            }
            "type_declaration" => {
                let mut inner = child.walk();
                for spec_node in child.named_children(&mut inner) {
                    if matches!(spec_node.kind(), "type_spec" | "type_alias")
                        && spec_node
                            .child_by_field_name(NAME_FIELD)
                            .and_then(|name| name.utf8_text(source.as_bytes()).ok())
                            .is_some_and(|name| name.chars().next().is_some_and(char::is_uppercase))
                    {
                        count += 1;
                    }
                }
            }
            _ => {}
        }
    }
    count
}

pub(crate) fn count_java_public_items(
    root: Node<'_>,
    source: &str,
    type_kinds: &[&str],
    member_kinds: &[&str],
) -> usize {
    let mut count = 0;
    let mut cursor = root.walk();
    for child in root.named_children(&mut cursor) {
        if is_java_type_decl(child.kind(), type_kinds) {
            if has_modifier_token(child, source, "public") {
                count += 1;
                count += count_java_public_members(child, source, type_kinds, member_kinds);
            }
        } else if has_modifier_token(child, source, "public") {
            count += 1;
        }
    }
    count
}

fn is_java_type_decl(kind: &str, type_kinds: &[&str]) -> bool {
    type_kinds.contains(&kind) || kind == "record_declaration"
}

fn count_java_public_members(
    type_node: Node<'_>,
    source: &str,
    type_kinds: &[&str],
    member_kinds: &[&str],
) -> usize {
    let is_interface = type_node.kind() == "interface_declaration";
    let Some(body) = child_by_kind(type_node, "class_body")
        .or_else(|| child_by_kind(type_node, "interface_body"))
        .or_else(|| child_by_kind(type_node, "enum_body"))
        .or_else(|| child_by_kind(type_node, "annotation_type_body"))
    else {
        return 0;
    };
    let mut count = 0;
    let mut cursor = body.walk();
    for member in body.named_children(&mut cursor) {
        let kind = member.kind();
        let is_exposed = has_modifier_token(member, source, "public")
            || (is_interface && !has_modifier_token(member, source, "private"));
        if is_java_type_decl(kind, type_kinds) {
            if is_exposed {
                count += 1;
                count += count_java_public_members(member, source, type_kinds, member_kinds);
            }
            continue;
        }
        let is_member = member_kinds.contains(&kind)
            || matches!(
                kind,
                "constant_declaration" | "annotation_type_element_declaration"
            );
        if is_member && is_exposed {
            count += 1;
        }
    }
    count
}

pub(crate) fn count_csharp_public_items(scope: Node<'_>, source: &str) -> usize {
    let mut count = 0;
    let mut cursor = scope.walk();
    for child in scope.named_children(&mut cursor) {
        if matches!(
            child.kind(),
            "namespace_declaration" | "file_scoped_namespace_declaration" | "declaration_list"
        ) {
            count += count_csharp_public_items(child, source);
        } else if has_modifier_token(child, source, "public") {
            count += 1;
        }
    }
    count
}

fn has_modifier_token(node: Node<'_>, source: &str, token: &str) -> bool {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).any(|child| {
        matches!(child.kind(), "modifiers" | "modifier")
            && child
                .utf8_text(source.as_bytes())
                .ok()
                .is_some_and(|text| text.split_whitespace().any(|word| word == token))
    })
}

pub(crate) fn count_lean_public_items(
    root: Node<'_>,
    source: &str,
    callable_kinds: &[&str],
    type_kinds: &[&str],
) -> usize {
    let mut cursor = root.walk();
    root.named_children(&mut cursor)
        .filter(|child| {
            if child.kind() != "declaration"
                || lean_declaration_has_modifier(*child, source, "private")
                || lean_declaration_has_modifier(*child, source, "local")
            {
                return false;
            }
            let mut inner = child.walk();
            child.named_children(&mut inner).any(|decl| {
                let kind = decl.kind();
                callable_kinds.contains(&kind)
                    || type_kinds.contains(&kind)
                    || matches!(kind, "axiom" | "constant")
            })
        })
        .count()
}
