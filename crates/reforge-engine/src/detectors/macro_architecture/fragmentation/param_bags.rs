use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Node;

use crate::evidence_analysis::DetectedEvidenceInput;
use crate::index::ParsedSourceFile;
use crate::lang::{LanguageFamily, child_by_kind, is_comment_node_kind};
use crate::model::{DetectedEvidence, DetectedMeasurement, MetricId, Rule};

use super::super::ast_helpers::{parent_dir, rightmost_identifier, subtree_has_leaf_text};
use super::{
    FileAst, any_descendant, count_named_children, is_parent_basename, named_children,
    related_location, strip_extension, walk_ast,
};

const MIN_PARAM_BAG_FIELDS: usize = 3;
const MIN_OWNED_PARAM_BAG_FIELDS: usize = 4;
const MAX_LOCAL_BAG_CALLEES: usize = 4;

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

const CONTAINER_TYPES: &[&str] = &[
    "Vec",
    "Option",
    "Result",
    "BTreeMap",
    "HashMap",
    "BTreeSet",
    "HashSet",
    "VecDeque",
    "IndexMap",
    "IndexSet",
    "Box",
    "Arc",
    "Rc",
    "SmallVec",
    "Cow",
    "Array",
    "ReadonlyArray",
    "Map",
    "Set",
    "Record",
    "Promise",
    "List",
    "Dict",
    "Optional",
    "Sequence",
    "Mapping",
    "Iterable",
    "IEnumerable",
    "list",
    "dict",
    "set",
    "tuple",
];

#[derive(Debug, Clone)]
struct RecordCandidate {
    name: String,
    path: String,
    line: usize,
    family: LanguageFamily,
    is_file_private: bool,
    field_count: usize,
    has_borrowed_field: bool,
}

#[derive(Debug, Default)]
struct RecordUsage {
    has_impl_or_methods: bool,
    in_container_type: bool,
    in_return_type: bool,
    in_owned_or_external_field: bool,
    callees: BTreeSet<(String, String, usize)>,
    constructions: BTreeSet<(String, usize)>,
}

pub(super) fn detect(eligible: &[(String, &ParsedSourceFile)]) -> Vec<DetectedEvidence> {
    let mut candidates = Vec::new();
    for (path, file) in eligible {
        let ast = FileAst::new(path, file);
        walk_ast(file.tree.root_node(), |node| {
            if ast.view.is_rust_cfg_test(node) {
                return false;
            }
            if let Some(candidate) = extract_candidate(ast, node) {
                candidates.push(candidate);
            }
            true
        });
    }
    if candidates.is_empty() {
        return Vec::new();
    }

    let mut indices_by_name: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (index, candidate) in candidates.iter().enumerate() {
        indices_by_name
            .entry(&candidate.name)
            .or_default()
            .push(index);
    }

    let mut analyzer = UsageAnalyzer {
        candidates: &candidates,
        indices_by_name: &indices_by_name,
        usages: (0..candidates.len())
            .map(|_| RecordUsage::default())
            .collect(),
    };
    for (path, file) in eligible {
        analyzer.scan_file(FileAst::new(path, file), file.tree.root_node());
    }
    analyzer.scan_typescript_call_objects_all(eligible);

    candidates
        .iter()
        .enumerate()
        .filter_map(|(index, candidate)| {
            let usage = analyzer.usages.get(index)?;
            qualifies_as_param_bag(candidate, usage)
                .then(|| build_param_bag_detection(candidate, usage))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Candidate Struct / Record Extraction
// ---------------------------------------------------------------------------

fn has_wire_attribute(ast: FileAst<'_>, node: Node<'_>) -> bool {
    any_descendant(node, |descendant| {
        descendant.named_child_count() == 0
            && ast
                .text(descendant)
                .is_some_and(|text| WIRE_TOKENS.contains(&text))
    })
}

fn extract_candidate(ast: FileAst<'_>, node: Node<'_>) -> Option<RecordCandidate> {
    let (name, is_file_private, field_count, has_borrowed_field) =
        if ast.view.family == LanguageFamily::Rust {
            extract_rust_struct(ast, node)?
        } else {
            let (name, field_count) = extract_non_rust_record(ast, node)?;
            (name, true, field_count, false)
        };
    (field_count >= MIN_PARAM_BAG_FIELDS).then(|| RecordCandidate {
        name: name.to_string(),
        path: ast.path.to_string(),
        line: node.start_position().row + 1,
        family: ast.view.family,
        is_file_private,
        field_count,
        has_borrowed_field,
    })
}

fn extract_rust_struct<'a>(
    ast: FileAst<'a>,
    node: Node<'_>,
) -> Option<(&'a str, bool, usize, bool)> {
    if node.kind() != "struct_item" {
        return None;
    }
    let mut previous = node.prev_sibling();
    while let Some(sibling) = previous {
        if is_comment_node_kind(sibling.kind()) {
            previous = sibling.prev_sibling();
            continue;
        }
        if sibling.kind() == "attribute_item" {
            if has_wire_attribute(ast, sibling) {
                return None;
            }
            previous = sibling.prev_sibling();
            continue;
        }
        break;
    }
    let is_file_private = ast.rust_is_private_record(node)?;
    let body = node
        .child_by_field_name("body")
        .filter(|body| body.kind() == "field_declaration_list")?;
    let mut has_borrowed_field = node
        .child_by_field_name("type_parameters")
        .is_some_and(|params| any_descendant(params, |descendant| descendant.kind() == "lifetime"));
    let mut field_count = 0usize;
    for child in named_children(body) {
        if child.kind() == "field_declaration" {
            field_count += 1;
            has_borrowed_field |= child.child_by_field_name("type").is_some_and(|field_type| {
                any_descendant(field_type, |descendant| {
                    matches!(descendant.kind(), "reference_type" | "lifetime")
                })
            });
        }
    }
    let name = ast.text(node.child_by_field_name("name")?)?;
    Some((name, is_file_private, field_count, has_borrowed_field))
}

fn extract_non_rust_record<'a>(ast: FileAst<'a>, node: Node<'_>) -> Option<(&'a str, usize)> {
    let name_node = node
        .child_by_field_name("name")
        .or_else(|| child_by_kind(node, "type_identifier"))
        .or_else(|| child_by_kind(node, "simple_identifier"))?;
    let name = ast.text(name_node)?;
    let family = ast.view.family;
    let kind = node.kind();

    let field_count = if family == LanguageFamily::JavaScriptTypeScript
        && matches!(kind, "interface_declaration" | "type_alias_declaration")
    {
        extract_typescript_record_fields(node)?
    } else if family == LanguageFamily::Go && kind == "type_spec" {
        extract_go_struct_fields(node, name)?
    } else if family == LanguageFamily::Python && kind == "class_definition" {
        extract_python_record_fields(ast, node, name)?
    } else {
        extract_jvm_dotnet_fields(ast, node)?
    };
    Some((name, field_count))
}

fn extract_typescript_record_fields(node: Node<'_>) -> Option<usize> {
    let body = node.child_by_field_name("body").or_else(|| {
        node.child_by_field_name("value")
            .filter(|value| value.kind() == "object_type")
    })?;
    let members = named_children(body);
    let is_exported = node
        .parent()
        .is_some_and(|parent| parent.kind() == "export_statement");
    let has_methods = members
        .iter()
        .any(|child| child.kind().ends_with("signature") && child.kind() != "property_signature");
    if is_exported || has_methods {
        return None;
    }
    Some(
        members
            .iter()
            .filter(|child| child.kind() == "property_signature")
            .count(),
    )
}

fn extract_go_struct_fields(node: Node<'_>, name: &str) -> Option<usize> {
    let struct_type = node
        .child_by_field_name("type")
        .filter(|ty| ty.kind() == "struct_type")?;
    let fields = named_children(child_by_kind(struct_type, "field_declaration_list")?);
    let has_struct_tag = fields.iter().any(|&field_node| {
        field_node.kind() == "field_declaration" && field_node.child_by_field_name("tag").is_some()
    });
    if !name.starts_with(|ch: char| ch.is_ascii_lowercase()) || has_struct_tag {
        return None;
    }
    Some(
        fields
            .iter()
            .filter(|&&field_node| {
                field_node.kind() == "field_declaration"
                    && field_node.child_by_field_name("name").is_some()
            })
            .count(),
    )
}

fn extract_python_record_fields(ast: FileAst<'_>, node: Node<'_>, name: &str) -> Option<usize> {
    let has_leaf =
        |target: Node<'_>, keyword: &str| subtree_has_leaf_text(ast.view, target, keyword);
    let is_dataclass = node
        .parent()
        .filter(|parent| parent.kind() == "decorated_definition")
        .is_some_and(|decorated| {
            named_children(decorated)
                .into_iter()
                .filter(|child| child.kind() == "decorator")
                .any(|decorator| has_leaf(decorator, "dataclass"))
        });
    let is_typed_record = node
        .child_by_field_name("superclasses")
        .is_some_and(|supers| has_leaf(supers, "TypedDict") || has_leaf(supers, "NamedTuple"));
    let statements = named_children(node.child_by_field_name("body")?);
    let has_methods = statements
        .iter()
        .any(|stmt| matches!(stmt.kind(), "function_definition" | "decorated_definition"));
    if !name.starts_with('_') || (!is_dataclass && !is_typed_record) || has_methods {
        return None;
    }
    Some(
        statements
            .iter()
            .filter(|stmt| {
                stmt.kind() == "expression_statement"
                    && stmt.named_child(0).is_some_and(|expr| {
                        expr.kind() == "assignment" && expr.child_by_field_name("type").is_some()
                    })
            })
            .count(),
    )
}

fn extract_jvm_dotnet_fields(ast: FileAst<'_>, node: Node<'_>) -> Option<usize> {
    let has_leaf =
        |target: Node<'_>, keyword: &str| subtree_has_leaf_text(ast.view, target, keyword);
    let family = ast.view.family;
    let kind = node.kind();

    if family == LanguageFamily::Java && kind == "record_declaration" {
        let is_disqualified = child_by_kind(node, "modifiers").is_some_and(|modifiers| {
            has_leaf(modifiers, "public") || has_wire_attribute(ast, modifiers)
        }) || node.child_by_field_name("body").is_some_and(|body| {
            any_descendant(body, |descendant| descendant.kind() == "method_declaration")
        });
        return (!is_disqualified).then(|| {
            count_named_children(node.child_by_field_name("parameters"), "formal_parameter")
        });
    }

    if family == LanguageFamily::CSharp
        && matches!(kind, "record_declaration" | "struct_declaration")
    {
        let has_modifier = |keyword: &str| {
            named_children(node)
                .into_iter()
                .any(|child| child.kind() == "modifier" && ast.text(child) == Some(keyword))
        };
        let is_disqualified = has_modifier("public")
            || !(has_modifier("private") || has_modifier("internal"))
            || child_by_kind(node, "attribute_list")
                .is_some_and(|attrs| has_wire_attribute(ast, attrs))
            || node.child_by_field_name("body").is_some_and(|body| {
                any_descendant(body, |descendant| descendant.kind() == "method_declaration")
            });
        let body_members =
            count_named_children(node.child_by_field_name("body"), "field_declaration")
                + count_named_children(node.child_by_field_name("body"), "property_declaration");
        let ctor_params = count_named_children(node.child_by_field_name("parameters"), "parameter");
        return (!is_disqualified).then(|| ctor_params.max(body_members));
    }

    None
}

// ---------------------------------------------------------------------------
// Usage Classification & Evidence Emission
// ---------------------------------------------------------------------------

fn qualifies_as_param_bag(candidate: &RecordCandidate, usage: &RecordUsage) -> bool {
    let is_disqualified = usage.has_impl_or_methods
        || usage.in_container_type
        || usage.in_return_type
        || usage.in_owned_or_external_field
        || usage.callees.is_empty()
        || usage.constructions.is_empty();
    if is_disqualified || !matches_param_bag_scope(candidate, usage) {
        return false;
    }
    candidate.family != LanguageFamily::Rust
        || candidate.has_borrowed_field
        || (candidate.field_count >= MIN_OWNED_PARAM_BAG_FIELDS && usage.constructions.len() == 1)
}

fn matches_param_bag_scope(candidate: &RecordCandidate, usage: &RecordUsage) -> bool {
    let callee_count = usage.callees.len();
    let caller_files: BTreeSet<&str> = usage
        .constructions
        .iter()
        .map(|(path, _)| path.as_str())
        .collect();
    let callee_files: BTreeSet<&str> = usage
        .callees
        .iter()
        .map(|(path, _, _)| path.as_str())
        .collect();

    if callee_count == 1
        && (caller_files.len() == 1
            || (candidate.has_borrowed_field
                && caller_files
                    .iter()
                    .all(|path| is_in_module_subtree(&candidate.path, path))))
    {
        return true;
    }
    if callee_count > MAX_LOCAL_BAG_CALLEES || callee_files.len() != 1 {
        return false;
    }

    let single_construction = usage.constructions.len() == 1
        && (candidate.has_borrowed_field || candidate.family != LanguageFamily::Rust);
    let single_file_borrowed = candidate.has_borrowed_field
        && candidate.is_file_private
        && caller_files.len() == 1
        && caller_files.contains(candidate.path.as_str())
        && callee_files.contains(candidate.path.as_str());
    single_construction || single_file_borrowed
}

fn build_param_bag_detection(candidate: &RecordCandidate, usage: &RecordUsage) -> DetectedEvidence {
    let caller_files: BTreeSet<&str> = usage
        .constructions
        .iter()
        .map(|(path, _)| path.as_str())
        .collect();
    let mut related_locations = Vec::new();
    for (ord, (path, function_name, line)) in usage.callees.iter().enumerate() {
        let key = format!(
            "param_bag_callee:{}:{path}:{function_name}#{}",
            candidate.name,
            ord + 1
        );
        related_locations.push(related_location(
            path,
            *line,
            format!("callee `{function_name}`"),
            key,
        ));
    }
    for (ord, (path, line)) in usage.constructions.iter().take(6).enumerate() {
        let key = format!("param_bag_ctor:{}:{path}#{}", candidate.name, ord + 1);
        related_locations.push(related_location(
            path,
            *line,
            format!("constructs `{}`", candidate.name),
            key,
        ));
    }

    let message = format!(
        "Private parameter-bag struct `{}` ({} fields, 0 methods) is only passed to {} callee(s) from {} construction site(s) in {} file(s); inline parameters or attach cohesive behavior",
        candidate.name,
        candidate.field_count,
        usage.callees.len(),
        usage.constructions.len(),
        caller_files.len(),
    );
    let measurements = vec![DetectedMeasurement::threshold(
        MetricId::TypeMemberCount,
        candidate.field_count,
        MIN_PARAM_BAG_FIELDS,
        "fields",
    )];
    let input = DetectedEvidenceInput::new(
        Rule::ArtificialFragmentation,
        &candidate.path,
        Some(candidate.line),
        message,
        measurements,
    );
    DetectedEvidence::from(
        input
            .with_related_locations(related_locations)
            .with_symbol_subject(
                "type",
                &candidate.name,
                Some("single_caller_param_bag".into()),
            ),
    )
}

struct UsageAnalyzer<'a> {
    candidates: &'a [RecordCandidate],
    indices_by_name: &'a BTreeMap<&'a str, Vec<usize>>,
    usages: Vec<RecordUsage>,
}

impl UsageAnalyzer<'_> {
    fn scan_file(&mut self, ast: FileAst<'_>, root: Node<'_>) {
        walk_ast(root, |node| {
            if ast.view.is_rust_cfg_test(node) {
                return false;
            }
            self.visit_types(ast, node);
            self.visit_callables_and_constructions(ast, node);
            true
        });
    }

    fn scan_typescript_call_objects_all(&mut self, eligible: &[(String, &ParsedSourceFile)]) {
        let mut candidates_by_callee: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (index, usage) in self.usages.iter().enumerate() {
            if self.candidates[index].family == LanguageFamily::JavaScriptTypeScript {
                for (_, function_name, _) in &usage.callees {
                    candidates_by_callee
                        .entry(function_name.clone())
                        .or_default()
                        .push(index);
                }
            }
        }
        if candidates_by_callee.is_empty() {
            return;
        }
        for (path, file) in eligible {
            if file.family == LanguageFamily::JavaScriptTypeScript {
                self.scan_typescript_call_objects(
                    FileAst::new(path, file),
                    file.tree.root_node(),
                    &candidates_by_callee,
                );
            }
        }
    }

    fn visit_types(&mut self, ast: FileAst<'_>, node: Node<'_>) {
        let family = ast.view.family;
        match node.kind() {
            "impl_item" if family == LanguageFamily::Rust => {
                let has_methods_or_inherent = node.child_by_field_name("trait").is_none()
                    || node
                        .child_by_field_name("body")
                        .is_some_and(|body| body.named_child_count() > 0);
                if has_methods_or_inherent
                    && let Some(type_name) = node
                        .child_by_field_name("type")
                        .and_then(|ty| ast.type_ident(ty))
                {
                    self.mark(ast.path, family, type_name, |_, _, usage| {
                        usage.has_impl_or_methods = true;
                    });
                }
            }
            "generic_type" | "generic_name" | "user_type" | "subscript" => {
                let base_node = node
                    .child_by_field_name("type")
                    .or_else(|| node.child_by_field_name("name"))
                    .or_else(|| node.named_child(0));
                if base_node
                    .and_then(|base| ast.type_ident(base))
                    .is_some_and(|base_name| CONTAINER_TYPES.contains(&base_name))
                {
                    let arg_nodes = node.child_by_field_name("type_arguments").map_or_else(
                        || named_children(node).into_iter().skip(1).collect(),
                        |args| vec![args],
                    );
                    for arg in arg_nodes {
                        self.mark_refs(ast, arg, |usage| usage.in_container_type = true);
                    }
                }
            }
            "slice_type" | "array_type" | "map_type" | "channel_type" => {
                self.mark_refs(ast, node, |usage| usage.in_container_type = true);
            }
            "struct_item" if family == LanguageFamily::Rust => {
                let Some(outer_name) = node
                    .child_by_field_name("name")
                    .and_then(|name| ast.text(name))
                else {
                    return;
                };
                let is_private_borrowed_wrapper = ast.rust_is_private_record(node).is_some()
                    && node
                        .child_by_field_name("type_parameters")
                        .is_some_and(|params| {
                            any_descendant(params, |descendant| descendant.kind() == "lifetime")
                        });
                for field_node in node
                    .child_by_field_name("body")
                    .map_or_else(Vec::new, named_children)
                {
                    for ident in field_node
                        .child_by_field_name("type")
                        .map_or_else(Vec::new, |ty| ast.collect_idents(ty))
                    {
                        if ident != outer_name {
                            self.mark(ast.path, family, ident, |index, candidates, usage| {
                                if !(is_private_borrowed_wrapper
                                    && candidates[index].path == ast.path)
                                {
                                    usage.in_owned_or_external_field = true;
                                }
                            });
                        }
                    }
                }
            }
            "enum_variant" if family == LanguageFamily::Rust => {
                self.mark_refs(ast, node, |usage| usage.in_owned_or_external_field = true);
            }
            "property_signature" | "public_field_definition" | "field_declaration"
                if matches!(
                    family,
                    LanguageFamily::JavaScriptTypeScript | LanguageFamily::Go
                ) =>
            {
                if let Some(field_type) = node.child_by_field_name("type") {
                    self.mark_refs(ast, field_type, |usage| {
                        usage.in_owned_or_external_field = true;
                    });
                }
            }
            _ => {}
        }
    }

    fn visit_callables_and_constructions(&mut self, ast: FileAst<'_>, node: Node<'_>) {
        let kind = node.kind();
        let params = node
            .child_by_field_name("parameters")
            .or_else(|| child_by_kind(node, "function_value_parameters"));
        if (kind.contains("function") || kind.contains("method"))
            && let Some(params_node) = params
        {
            if let Some(receiver) = node.child_by_field_name("receiver") {
                self.mark_refs(ast, receiver, |usage| usage.has_impl_or_methods = true);
            }
            let function_name = node
                .child_by_field_name("name")
                .and_then(|name| ast.text(name))
                .unwrap_or("<anonymous>")
                .to_string();
            let line = node.start_position().row + 1;
            self.mark_refs(ast, params_node, |usage| {
                usage
                    .callees
                    .insert((ast.path.to_string(), function_name.clone(), line));
            });
            let is_java_or_csharp = matches!(
                ast.view.family,
                LanguageFamily::Java | LanguageFamily::CSharp
            );
            let return_type = node
                .child_by_field_name("return_type")
                .or_else(|| node.child_by_field_name("result"))
                .or_else(|| {
                    is_java_or_csharp
                        .then(|| node.child_by_field_name("type"))
                        .flatten()
                });
            if let Some(ret_node) = return_type {
                self.mark_refs(ast, ret_node, |usage| usage.in_return_type = true);
            }
            return;
        }

        let line = node.start_position().row + 1;
        let family = ast.view.family;
        match kind {
            "struct_expression" | "composite_literal" => {
                if let Some(type_name) = node
                    .child_by_field_name("name")
                    .or_else(|| node.child_by_field_name("type"))
                    .and_then(|ty| ast.type_ident(ty))
                {
                    self.record_construction(ast.path, family, type_name, line);
                }
            }
            "call" | "object_creation_expression" | "call_expression"
                if !matches!(
                    family,
                    LanguageFamily::Rust
                        | LanguageFamily::JavaScriptTypeScript
                        | LanguageFamily::Go
                ) =>
            {
                let target = node
                    .child_by_field_name("function")
                    .or_else(|| node.child_by_field_name("type"))
                    .or_else(|| node.named_child(0));
                if let Some(type_name) =
                    target.and_then(|target_node| rightmost_identifier(ast.view, target_node))
                {
                    self.record_construction(ast.path, family, type_name, line);
                }
            }
            "variable_declarator" | "as_expression" | "satisfies_expression"
                if family == LanguageFamily::JavaScriptTypeScript =>
            {
                let type_node = if kind == "variable_declarator" {
                    node.child_by_field_name("value")
                        .is_some_and(|value| value.kind() == "object")
                        .then(|| node.child_by_field_name("type"))
                        .flatten()
                } else {
                    node.named_child(1)
                };
                if let Some(ty) = type_node {
                    for ident in ast.collect_idents(ty) {
                        self.record_construction(ast.path, family, ident, line);
                    }
                }
            }
            _ => {}
        }
    }

    fn scan_typescript_call_objects(
        &mut self,
        ast: FileAst<'_>,
        root: Node<'_>,
        candidates_by_callee: &BTreeMap<String, Vec<usize>>,
    ) {
        walk_ast(root, |node| {
            let has_object_arg = node.kind() == "call_expression"
                && node.child_by_field_name("arguments").is_some_and(|args| {
                    named_children(args)
                        .into_iter()
                        .any(|arg| arg.kind() == "object")
                });
            let matching_indices = has_object_arg
                .then(|| {
                    node.child_by_field_name("function")
                        .and_then(|func| rightmost_identifier(ast.view, func))
                })
                .flatten()
                .and_then(|callee_name| candidates_by_callee.get(callee_name));
            let line = node.start_position().row + 1;
            for &index in matching_indices.into_iter().flatten() {
                if is_candidate_visible_from(&self.candidates[index], ast.path)
                    && let Some(usage) = self.usages.get_mut(index)
                {
                    usage.constructions.insert((ast.path.to_string(), line));
                }
            }
            true
        });
    }

    fn record_construction(&mut self, path: &str, family: LanguageFamily, name: &str, line: usize) {
        self.mark(path, family, name, |_, _, usage| {
            usage.constructions.insert((path.to_string(), line));
        });
    }

    fn mark_refs(
        &mut self,
        ast: FileAst<'_>,
        node: Node<'_>,
        mut update: impl FnMut(&mut RecordUsage),
    ) {
        for ident in ast.collect_idents(node) {
            self.mark(ast.path, ast.view.family, ident, |_, _, usage| {
                update(usage);
            });
        }
    }

    fn mark(
        &mut self,
        path: &str,
        family: LanguageFamily,
        name: &str,
        mut update: impl FnMut(usize, &[RecordCandidate], &mut RecordUsage),
    ) {
        for &index in self.indices_by_name.get(name).into_iter().flatten() {
            if self.candidates[index].family == family
                && is_candidate_visible_from(&self.candidates[index], path)
                && let Some(usage) = self.usages.get_mut(index)
            {
                update(index, self.candidates, usage);
            }
        }
    }
}

fn is_candidate_visible_from(candidate: &RecordCandidate, usage_path: &str) -> bool {
    if candidate.path == usage_path {
        return true;
    }
    if candidate.is_file_private {
        return is_in_module_subtree(&candidate.path, usage_path);
    }
    let dir = parent_dir(&candidate.path);
    if dir == "." {
        return true;
    }
    parent_dir(usage_path) == dir
        || usage_path == format!("{dir}.rs")
        || usage_path.starts_with(&format!("{dir}/"))
}

fn is_in_module_subtree(decl_path: &str, other_path: &str) -> bool {
    if decl_path == other_path {
        return true;
    }
    let subtree_dir = if is_parent_basename(decl_path) {
        parent_dir(decl_path)
    } else {
        strip_extension(decl_path).to_string()
    };
    if subtree_dir == "." {
        return true;
    }
    other_path.starts_with(&format!("{subtree_dir}/"))
}
