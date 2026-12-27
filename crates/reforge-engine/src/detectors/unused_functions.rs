use std::collections::{BTreeMap, HashMap};

#[cfg(test)]
use anyhow::Result;
use tree_sitter::Node;

#[cfg(test)]
use crate::detectors::similarity::{SourceFile, parse_source_files};
use crate::detectors::similarity::ParsedSourceFile;
use crate::evidence_analysis::DetectedEvidenceInput;
use crate::lang::{
    FUNCTION_DECLARATION, FUNCTION_DEFINITION, FUNCTION_ITEM, GENERATOR_FUNCTION_DECLARATION,
    IDENTIFIER_KIND, LanguageFamily, METHOD_DECLARATION, NAME_FIELD, has_ancestor_kind,
    has_rust_cfg_test_attribute, rust_attributes_before,
};
use crate::model::{DetectedEvidence, DetectedMeasurement, MetricId, Rule};
use crate::scan::is_test_source;

const UNITY_LIFECYCLE_METHODS: &[&str] = &[
    "Awake",
    "Start",
    "Update",
    "FixedUpdate",
    "LateUpdate",
    "OnEnable",
    "OnDisable",
    "OnDestroy",
    "OnValidate",
    "Reset",
    "OnGUI",
    "OnApplicationQuit",
    "OnApplicationPause",
    "OnApplicationFocus",
    "OnTriggerEnter",
    "OnTriggerExit",
    "OnTriggerStay",
    "OnTriggerEnter2D",
    "OnTriggerExit2D",
    "OnTriggerStay2D",
    "OnCollisionEnter",
    "OnCollisionExit",
    "OnCollisionStay",
    "OnCollisionEnter2D",
    "OnCollisionExit2D",
    "OnCollisionStay2D",
];

#[derive(Debug, Clone)]
pub struct UnusedFunctionOptions {
    pub include_tests: bool,
}

#[derive(Debug, Clone)]
struct FunctionDefinition {
    family: LanguageFamily,
    name: String,
    file_index: usize,
    line: usize,
    start_byte: usize,
    end_byte: usize,
}

#[derive(Debug, Clone, Copy)]
struct IdentifierReference {
    file_index: usize,
    byte: usize,
}

#[derive(Debug, Clone, Copy)]
struct UnusedFunctionContext<'a> {
    source: &'a str,
    file_index: usize,
    family: LanguageFamily,
    collect_candidates: bool,
}

#[cfg(test)]
pub fn scan_unused_functions(
    files: &[SourceFile],
    options: &UnusedFunctionOptions,
) -> Result<Vec<DetectedEvidence>> {
    let parsed_files = parse_source_files(files)?;
    Ok(scan_parsed_unused_functions(&parsed_files, options))
}

pub(crate) fn scan_parsed_unused_functions(
    files: &[ParsedSourceFile],
    options: &UnusedFunctionOptions,
) -> Vec<DetectedEvidence> {
    let mut definitions = Vec::new();
    let mut references = BTreeMap::<LanguageFamily, HashMap<String, Vec<IdentifierReference>>>::new();

    for (file_index, file) in files.iter().enumerate() {
        let context = UnusedFunctionContext {
            source: &file.file.source,
            file_index,
            family: file.family,
            collect_candidates: options.include_tests || !is_test_source(&file.file.path),
        };
        collect_unused_function_inputs(
            file.tree.root_node(),
            context,
            &mut definitions,
            &mut references,
        );
    }

    definitions
        .into_iter()
        .filter(|definition| !has_external_reference(definition, &references))
        .map(|definition| {
            let path = files[definition.file_index].file.display_path.clone();
            unused_function_detection(definition, path)
        })
        .collect()
}

fn collect_unused_function_inputs(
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
    if let Some(name) = identifier_text(node, context.source) {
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

fn identifier_text(node: Node<'_>, source: &str) -> Option<String> {
    if node.kind() != IDENTIFIER_KIND {
        return None;
    }

    node.utf8_text(source.as_bytes())
        .ok()
        .filter(|name| is_reference_name(name))
        .map(ToString::to_string)
}

fn is_reference_name(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|character| character == '_' || character.is_ascii_alphabetic())
}

fn function_definition(
    node: Node<'_>,
    context: UnusedFunctionContext<'_>,
) -> Option<FunctionDefinition> {
    let name_node = candidate_name_node(node, context)?;
    let name = name_node.utf8_text(context.source.as_bytes()).ok()?;
    if should_skip_function_name(name, context.family)
        || is_public_or_exported_function(node, name, context)
    {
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

fn should_skip_function_name(name: &str, family: LanguageFamily) -> bool {
    if family == LanguageFamily::CSharp && UNITY_LIFECYCLE_METHODS.contains(&name) {
        return true;
    }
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

fn has_external_reference(
    definition: &FunctionDefinition,
    references: &BTreeMap<LanguageFamily, HashMap<String, Vec<IdentifierReference>>>,
) -> bool {
    references
        .get(&definition.family)
        .and_then(|by_name| by_name.get(&definition.name))
        .is_some_and(|references| {
            references.iter().any(|reference| {
                reference.file_index != definition.file_index
                    || reference.byte < definition.start_byte
                    || reference.byte >= definition.end_byte
            })
        })
}

fn unused_function_detection(definition: FunctionDefinition, path: String) -> DetectedEvidence {
    let symbol = definition.name.clone();
    crate::model::DetectedEvidence::from(
        DetectedEvidenceInput::new(
            Rule::UnusedFunction,
            path,
            Some(definition.line),
            format!(
                "function `{}` has no references outside its own body",
                definition.name
            ),
            vec![DetectedMeasurement::threshold(
                MetricId::FunctionReferences,
                0,
                1,
                "references",
            )],
        )
        .with_symbol_subject("function", symbol, None),
    )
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

#[cfg(test)]
#[path = "../unused_functions_tests.rs"]
mod tests;
