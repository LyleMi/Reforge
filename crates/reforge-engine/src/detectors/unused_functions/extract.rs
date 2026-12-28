use std::collections::{BTreeMap, HashMap};

use tree_sitter::Node;

use crate::lang::lean::{lean_declaration_has_attributes, lean_declaration_has_modifier};
use crate::lang::{
    FUNCTION_DECLARATION, FUNCTION_DEFINITION, FUNCTION_ITEM, GENERATOR_FUNCTION_DECLARATION,
    IDENTIFIER_KIND, LanguageFamily, METHOD_DECLARATION, NAME_FIELD, has_ancestor_kind,
    has_rust_cfg_test_attribute, rust_attributes_before,
};

#[derive(Debug, Clone)]
pub(super) struct FunctionDefinition {
    pub(super) family: LanguageFamily,
    pub(super) name: String,
    pub(super) file_index: usize,
    pub(super) line: usize,
    pub(super) start_byte: usize,
    pub(super) end_byte: usize,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct IdentifierReference {
    pub(super) file_index: usize,
    pub(super) byte: usize,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct UnusedFunctionContext<'a> {
    pub(super) source: &'a str,
    pub(super) file_index: usize,
    pub(super) family: LanguageFamily,
    pub(super) collect_candidates: bool,
}

pub(super) fn collect_unused_function_inputs(
    node: Node<'_>,
    context: UnusedFunctionContext<'_>,
    definitions: &mut Vec<FunctionDefinition>,
    references: &mut BTreeMap<LanguageFamily, HashMap<String, Vec<IdentifierReference>>>,
) {
    if context.family == LanguageFamily::Rust && node.kind() == "attribute_item" {
        for name in rust_serde_callback_names(node, context.source) {
            references
                .entry(context.family)
                .or_default()
                .entry(name)
                .or_default()
                .push(IdentifierReference {
                    file_index: context.file_index,
                    byte: node.start_byte(),
                });
        }
    }
    if let Some(name) = reference_identifier_text(node, context) {
        if context.family == LanguageFamily::Lean
            && let Some((_, tail)) = name.rsplit_once('.')
            && is_reference_name(tail)
        {
            references
                .entry(context.family)
                .or_default()
                .entry(tail.to_string())
                .or_default()
                .push(IdentifierReference {
                    file_index: context.file_index,
                    byte: node.start_byte(),
                });
        }
        references
            .entry(context.family)
            .or_default()
            .entry(name)
            .or_default()
            .push(IdentifierReference {
                file_index: context.file_index,
                byte: node.start_byte(),
            });
    }

    if context.collect_candidates
        && !is_inside_rust_test_module(node, context)
        && let Some(definition) = function_definition(node, context)
    {
        definitions.push(definition);
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_unused_function_inputs(child, context, definitions, references);
    }
}

fn rust_serde_callback_names(node: Node<'_>, source: &str) -> Vec<String> {
    let Ok(attribute) = node.utf8_text(source.as_bytes()) else {
        return Vec::new();
    };
    if !attribute.contains("serde") {
        return Vec::new();
    }
    const KEYS: [&str; 5] = [
        "serialize_with",
        "deserialize_with",
        "default",
        "skip_serializing_if",
        "getter",
    ];
    let mut names = Vec::new();
    for key in KEYS {
        let mut remaining = attribute;
        while let Some(index) = remaining.find(key) {
            remaining = &remaining[index + key.len()..];
            let Some(equals) = remaining.find('=') else {
                break;
            };
            let value = remaining[equals + 1..].trim_start();
            let Some(value) = value.strip_prefix('"') else {
                continue;
            };
            let Some(end) = value.find('"') else { break };
            let path = &value[..end];
            if let Some(name) = path
                .rsplit("::")
                .next()
                .filter(|name| is_reference_name(name))
            {
                names.push(name.to_string());
            }
            remaining = &value[end + 1..];
        }
    }
    names.sort();
    names.dedup();
    names
}

fn reference_identifier_text(node: Node<'_>, context: UnusedFunctionContext<'_>) -> Option<String> {
    if node.kind() != IDENTIFIER_KIND || is_non_reference_identifier(node, context) {
        return None;
    }

    node.utf8_text(context.source.as_bytes())
        .ok()
        .filter(|name| is_reference_name(name))
        .map(ToString::to_string)
}

/// Exclude AST positions that declare a symbol/parameter/field/variable or
/// access an unrelated instance field/keyword argument, rather than referencing
/// a candidate function.
fn is_non_reference_identifier(node: Node<'_>, context: UnusedFunctionContext<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    is_definition_name_site(node, parent)
        || is_binding_declaration_site(node, parent, context.family)
        || is_language_non_reference_site(node, parent, context)
}

fn is_definition_name_site(node: Node<'_>, parent: Node<'_>) -> bool {
    matches!(
        parent.kind(),
        FUNCTION_ITEM
            | FUNCTION_DECLARATION
            | GENERATOR_FUNCTION_DECLARATION
            | FUNCTION_DEFINITION
            | METHOD_DECLARATION
            | "method_definition"
            | "local_function_statement"
            | "class_declaration"
            | "class_definition"
            | "struct_item"
            | "enum_item"
            | "trait_item"
            | "interface_declaration"
            | "type_spec"
            | "field_declaration"
            | "property_declaration"
            | "def"
            | "theorem"
            | "abbrev"
            | "opaque"
            | "instance"
            | "where_aux_def"
            | "structure"
            | "inductive"
            | "field"
            | "ctor"
            | "ctor_alt"
            | "import"
            | "namespace"
            | "section"
            | "end"
    ) && parent
        .child_by_field_name(NAME_FIELD)
        .is_some_and(|n| n.id() == node.id())
}

fn is_language_non_reference_site(
    node: Node<'_>,
    parent: Node<'_>,
    context: UnusedFunctionContext<'_>,
) -> bool {
    let pk = parent.kind();
    match context.family {
        LanguageFamily::Python => is_python_non_reference_site(node, parent, pk, context.source),
        LanguageFamily::CSharp => {
            pk == "member_access_expression"
                && parent
                    .child_by_field_name("name")
                    .is_some_and(|n| n.id() == node.id())
                && parent
                    .child_by_field_name("expression")
                    .and_then(|expr| expr.utf8_text(context.source.as_bytes()).ok())
                    .is_some_and(|expr| expr.trim() != "this")
                && !parent
                    .parent()
                    .is_some_and(|gp| gp.kind() == "invocation_expression")
        }
        _ => false,
    }
}

fn is_python_non_reference_site(node: Node<'_>, parent: Node<'_>, pk: &str, source: &str) -> bool {
    if pk == "keyword_argument"
        && parent
            .child_by_field_name("name")
            .is_some_and(|n| n.id() == node.id())
    {
        return true;
    }
    pk == "attribute"
        && parent
            .child_by_field_name("attribute")
            .is_some_and(|n| n.id() == node.id())
        && parent
            .child_by_field_name("object")
            .and_then(|obj| obj.utf8_text(source.as_bytes()).ok())
            .is_some_and(|obj| matches!(obj.trim(), "self" | "cls"))
}

fn is_binding_declaration_site(node: Node<'_>, parent: Node<'_>, family: LanguageFamily) -> bool {
    let pk = parent.kind();
    match family {
        LanguageFamily::Rust => {
            (matches!(pk, "parameter" | "let_declaration" | "for_expression")
                && parent
                    .child_by_field_name("pattern")
                    .is_some_and(|p| p.id() == node.id()))
                || pk == "closure_parameters"
        }
        LanguageFamily::JavaScriptTypeScript => {
            matches!(
                pk,
                "formal_parameters" | "required_parameter" | "optional_parameter"
            ) || (pk == "variable_declarator"
                && parent
                    .child_by_field_name(NAME_FIELD)
                    .is_some_and(|n| n.id() == node.id()))
        }
        LanguageFamily::Python => {
            matches!(
                pk,
                "parameters" | "list_splat_pattern" | "dictionary_splat_pattern"
            ) || (matches!(
                pk,
                "typed_parameter" | "default_parameter" | "typed_default_parameter"
            ) && parent
                .child_by_field_name("name")
                .or_else(|| parent.named_child(0))
                .is_some_and(|n| n.id() == node.id()))
        }
        LanguageFamily::Go => {
            (pk == "parameter_declaration"
                && parent
                    .child_by_field_name(NAME_FIELD)
                    .is_some_and(|n| n.id() == node.id()))
                || (pk == "var_spec"
                    && parent
                        .child_by_field_name(NAME_FIELD)
                        .is_some_and(|n| n.id() == node.id()))
        }
        LanguageFamily::CSharp => {
            matches!(pk, "parameter" | "variable_declarator")
                && parent
                    .child_by_field_name(NAME_FIELD)
                    .is_some_and(|n| n.id() == node.id())
        }
        LanguageFamily::Lean => {
            matches!(pk, "binders" | "tuple_binder" | "anon_ctor_binder")
                || (matches!(
                    pk,
                    "explicit_binder"
                        | "implicit_binder"
                        | "strict_implicit_binder"
                        | "instance_binder"
                        | "let"
                        | "have"
                        | "for_loop"
                        | "block_assign"
                ) && parent
                    .child_by_field_name(NAME_FIELD)
                    .is_some_and(|n| n.id() == node.id()))
        }
        _ => false,
    }
}

fn is_reference_name(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|character| character == '_' || character.is_alphabetic())
}

fn function_definition(
    node: Node<'_>,
    context: UnusedFunctionContext<'_>,
) -> Option<FunctionDefinition> {
    let name_node = candidate_name_node(node, context)?;
    let name = name_node.utf8_text(context.source.as_bytes()).ok()?;
    if should_skip_function_name(name) || is_public_or_exported_function(node, name, context) {
        return None;
    }

    Some(FunctionDefinition {
        family: context.family,
        name: name.to_string(),
        file_index: context.file_index,
        line: node.start_position().row + 1,
        start_byte: node.start_byte(),
        end_byte: node.end_byte(),
    })
}

fn candidate_name_node<'tree>(
    node: Node<'tree>,
    context: UnusedFunctionContext<'_>,
) -> Option<Node<'tree>> {
    match context.family {
        LanguageFamily::Rust
            if node.kind() == FUNCTION_ITEM
                && !has_ancestor_kind(node, "impl_item")
                && !has_ancestor_kind(node, "trait_item")
                && !has_rust_exempt_attribute(node, context.source) =>
        {
            node.child_by_field_name(NAME_FIELD)
        }
        LanguageFamily::JavaScriptTypeScript
            if matches!(
                node.kind(),
                FUNCTION_DECLARATION | GENERATOR_FUNCTION_DECLARATION
            ) =>
        {
            node.child_by_field_name(NAME_FIELD)
        }
        LanguageFamily::Python
            if node.kind() == FUNCTION_DEFINITION
                && !has_ancestor_kind(node, "class_definition") =>
        {
            node.child_by_field_name(NAME_FIELD)
        }
        LanguageFamily::Go if node.kind() == FUNCTION_DECLARATION => {
            node.child_by_field_name(NAME_FIELD)
        }
        LanguageFamily::CSharp if node.kind() == "local_function_statement" => {
            node.child_by_field_name(NAME_FIELD)
        }
        LanguageFamily::CSharp
            if node.kind() == METHOD_DECLARATION
                && is_csharp_explicit_private_method(node, context.source) =>
        {
            node.child_by_field_name(NAME_FIELD)
        }
        LanguageFamily::Lean
            if matches!(node.kind(), "def" | "abbrev")
                && lean_declaration_has_modifier(node, context.source, "private")
                && !lean_declaration_has_attributes(node) =>
        {
            node.child_by_field_name(NAME_FIELD)
        }
        LanguageFamily::Java
        | LanguageFamily::Kotlin
        | LanguageFamily::Php
        | LanguageFamily::Ruby
        | LanguageFamily::Bash
        | LanguageFamily::PowerShell => None,
        _ => None,
    }
}

fn is_csharp_explicit_private_method(node: Node<'_>, source: &str) -> bool {
    let mut has_private = false;
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "attribute_list" => return false,
            "modifier" => {
                let Ok(text) = child.utf8_text(source.as_bytes()) else {
                    continue;
                };
                match text.trim() {
                    "private" => has_private = true,
                    "public" | "protected" | "internal" | "override" | "extern" | "virtual" => {
                        return false;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    has_private
}

fn should_skip_function_name(name: &str) -> bool {
    name == "main"
        || name == "init"
        || name == "new"
        || name == "default"
        || name == "setup"
        || name == "teardown"
        || name.starts_with("test_")
        || (name.starts_with("__") && name.ends_with("__"))
}

fn is_public_or_exported_function(
    node: Node<'_>,
    name: &str,
    context: UnusedFunctionContext<'_>,
) -> bool {
    match context.family {
        LanguageFamily::Rust => rust_function_is_public(node, context.source),
        LanguageFamily::JavaScriptTypeScript => has_ancestor_kind(node, "export_statement"),
        LanguageFamily::Python => !name.starts_with('_'),
        LanguageFamily::Go => name
            .chars()
            .next()
            .is_some_and(|character| character.is_uppercase()),
        LanguageFamily::CSharp => false,
        LanguageFamily::Lean => !lean_declaration_has_modifier(node, context.source, "private"),
        LanguageFamily::Java
        | LanguageFamily::Kotlin
        | LanguageFamily::Php
        | LanguageFamily::Ruby
        | LanguageFamily::Bash
        | LanguageFamily::PowerShell => true,
    }
}

fn rust_function_is_public(node: Node<'_>, source: &str) -> bool {
    node.child_by_field_name("visibility").is_some()
        || node
            .utf8_text(source.as_bytes())
            .ok()
            .is_some_and(|text| text.trim_start().starts_with("pub"))
}

fn is_inside_rust_test_module(node: Node<'_>, context: UnusedFunctionContext<'_>) -> bool {
    if context.family != LanguageFamily::Rust {
        return false;
    }

    let mut current = Some(node);
    while let Some(candidate) = current {
        if candidate.kind() == "mod_item" && has_rust_cfg_test_attribute(candidate, context.source)
        {
            return true;
        }
        current = candidate.parent();
    }
    false
}

fn has_rust_exempt_attribute(node: Node<'_>, source: &str) -> bool {
    if has_rust_cfg_test_attribute(node, source) {
        return true;
    }
    rust_attributes_before(node, source)
        .into_iter()
        .any(|attribute| is_rust_exempt_attribute(&attribute))
}

fn is_rust_exempt_attribute(attribute: &str) -> bool {
    const EXACT: &[&str] = &[
        "test",
        "no_mangle",
        "unsafe(no_mangle)",
        "rstest",
        "rstest::rstest",
        "proptest",
        "proptest::proptest",
        "bench",
    ];
    const PREFIXES: &[&str] = &[
        "export_name=",
        "unsafe(export_name=",
        "rstest(",
        "rstest::rstest(",
        "proptest(",
        "proptest::proptest(",
        "tokio::test",
        "async_std::test",
        "actix_rt::test",
    ];
    let compact: String = attribute
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    let Some(inner) = compact
        .strip_prefix("#[")
        .and_then(|value| value.strip_suffix(']'))
    else {
        return false;
    };
    EXACT.contains(&inner) || PREFIXES.iter().any(|prefix| inner.starts_with(prefix))
}
