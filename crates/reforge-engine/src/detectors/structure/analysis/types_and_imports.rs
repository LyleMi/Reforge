use tree_sitter::Node;

use crate::lang::lean::is_lean_type_kind;
use crate::lang::{
    ARROW_FUNCTION, FUNCTION_DECLARATION, FUNCTION_DEFINITION, FUNCTION_ITEM,
    GENERATOR_FUNCTION_DECLARATION, IDENTIFIER_KIND, LanguageFamily, METHOD_DECLARATION,
    METHOD_DEFINITION, has_rust_cfg_test_attribute,
};

use super::aggregation::{count_named_descendants, node_line_span};
use super::{StructureTraversal, TypeMetric};

pub(in crate::detectors::structure) fn type_metric(
    node: Node<'_>,
    traversal: StructureTraversal<'_>,
) -> Option<TypeMetric> {
    let kind = node.kind();
    let name_node = match traversal.family {
        LanguageFamily::Rust if kind == "impl_item" => node.child_by_field_name("type"),
        LanguageFamily::Rust if matches!(kind, "struct_item" | "enum_item" | "trait_item") => {
            node.child_by_field_name("name")
        }
        LanguageFamily::JavaScriptTypeScript
            if matches!(
                kind,
                "class_declaration" | "interface_declaration" | "type_alias_declaration"
            ) =>
        {
            node.child_by_field_name("name")
        }
        LanguageFamily::Python if kind == "class_definition" => node.child_by_field_name("name"),
        LanguageFamily::Go if kind == "type_spec" => node.child_by_field_name("name"),
        LanguageFamily::Java
        | LanguageFamily::CSharp
        | LanguageFamily::Kotlin
        | LanguageFamily::Lean
        | LanguageFamily::Php
        | LanguageFamily::Ruby => added_language_type_name_node(node, traversal.family),
        _ => None,
    }?;

    let name = name_node
        .utf8_text(traversal.source.as_bytes())
        .ok()?
        .to_string();
    Some(TypeMetric {
        name,
        line: node.start_position().row + 1,
        lines: node_line_span(node),
        members: count_type_members(node, traversal.family),
    })
}

fn added_language_type_name_node<'tree>(
    node: Node<'tree>,
    family: LanguageFamily,
) -> Option<Node<'tree>> {
    let kind = node.kind();
    let is_type = match family {
        LanguageFamily::Java => matches!(
            kind,
            "class_declaration"
                | "interface_declaration"
                | "enum_declaration"
                | "annotation_type_declaration"
        ),
        LanguageFamily::CSharp => matches!(
            kind,
            "class_declaration"
                | "interface_declaration"
                | "struct_declaration"
                | "record_declaration"
                | "enum_declaration"
        ),
        LanguageFamily::Kotlin => matches!(kind, "class_declaration" | "object_declaration"),
        LanguageFamily::Lean => is_lean_type_kind(kind),
        LanguageFamily::Php => matches!(
            kind,
            "class_declaration"
                | "interface_declaration"
                | "trait_declaration"
                | "enum_declaration"
        ),
        LanguageFamily::Ruby => matches!(kind, "class" | "module"),
        _ => false,
    };

    is_type.then(|| node.child_by_field_name("name")).flatten()
}

/// Count direct type members without recursing into method/function bodies or
/// nested type declarations (preventing Python local assignments `x = 1` inside
/// methods from inflating class member counts).
pub(in crate::detectors::structure) fn count_type_members(
    node: Node<'_>,
    family: LanguageFamily,
) -> usize {
    let mut count = 0;
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if is_type_member(child, family) {
            count += 1;
            continue;
        }
        if is_nested_type_declaration(child, family) {
            continue;
        }
        count += count_type_members(child, family);
    }
    count
}

fn is_nested_type_declaration(node: Node<'_>, family: LanguageFamily) -> bool {
    let kind = node.kind();
    match family {
        LanguageFamily::Rust => matches!(
            kind,
            "struct_item" | "enum_item" | "trait_item" | "impl_item"
        ),
        LanguageFamily::JavaScriptTypeScript => matches!(
            kind,
            "class_declaration" | "interface_declaration" | "type_alias_declaration"
        ),
        LanguageFamily::Python => kind == "class_definition",
        LanguageFamily::Go => kind == "type_spec",
        LanguageFamily::Java => matches!(
            kind,
            "class_declaration"
                | "interface_declaration"
                | "enum_declaration"
                | "annotation_type_declaration"
        ),
        LanguageFamily::CSharp => matches!(
            kind,
            "class_declaration"
                | "interface_declaration"
                | "struct_declaration"
                | "record_declaration"
                | "enum_declaration"
        ),
        LanguageFamily::Kotlin => matches!(kind, "class_declaration" | "object_declaration"),
        LanguageFamily::Lean => is_lean_type_kind(kind),
        LanguageFamily::Php => matches!(
            kind,
            "class_declaration"
                | "interface_declaration"
                | "trait_declaration"
                | "enum_declaration"
        ),
        LanguageFamily::Ruby => matches!(kind, "class" | "module"),
        LanguageFamily::Bash | LanguageFamily::PowerShell => false,
    }
}

pub(in crate::detectors::structure) fn is_type_member(
    node: Node<'_>,
    family: LanguageFamily,
) -> bool {
    let kind = node.kind();
    match family {
        LanguageFamily::Rust => matches!(
            kind,
            "field_declaration" | FUNCTION_ITEM | "associated_type" | "const_item"
        ),
        LanguageFamily::JavaScriptTypeScript => matches!(
            kind,
            METHOD_DEFINITION
                | "public_field_definition"
                | "field_definition"
                | "property_signature"
                | "method_signature"
        ),
        LanguageFamily::Python => matches!(kind, FUNCTION_DEFINITION | "assignment"),
        LanguageFamily::Go => matches!(kind, "field_declaration" | "method_elem"),
        LanguageFamily::Java
        | LanguageFamily::CSharp
        | LanguageFamily::Kotlin
        | LanguageFamily::Lean
        | LanguageFamily::Php
        | LanguageFamily::Ruby => added_language_type_member(kind, family),
        LanguageFamily::Bash | LanguageFamily::PowerShell => false,
    }
}

fn added_language_type_member(kind: &str, family: LanguageFamily) -> bool {
    match family {
        LanguageFamily::Java => matches!(
            kind,
            METHOD_DECLARATION
                | "constructor_declaration"
                | "compact_constructor_declaration"
                | "field_declaration"
        ),
        LanguageFamily::CSharp => matches!(
            kind,
            METHOD_DECLARATION
                | "constructor_declaration"
                | "field_declaration"
                | "property_declaration"
        ),
        LanguageFamily::Kotlin => matches!(kind, FUNCTION_DECLARATION | "property_declaration"),
        LanguageFamily::Lean => matches!(kind, "field" | "ctor_alt"),
        LanguageFamily::Php => matches!(
            kind,
            METHOD_DECLARATION | "property_declaration" | "const_declaration"
        ),
        LanguageFamily::Ruby => matches!(kind, "method" | "singleton_method"),
        _ => false,
    }
}

pub(in crate::detectors::structure) fn count_imports(
    root: Node<'_>,
    family: LanguageFamily,
    source: &str,
) -> usize {
    let mut count = 0;
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        match family {
            LanguageFamily::Rust if child.kind() == "use_declaration" => count += 1,
            LanguageFamily::JavaScriptTypeScript => {
                if child.kind() == "import_statement" {
                    count += 1;
                } else {
                    count += count_commonjs_requires(child, source);
                }
            }
            LanguageFamily::Python
                if matches!(child.kind(), "import_statement" | "import_from_statement") =>
            {
                count += 1
            }
            LanguageFamily::Go if child.kind() == "import_declaration" => {
                count += count_named_descendants(child, "import_spec").max(1);
            }
            LanguageFamily::Ruby if is_ruby_require_call(child, source) => {
                count += 1;
            }
            LanguageFamily::Java
            | LanguageFamily::CSharp
            | LanguageFamily::Kotlin
            | LanguageFamily::Lean
            | LanguageFamily::Php
                if added_language_import(child.kind(), family) =>
            {
                count += 1
            }
            _ => {}
        }
    }
    count
}

fn count_commonjs_requires(node: Node<'_>, source: &str) -> usize {
    let kind = node.kind();
    // Do not descend into function/class bodies when counting module-level imports.
    if matches!(
        kind,
        FUNCTION_DECLARATION
            | GENERATOR_FUNCTION_DECLARATION
            | ARROW_FUNCTION
            | "function_expression"
            | METHOD_DEFINITION
            | "class_declaration"
    ) {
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

fn is_ruby_require_call(node: Node<'_>, source: &str) -> bool {
    node.kind() == "call"
        && node
            .child_by_field_name("method")
            .and_then(|method| method.utf8_text(source.as_bytes()).ok())
            .is_some_and(|name| matches!(name, "require" | "require_relative"))
}

fn added_language_import(kind: &str, family: LanguageFamily) -> bool {
    matches!(
        (family, kind),
        (LanguageFamily::Java, "import_declaration")
            | (LanguageFamily::CSharp, "using_directive")
            | (LanguageFamily::Kotlin, "import_header")
            | (LanguageFamily::Lean, "import")
            | (LanguageFamily::Php, "namespace_use_declaration")
    )
}

pub(in crate::detectors::structure) fn should_skip_rust_test_module(
    node: Node<'_>,
    traversal: StructureTraversal<'_>,
) -> bool {
    traversal.family == LanguageFamily::Rust
        && !traversal.include_test_structure
        && node.kind() == "mod_item"
        && has_rust_cfg_test_attribute(node, traversal.source)
}
