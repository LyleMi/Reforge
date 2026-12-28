use tree_sitter::Node;

use crate::lang::lean::lean_public_declaration;
use crate::lang::{
    FUNCTION_DECLARATION, FUNCTION_DEFINITION, FUNCTION_ITEM, LanguageFamily, METHOD_DECLARATION,
    child_by_kind,
};

use super::StructureTraversal;
use super::types_and_imports::should_skip_rust_test_module;

pub(in crate::detectors::structure) fn count_public_items(
    root: Node<'_>,
    traversal: StructureTraversal<'_>,
) -> usize {
    count_public_items_in_scope(root, traversal)
}

fn count_public_items_in_scope(scope: Node<'_>, traversal: StructureTraversal<'_>) -> usize {
    let mut count = 0;
    let mut cursor = scope.walk();
    for child in scope.named_children(&mut cursor) {
        if should_skip_rust_test_module(child, traversal) {
            continue;
        }

        if traversal.family == LanguageFamily::CSharp
            && matches!(
                child.kind(),
                "namespace_declaration" | "file_scoped_namespace_declaration" | "declaration_list"
            )
        {
            count += count_public_items_in_scope(child, traversal);
            continue;
        }

        if traversal.family == LanguageFamily::Java && is_java_type_declaration(child.kind()) {
            if has_public_modifier(child, traversal.source) {
                count += 1;
                count += count_java_public_members(child, traversal.source);
            }
            continue;
        }

        count += match traversal.family {
            LanguageFamily::Rust if rust_public_item(child, traversal.source) => 1,
            LanguageFamily::JavaScriptTypeScript if child.kind() == "export_statement" => 1,
            LanguageFamily::Python if python_public_item(child, traversal.source) => 1,
            LanguageFamily::Go if go_public_item(child, traversal.source) => 1,
            LanguageFamily::Java
            | LanguageFamily::CSharp
            | LanguageFamily::Kotlin
            | LanguageFamily::Lean
            | LanguageFamily::Php
            | LanguageFamily::Ruby
                if added_language_public_item(child, traversal) =>
            {
                1
            }
            _ => 0,
        };
    }
    count
}

fn is_java_type_declaration(kind: &str) -> bool {
    matches!(
        kind,
        "class_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "record_declaration"
            | "annotation_type_declaration"
    )
}

fn count_java_public_members(type_node: Node<'_>, source: &str) -> usize {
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
        if is_java_type_declaration(kind) {
            if has_public_modifier(member, source)
                || (is_interface && !has_private_modifier(member, source))
            {
                count += 1;
                count += count_java_public_members(member, source);
            }
            continue;
        }
        let is_member_decl = matches!(
            kind,
            METHOD_DECLARATION
                | "constructor_declaration"
                | "compact_constructor_declaration"
                | "field_declaration"
                | "constant_declaration"
                | "annotation_type_element_declaration"
        );
        if is_member_decl
            && (has_public_modifier(member, source)
                || (is_interface && !has_private_modifier(member, source)))
        {
            count += 1;
        }
    }
    count
}

fn added_language_public_item(node: Node<'_>, traversal: StructureTraversal<'_>) -> bool {
    match traversal.family {
        LanguageFamily::Java | LanguageFamily::CSharp => {
            has_public_modifier(node, traversal.source)
        }
        LanguageFamily::Kotlin => kotlin_public_item(node, traversal.source),
        LanguageFamily::Lean => lean_public_declaration(node, traversal.source),
        LanguageFamily::Php => php_public_item(node, traversal.source),
        LanguageFamily::Ruby => ruby_public_item(node),
        _ => false,
    }
}

/// Only bare `pub` exposes an item outside the crate; crate/module-restricted
/// visibilities (`pub(crate)`, `pub(super)`, `pub(in ...)`) are NOT public API.
fn rust_public_item(node: Node<'_>, source: &str) -> bool {
    matches!(
        node.kind(),
        FUNCTION_ITEM
            | "struct_item"
            | "enum_item"
            | "trait_item"
            | "type_item"
            | "const_item"
            | "static_item"
            | "mod_item"
            | "use_declaration"
    ) && has_unrestricted_rust_pub_visibility(node, source)
}

fn has_unrestricted_rust_pub_visibility(node: Node<'_>, source: &str) -> bool {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).any(|child| {
        child.kind() == "visibility_modifier"
            && child
                .utf8_text(source.as_bytes())
                .ok()
                .is_some_and(|text| text.trim() == "pub")
    })
}

fn python_public_item(node: Node<'_>, source: &str) -> bool {
    if !matches!(node.kind(), FUNCTION_DEFINITION | "class_definition") {
        return false;
    }

    node.child_by_field_name("name")
        .and_then(|name| name.utf8_text(source.as_bytes()).ok())
        .is_some_and(|name| !name.starts_with('_'))
}

fn go_public_item(node: Node<'_>, source: &str) -> bool {
    if !matches!(
        node.kind(),
        FUNCTION_DECLARATION | METHOD_DECLARATION | "type_declaration"
    ) {
        return false;
    }

    node.child_by_field_name("name")
        .or_else(|| {
            let mut cursor = node.walk();
            node.named_children(&mut cursor)
                .find(|child| child.kind() == "type_spec")
                .and_then(|spec| spec.child_by_field_name("name"))
        })
        .and_then(|name| name.utf8_text(source.as_bytes()).ok())
        .is_some_and(is_exported_go_identifier)
}

fn is_exported_go_identifier(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|character| character.is_uppercase())
}

fn has_public_modifier(node: Node<'_>, source: &str) -> bool {
    child_by_kind(node, "modifiers")
        .or_else(|| child_by_kind(node, "modifier"))
        .and_then(|modifiers| modifiers.utf8_text(source.as_bytes()).ok())
        .is_some_and(|text| text.split_whitespace().any(|token| token == "public"))
}

fn has_private_modifier(node: Node<'_>, source: &str) -> bool {
    child_by_kind(node, "modifiers")
        .or_else(|| child_by_kind(node, "modifier"))
        .and_then(|modifiers| modifiers.utf8_text(source.as_bytes()).ok())
        .is_some_and(|text| text.split_whitespace().any(|token| token == "private"))
}

fn kotlin_public_item(node: Node<'_>, source: &str) -> bool {
    if !matches!(
        node.kind(),
        FUNCTION_DECLARATION | "class_declaration" | "object_declaration"
    ) {
        return false;
    }

    child_by_kind(node, "modifiers")
        .and_then(|modifiers| modifiers.utf8_text(source.as_bytes()).ok())
        .is_none_or(|text| {
            !text
                .split_whitespace()
                .any(|token| matches!(token, "private" | "internal" | "protected"))
        })
}

fn php_public_item(node: Node<'_>, source: &str) -> bool {
    match node.kind() {
        FUNCTION_DEFINITION
        | "class_declaration"
        | "interface_declaration"
        | "trait_declaration"
        | "enum_declaration" => true,
        METHOD_DECLARATION => node
            .utf8_text(source.as_bytes())
            .ok()
            .is_none_or(|text| !text.split_whitespace().any(|token| token == "private")),
        _ => false,
    }
}

fn ruby_public_item(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "class" | "module" | "method" | "singleton_method"
    )
}
