use std::collections::BTreeSet;

use tree_sitter::Node;

use crate::lang::{
    CSHARP_NAMESPACE_KINDS, LanguageFamily, any_named_descendant, child_by_kind,
    count_direct_named_children, count_record_parameters, has_modifier_token,
    preceding_rust_attributes,
};
use crate::pathing::{parent_dir, rust_module_subtree_prefix};

use super::super::super::ast_helpers::FileAst;
use super::super::{ResolvedRustVisibility, resolve_rust_item_visibility};
use super::{CandidateVisibility, MIN_PARAM_BAG_FIELDS, RecordCandidate, has_lifetime_param};

const WIRE_TOKENS: &[&str] = &[
    "Serialize",
    "Deserialize",
    "Parser",
    "Args",
    "Subcommand",
    "ValueEnum",
    "FromArgs",
    "JsonSchema",
    "Validate",
    "Serializable",
    "DataContract",
    "Entity",
    "SerializedName",
    "JsonProperty",
    "JsonPropertyName",
];

pub(super) fn extract_candidate(
    ast: FileAst<'_>,
    node: Node<'_>,
    crate_root: &str,
    known_paths: &BTreeSet<&str>,
    js_exports: Option<&BTreeSet<String>>,
) -> Option<RecordCandidate> {
    let (name, visibility, field_count, has_borrowed_field) = match ast.family {
        LanguageFamily::Rust => extract_rust_struct(ast, node, crate_root, known_paths)?,
        _ => {
            let (name, vis, count) = extract_non_rust_record(ast, node, js_exports)?;
            (name, vis, count, false)
        }
    };
    (field_count >= MIN_PARAM_BAG_FIELDS).then(|| {
        let path = ast.path.to_string();
        let subtree_prefix = (ast.family == LanguageFamily::Rust)
            .then(|| rust_module_subtree_prefix(&path))
            .flatten()
            .unwrap_or_default();
        RecordCandidate {
            name: name.to_string(),
            dir: parent_dir(&path).to_string(),
            path,
            crate_root: crate_root.to_string(),
            subtree_prefix,
            line: node.start_position().row + 1,
            family: ast.family,
            visibility,
            field_count,
            has_borrowed_field,
        }
    })
}

fn has_wire_attribute(ast: FileAst<'_>, node: Node<'_>) -> bool {
    any_named_descendant(node, |d| {
        d.named_child_count() == 0 && ast.text(d).is_some_and(|t| WIRE_TOKENS.contains(&t))
    })
}

fn extract_rust_struct<'a>(
    ast: FileAst<'a>,
    node: Node<'_>,
    crate_root: &str,
    known_paths: &BTreeSet<&str>,
) -> Option<(&'a str, CandidateVisibility, usize, bool)> {
    if node.kind() != "struct_item"
        || preceding_rust_attributes(node).any(|attr| has_wire_attribute(ast, attr))
    {
        return None;
    }
    let visibility = match resolve_rust_item_visibility(node, ast, crate_root, known_paths)? {
        ResolvedRustVisibility::SelfOnly => CandidateVisibility::RustModuleSubtree,
        ResolvedRustVisibility::Public | ResolvedRustVisibility::Crate => return None,
        ResolvedRustVisibility::Scoped { dir, .. } => CandidateVisibility::RustScopedModule(dir),
    };
    let body = node
        .child_by_field_name("body")
        .filter(|b| b.kind() == "field_declaration_list")?;
    let mut borrowed = has_lifetime_param(node);
    let mut fields = 0usize;
    let mut cursor = body.walk();
    for child in body.named_children(&mut cursor) {
        if child.kind() == "field_declaration" {
            fields += 1;
            borrowed |= child.child_by_field_name("type").is_some_and(|ty| {
                any_named_descendant(ty, |d| matches!(d.kind(), "reference_type" | "lifetime"))
            });
        }
    }
    Some((
        ast.text(node.child_by_field_name("name")?)?,
        visibility,
        fields,
        borrowed,
    ))
}

fn extract_non_rust_record<'a>(
    ast: FileAst<'a>,
    node: Node<'_>,
    js_exports: Option<&BTreeSet<String>>,
) -> Option<(&'a str, CandidateVisibility, usize)> {
    let name_node = node
        .child_by_field_name("name")
        .or_else(|| child_by_kind(node, "type_identifier"))?;
    let name = ast.text(name_node)?;
    let (vis, count) = match (ast.family, node.kind()) {
        (
            LanguageFamily::JavaScriptTypeScript,
            "interface_declaration" | "type_alias_declaration",
        ) => {
            if js_exports.is_some_and(|e| e.contains(name))
                || node
                    .parent()
                    .is_some_and(|p| p.kind() == "export_statement")
            {
                return None;
            }
            let body = node.child_by_field_name("body").or_else(|| {
                node.child_by_field_name("value")
                    .filter(|v| v.kind() == "object_type")
            })?;
            let (mut props, mut cursor) = (0usize, body.walk());
            for child in body.named_children(&mut cursor) {
                if child.kind() == "property_signature" {
                    props += 1;
                } else if child.kind().ends_with("signature") {
                    return None;
                }
            }
            (CandidateVisibility::SameFile, props)
        }
        (LanguageFamily::Go, "type_spec") => {
            if !name.starts_with(|ch: char| ch.is_ascii_lowercase()) {
                return None;
            }
            let st = node
                .child_by_field_name("type")
                .filter(|ty| ty.kind() == "struct_type")?;
            let fields = child_by_kind(st, "field_declaration_list")?;
            let (mut count, mut cursor) = (0usize, fields.walk());
            for field in fields.named_children(&mut cursor) {
                if field.kind() == "field_declaration" {
                    if field.child_by_field_name("tag").is_some() {
                        return None;
                    }
                    let mut nc = field.walk();
                    count += field.children_by_field_name("name", &mut nc).count();
                }
            }
            (CandidateVisibility::SameDirectory, count)
        }
        (LanguageFamily::Python, "class_definition") => (
            CandidateVisibility::SameFile,
            extract_python_fields(ast, node, name)?,
        ),
        (LanguageFamily::Java, "record_declaration")
        | (LanguageFamily::CSharp, "record_declaration" | "struct_declaration") => {
            extract_jvm_dotnet_fields(ast, node)?
        }
        _ => return None,
    };
    Some((name, vis, count))
}

fn extract_python_fields(ast: FileAst<'_>, node: Node<'_>, name: &str) -> Option<usize> {
    if !name.starts_with('_') {
        return None;
    }
    let is_dataclass = node
        .parent()
        .filter(|p| p.kind() == "decorated_definition")
        .is_some_and(|dec| {
            let mut cursor = dec.walk();
            dec.named_children(&mut cursor)
                .filter(|c| c.kind() == "decorator")
                .any(|d| ast.subtree_has_leaf_text(d, "dataclass"))
        });
    let is_typed_record = node.child_by_field_name("superclasses").is_some_and(|s| {
        ast.subtree_has_leaf_text(s, "TypedDict") || ast.subtree_has_leaf_text(s, "NamedTuple")
    });
    if !is_dataclass && !is_typed_record {
        return None;
    }
    let body = node.child_by_field_name("body")?;
    let (mut count, mut cursor) = (0usize, body.walk());
    for stmt in body.named_children(&mut cursor) {
        match stmt.kind() {
            "function_definition" | "decorated_definition" => return None,
            "expression_statement"
                if stmt.named_child(0).is_some_and(|e| {
                    e.kind() == "assignment" && e.child_by_field_name("type").is_some()
                }) =>
            {
                count += 1;
            }
            _ => {}
        }
    }
    Some(count)
}

fn extract_jvm_dotnet_fields(
    ast: FileAst<'_>,
    node: Node<'_>,
) -> Option<(CandidateVisibility, usize)> {
    let is_java = ast.family == LanguageFamily::Java;
    let is_public = has_modifier_token(node, ast.source, &["public", "protected"]);
    let is_private = has_modifier_token(node, ast.source, &["private", "file"]);
    let is_internal = !is_java && has_modifier_token(node, ast.source, &["internal"]);
    let has_wire = if is_java {
        child_by_kind(node, "modifiers").is_some_and(|mods| has_wire_attribute(ast, mods))
    } else {
        let mut cursor = node.walk();
        node.named_children(&mut cursor)
            .any(|c| c.kind() == "attribute_list" && has_wire_attribute(ast, c))
    };

    let body = node.child_by_field_name("body");
    if is_public
        || has_wire
        || body.is_some_and(|b| any_named_descendant(b, |d| d.kind() == "method_declaration"))
    {
        return None;
    }

    let visibility = if is_private || (!is_java && !is_internal && csharp_is_nested_type(node)) {
        CandidateVisibility::SameFile
    } else if is_java {
        CandidateVisibility::SameDirectory
    } else {
        CandidateVisibility::ProjectInternal
    };
    let record_params = count_record_parameters(node);
    let field_count = if is_java {
        record_params
    } else {
        let body_members = body.map_or(0, |b| {
            count_direct_named_children(b, &["field_declaration", "property_declaration"])
        });
        record_params.max(body_members)
    };
    Some((visibility, field_count))
}

fn csharp_is_nested_type(node: Node<'_>) -> bool {
    let type_kinds = LanguageFamily::CSharp.spec().type_kinds;
    let mut current = node.parent();
    while let Some(parent) = current {
        let kind = parent.kind();
        if type_kinds.contains(&kind) {
            return true;
        }
        if CSHARP_NAMESPACE_KINDS.contains(&kind) || kind == "compilation_unit" {
            return false;
        }
        current = parent.parent();
    }
    false
}
