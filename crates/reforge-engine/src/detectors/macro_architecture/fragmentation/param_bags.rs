use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Node;

use crate::evidence_analysis::DetectedEvidenceInput;
use crate::index::ParsedSourceFile;
use crate::lang::{
    LanguageFamily, child_by_kind, collect_js_module_exports, is_comment_node_kind,
    preceding_rust_attributes,
};
use crate::model::{DetectedEvidence, DetectedMeasurement, DetectedSubject, MetricId, Rule};
use crate::pathing::{RustScopeTarget, rust_module_subtree_prefix};

use super::super::ast_helpers::{FileAst, parent_dir};
use super::{
    ResolvedRustVisibility, any_descendant, count_named_children, related_location,
    resolve_rust_item_visibility, walk_ast,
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

#[derive(Debug, Clone, PartialEq, Eq)]
enum CandidateVisibility {
    SameFile,
    RustModuleSubtree,
    RustScopedModule(String),
    SameDirectory,
    ProjectInternal,
}

#[derive(Debug, Clone)]
struct RecordCandidate {
    name: String,
    path: String,
    dir: String,
    crate_root: String,
    subtree_prefix: String,
    line: usize,
    family: LanguageFamily,
    visibility: CandidateVisibility,
    field_count: usize,
    has_borrowed_field: bool,
}

impl RecordCandidate {
    fn is_in_module_subtree(&self, other_path: &str) -> bool {
        self.path == other_path
            || if self.subtree_prefix.is_empty() {
                other_path.ends_with(".rs")
            } else {
                other_path.starts_with(&self.subtree_prefix)
            }
    }

    fn is_visible_from(&self, usage_path: &str, usage_dir: &str, usage_crate_root: &str) -> bool {
        if self.path == usage_path {
            return true;
        }
        if self.family == LanguageFamily::Rust && self.crate_root != usage_crate_root {
            return false;
        }
        match &self.visibility {
            CandidateVisibility::SameFile => false,
            CandidateVisibility::RustModuleSubtree => self.is_in_module_subtree(usage_path),
            CandidateVisibility::RustScopedModule(scope_dir) => {
                usage_dir == scope_dir
                    || usage_path
                        .strip_prefix(scope_dir.as_str())
                        .is_some_and(|rest| rest == ".rs" || rest.starts_with('/'))
            }
            CandidateVisibility::SameDirectory => usage_dir == self.dir,
            CandidateVisibility::ProjectInternal => true,
        }
    }
}

#[derive(Debug, Default)]
struct RecordUsage {
    has_impl_or_methods: bool,
    in_container_type: bool,
    in_return_type: bool,
    in_owned_or_external_field: bool,
    callees: BTreeSet<(String, String, usize)>,
    ts_callees: BTreeSet<(bool, String)>,
    constructions: BTreeSet<(String, usize)>,
}

pub(super) fn detect(
    eligible: &[(String, &ParsedSourceFile)],
    known_paths: &BTreeSet<&str>,
    rust_crate_roots: &BTreeMap<&str, String>,
) -> Vec<DetectedEvidence> {
    let mut candidates = Vec::new();
    for (path, file) in eligible {
        let ast = FileAst::new(path, file);
        let crate_root = rust_crate_roots
            .get(path.as_str())
            .map_or("", String::as_str);
        let js_exports = (file.family == LanguageFamily::JavaScriptTypeScript)
            .then(|| collect_js_module_exports(file.tree.root_node(), file.file.source.as_ref()).1);
        walk_ast(file.tree.root_node(), |node| {
            if ast.is_rust_cfg_test(node) {
                return false;
            }
            if let Some(candidate) =
                extract_candidate(ast, node, crate_root, known_paths, js_exports.as_ref())
            {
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
        let crate_root = rust_crate_roots
            .get(path.as_str())
            .map_or("", String::as_str);
        analyzer.scan_file(FileAst::new(path, file), crate_root, file.tree.root_node());
    }
    analyzer.scan_typescript_call_objects(eligible);

    candidates
        .iter()
        .enumerate()
        .filter_map(|(idx, candidate)| {
            let usage = analyzer.usages.get(idx)?;
            qualifies_as_param_bag(candidate, usage)
                .then(|| build_param_bag_detection(candidate, usage))
        })
        .collect()
}

fn has_wire_attribute(ast: FileAst<'_>, node: Node<'_>) -> bool {
    any_descendant(node, |d| {
        d.named_child_count() == 0 && ast.text(d).is_some_and(|t| WIRE_TOKENS.contains(&t))
    })
}

fn extract_candidate(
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
            dir: parent_dir(&path),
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
        ResolvedRustVisibility::Super(target) | ResolvedRustVisibility::Restricted(target) => {
            match target {
                RustScopeTarget::CrateRoot => return None,
                RustScopeTarget::SelfModule => CandidateVisibility::RustModuleSubtree,
                RustScopeTarget::ScopedDir(dir) => CandidateVisibility::RustScopedModule(dir),
            }
        }
    };
    let body = node
        .child_by_field_name("body")
        .filter(|b| b.kind() == "field_declaration_list")?;
    let mut borrowed = node
        .child_by_field_name("type_parameters")
        .is_some_and(|p| any_descendant(p, |d| d.kind() == "lifetime"));
    let mut fields = 0usize;
    let mut cursor = body.walk();
    for child in body.named_children(&mut cursor) {
        if child.kind() == "field_declaration" {
            fields += 1;
            borrowed |= child.child_by_field_name("type").is_some_and(|ty| {
                any_descendant(ty, |d| matches!(d.kind(), "reference_type" | "lifetime"))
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
    let (mut is_private, mut is_internal, mut is_public, mut has_wire) =
        (false, false, false, false);
    if is_java {
        if let Some(mods) = child_by_kind(node, "modifiers") {
            has_wire = has_wire_attribute(ast, mods);
            let mut cursor = mods.walk();
            for c in mods.children(&mut cursor).filter(|c| !c.is_named()) {
                match ast.text(c) {
                    Some("public" | "protected") => is_public = true,
                    Some("private") => is_private = true,
                    _ => {}
                }
            }
        }
    } else {
        let mut cursor = node.walk();
        for c in node.named_children(&mut cursor) {
            match c.kind() {
                "modifier" => match ast.text(c) {
                    Some("private" | "file") => is_private = true,
                    Some("internal") => is_internal = true,
                    Some("public" | "protected") => is_public = true,
                    _ => {}
                },
                "attribute_list" => has_wire |= has_wire_attribute(ast, c),
                _ => {}
            }
        }
    }

    let body = node.child_by_field_name("body");
    if is_public
        || has_wire
        || body.is_some_and(|b| any_descendant(b, |d| d.kind() == "method_declaration"))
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
    let params = node
        .child_by_field_name("parameters")
        .or_else(|| child_by_kind(node, "parameter_list"));
    let field_count = if is_java {
        count_named_children(params, "formal_parameter")
    } else {
        let body_members = count_named_children(body, "field_declaration")
            + count_named_children(body, "property_declaration");
        count_named_children(params, "parameter").max(body_members)
    };
    Some((visibility, field_count))
}

fn csharp_is_nested_type(node: Node<'_>) -> bool {
    let mut current = node.parent();
    while let Some(parent) = current {
        match parent.kind() {
            "class_declaration"
            | "struct_declaration"
            | "record_declaration"
            | "interface_declaration" => return true,
            "namespace_declaration" | "file_scoped_namespace_declaration" | "compilation_unit" => {
                return false;
            }
            _ => current = parent.parent(),
        }
    }
    false
}

fn qualifies_as_param_bag(candidate: &RecordCandidate, usage: &RecordUsage) -> bool {
    if usage.has_impl_or_methods
        || usage.in_container_type
        || usage.in_return_type
        || usage.in_owned_or_external_field
        || usage.callees.is_empty()
        || usage.constructions.is_empty()
        || !matches_param_bag_scope(candidate, usage)
    {
        return false;
    }
    candidate.family != LanguageFamily::Rust
        || candidate.has_borrowed_field
        || (candidate.field_count >= MIN_OWNED_PARAM_BAG_FIELDS && usage.constructions.len() == 1)
}

fn matches_param_bag_scope(candidate: &RecordCandidate, usage: &RecordUsage) -> bool {
    let caller_files: BTreeSet<&str> = usage
        .constructions
        .iter()
        .map(|(p, _)| p.as_str())
        .collect();
    let callee_files: BTreeSet<&str> = usage.callees.iter().map(|(p, _, _)| p.as_str()).collect();

    if usage.callees.len() == 1
        && (caller_files.len() == 1
            || (candidate.has_borrowed_field
                && caller_files
                    .iter()
                    .all(|p| candidate.is_in_module_subtree(p))))
    {
        return true;
    }
    if usage.callees.len() > MAX_LOCAL_BAG_CALLEES || callee_files.len() != 1 {
        return false;
    }
    let single_ctor = usage.constructions.len() == 1
        && (candidate.has_borrowed_field || candidate.family != LanguageFamily::Rust);
    let single_file_borrowed = candidate.has_borrowed_field
        && candidate.visibility == CandidateVisibility::RustModuleSubtree
        && caller_files.len() == 1
        && caller_files.contains(candidate.path.as_str())
        && callee_files.contains(candidate.path.as_str());
    single_ctor || single_file_borrowed
}

fn build_param_bag_detection(candidate: &RecordCandidate, usage: &RecordUsage) -> DetectedEvidence {
    let caller_files: BTreeSet<&str> = usage
        .constructions
        .iter()
        .map(|(p, _)| p.as_str())
        .collect();
    let related = usage
        .callees
        .iter()
        .enumerate()
        .map(|(i, (path, fn_name, line))| {
            related_location(
                path,
                *line,
                format!("callee `{fn_name}`"),
                format!(
                    "param_bag_callee:{}:{path}:{fn_name}#{}",
                    candidate.name,
                    i + 1
                ),
            )
        })
        .chain(
            usage
                .constructions
                .iter()
                .take(6)
                .enumerate()
                .map(|(i, (path, line))| {
                    related_location(
                        path,
                        *line,
                        format!("constructs `{}`", candidate.name),
                        format!("param_bag_ctor:{}:{path}#{}", candidate.name, i + 1),
                    )
                }),
        )
        .collect();
    let message = format!(
        "Private parameter-bag struct `{}` ({} fields, 0 methods) is only passed to {} callee(s) from {} construction site(s) in {} file(s); inline parameters or attach cohesive behavior",
        candidate.name,
        candidate.field_count,
        usage.callees.len(),
        usage.constructions.len(),
        caller_files.len(),
    );
    let input = DetectedEvidenceInput::with_subject(
        Rule::ArtificialFragmentation,
        DetectedSubject::symbol(
            "type",
            &candidate.name,
            Some("single_caller_param_bag".into()),
        ),
        &candidate.path,
        Some(candidate.line),
        message,
        vec![DetectedMeasurement::threshold(
            MetricId::TypeMemberCount,
            candidate.field_count,
            MIN_PARAM_BAG_FIELDS,
            "fields",
        )],
    );
    DetectedEvidence::from(input.with_related_locations(related))
}

#[derive(Clone, Copy)]
struct UsageScope<'a> {
    dir: &'a str,
    crate_root: &'a str,
}

struct UsageAnalyzer<'a> {
    candidates: &'a [RecordCandidate],
    indices_by_name: &'a BTreeMap<&'a str, Vec<usize>>,
    usages: Vec<RecordUsage>,
}

impl UsageAnalyzer<'_> {
    fn scan_file(&mut self, ast: FileAst<'_>, crate_root: &str, root: Node<'_>) {
        let dir = parent_dir(ast.path);
        let scope = UsageScope {
            dir: &dir,
            crate_root,
        };
        walk_ast(root, |node| {
            if ast.is_rust_cfg_test(node) {
                return false;
            }
            self.visit_types(ast, scope, node);
            self.visit_callables_and_constructions(ast, scope, node);
            true
        });
    }

    fn scan_typescript_call_objects(&mut self, eligible: &[(String, &ParsedSourceFile)]) {
        let mut by_file: BTreeMap<&str, BTreeMap<(bool, String), Vec<usize>>> = BTreeMap::new();
        for (idx, usage) in self.usages.iter().enumerate() {
            let cand = &self.candidates[idx];
            if cand.family == LanguageFamily::JavaScriptTypeScript
                && cand.visibility == CandidateVisibility::SameFile
                && !usage.ts_callees.is_empty()
            {
                let map = by_file.entry(cand.path.as_str()).or_default();
                for key in &usage.ts_callees {
                    map.entry(key.clone()).or_default().push(idx);
                }
            }
        }
        for (path, file) in eligible {
            let Some(by_callee) = by_file.get(path.as_str()) else {
                continue;
            };
            let ast = FileAst::new(path, file);
            walk_ast(file.tree.root_node(), |node| {
                let has_obj = node.kind() == "call_expression"
                    && node.child_by_field_name("arguments").is_some_and(|args| {
                        let mut c = args.walk();
                        args.named_children(&mut c).any(|a| a.kind() == "object")
                    });
                let key = has_obj
                    .then(|| {
                        let func = node.child_by_field_name("function")?;
                        match func.kind() {
                            "identifier" => ast.text(func).map(|n| (false, n.to_string())),
                            "member_expression" => func
                                .child_by_field_name("property")
                                .and_then(|p| ast.text(p))
                                .map(|n| (true, n.to_string())),
                            _ => None,
                        }
                    })
                    .flatten();
                if let Some(indices) = key.as_ref().and_then(|k| by_callee.get(k)) {
                    let line = node.start_position().row + 1;
                    for &idx in indices {
                        self.usages[idx].constructions.insert((path.clone(), line));
                    }
                }
                true
            });
        }
    }

    fn visit_types(&mut self, ast: FileAst<'_>, scope: UsageScope<'_>, node: Node<'_>) {
        let family = ast.family;
        match node.kind() {
            "impl_item" if family == LanguageFamily::Rust => {
                let has_items = node.child_by_field_name("trait").is_some()
                    || node.child_by_field_name("body").is_some_and(|body| {
                        let mut c = body.walk();
                        body.named_children(&mut c)
                            .any(|ch| !is_comment_node_kind(ch.kind()))
                    });
                if has_items
                    && let Some(name) = node
                        .child_by_field_name("type")
                        .and_then(|t| ast.type_ident(t))
                {
                    self.mark(ast.path, scope, family, name, |_, _, u| {
                        u.has_impl_or_methods = true
                    });
                }
            }
            "generic_type" | "generic_name" | "subscript" => {
                let base = node
                    .child_by_field_name("type")
                    .or_else(|| node.child_by_field_name("name"))
                    .or_else(|| node.named_child(0));
                if base
                    .and_then(|b| ast.type_ident(b))
                    .is_some_and(|n| CONTAINER_TYPES.contains(&n))
                {
                    if let Some(args) = node.child_by_field_name("type_arguments") {
                        self.mark_refs(ast, scope, args, |u| u.in_container_type = true);
                    } else {
                        let mut c = node.walk();
                        for arg in node.named_children(&mut c).skip(1) {
                            self.mark_refs(ast, scope, arg, |u| u.in_container_type = true);
                        }
                    }
                }
            }
            "slice_type" | "array_type" | "map_type" | "channel_type" => {
                self.mark_refs(ast, scope, node, |u| u.in_container_type = true);
            }
            "struct_item" if family == LanguageFamily::Rust => {
                let Some(outer) = node.child_by_field_name("name").and_then(|n| ast.text(n)) else {
                    return;
                };
                let Some(body) = node.child_by_field_name("body") else {
                    return;
                };
                let priv_borrowed = ast.rust_is_private_record(node)
                    && node
                        .child_by_field_name("type_parameters")
                        .is_some_and(|p| any_descendant(p, |d| d.kind() == "lifetime"));
                let mut c = body.walk();
                for field in body.named_children(&mut c) {
                    if let Some(ty) = field.child_by_field_name("type") {
                        for ident in ast.collect_idents(ty) {
                            if ident != outer {
                                self.mark(ast.path, scope, family, ident, |i, cands, u| {
                                    if !(priv_borrowed && cands[i].path == ast.path) {
                                        u.in_owned_or_external_field = true;
                                    }
                                });
                            }
                        }
                    }
                }
            }
            "enum_variant" if family == LanguageFamily::Rust => {
                if let Some(body) = node.child_by_field_name("body") {
                    let mut c = body.walk();
                    for child in body.named_children(&mut c) {
                        let target = match body.kind() {
                            "field_declaration_list" => child.child_by_field_name("type"),
                            "ordered_field_declaration_list"
                                if !matches!(
                                    child.kind(),
                                    "visibility_modifier" | "attribute_item"
                                ) && !is_comment_node_kind(child.kind()) =>
                            {
                                Some(child)
                            }
                            _ => None,
                        };
                        if let Some(ty) = target {
                            self.mark_refs(ast, scope, ty, |u| u.in_owned_or_external_field = true);
                        }
                    }
                }
            }
            "property_signature"
            | "public_field_definition"
            | "field_definition"
            | "field_declaration"
            | "property_declaration"
                if family != LanguageFamily::Rust =>
            {
                let ty = node.child_by_field_name("type").or_else(|| {
                    child_by_kind(node, "variable_declaration")
                        .and_then(|d| d.child_by_field_name("type"))
                });
                if let Some(ty) = ty {
                    self.mark_embedded_field(ast, scope, ty, None);
                }
            }
            "record_declaration"
                if matches!(family, LanguageFamily::Java | LanguageFamily::CSharp) =>
            {
                let outer = node.child_by_field_name("name").and_then(|n| ast.text(n));
                if let Some(params) = node
                    .child_by_field_name("parameters")
                    .or_else(|| child_by_kind(node, "parameter_list"))
                {
                    let mut c = params.walk();
                    for param in params.named_children(&mut c) {
                        if let Some(ty) = param.child_by_field_name("type") {
                            self.mark_embedded_field(ast, scope, ty, outer);
                        }
                    }
                }
            }
            "assignment" if family == LanguageFamily::Python => {
                if let Some(cls) = python_enclosing_class(node)
                    && let Some(ty) = node.child_by_field_name("type")
                {
                    let outer = cls.child_by_field_name("name").and_then(|n| ast.text(n));
                    self.mark_embedded_field(ast, scope, ty, outer);
                }
            }
            _ => {}
        }
    }

    fn mark_embedded_field(
        &mut self,
        ast: FileAst<'_>,
        scope: UsageScope<'_>,
        ty: Node<'_>,
        skip_outer: Option<&str>,
    ) {
        for ident in ast.collect_idents(ty) {
            if skip_outer != Some(ident) {
                self.mark(ast.path, scope, ast.family, ident, |_, _, u| {
                    u.in_owned_or_external_field = true;
                });
            }
        }
    }

    fn visit_callables_and_constructions(
        &mut self,
        ast: FileAst<'_>,
        scope: UsageScope<'_>,
        node: Node<'_>,
    ) {
        let kind = node.kind();
        let family = ast.family;
        let line = node.start_position().row + 1;

        if is_callable_kind(family, kind)
            && let Some(params) = node
                .child_by_field_name("parameters")
                .or_else(|| node.child_by_field_name("parameter"))
        {
            if let Some(recv) = node.child_by_field_name("receiver") {
                self.mark_refs(ast, scope, recv, |u| u.has_impl_or_methods = true);
            }
            let fn_name = callable_name(ast, node);
            let is_ts_method = family == LanguageFamily::JavaScriptTypeScript
                && (kind == "method_definition"
                    || node.parent().is_some_and(|p| {
                        matches!(
                            p.kind(),
                            "public_field_definition" | "field_definition" | "pair"
                        )
                    }));
            for ty in extract_param_type_nodes(params) {
                self.mark_refs(ast, scope, ty, |u| {
                    u.callees
                        .insert((ast.path.to_string(), fn_name.clone(), line));
                    if family == LanguageFamily::JavaScriptTypeScript {
                        u.ts_callees.insert((is_ts_method, fn_name.clone()));
                    }
                });
            }
            let ret = node
                .child_by_field_name("return_type")
                .or_else(|| node.child_by_field_name("returns"))
                .or_else(|| node.child_by_field_name("result"))
                .or_else(|| {
                    (matches!(family, LanguageFamily::Java | LanguageFamily::CSharp)
                        && !matches!(
                            kind,
                            "constructor_declaration" | "compact_constructor_declaration"
                        ))
                    .then(|| node.child_by_field_name("type"))
                    .flatten()
                });
            if let Some(ret) = ret {
                self.mark_refs(ast, scope, ret, |u| u.in_return_type = true);
            }
            return;
        }

        match kind {
            "struct_expression" | "composite_literal" => {
                if let Some(name) = node
                    .child_by_field_name("name")
                    .or_else(|| node.child_by_field_name("type"))
                    .and_then(|t| ast.type_ident(t))
                {
                    self.record_construction(ast.path, scope, family, name, line);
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
                if let Some(name) = target.and_then(|t| ast.type_ident(t)) {
                    self.record_construction(ast.path, scope, family, name, line);
                }
            }
            "variable_declarator" | "as_expression" | "satisfies_expression"
                if family == LanguageFamily::JavaScriptTypeScript =>
            {
                let ty = if kind == "variable_declarator" {
                    node.child_by_field_name("value")
                        .is_some_and(|v| v.kind() == "object")
                        .then(|| node.child_by_field_name("type"))
                        .flatten()
                } else {
                    let mut c = node.walk();
                    let mut kids = node
                        .named_children(&mut c)
                        .filter(|ch| !is_comment_node_kind(ch.kind()));
                    kids.next()
                        .is_some_and(|lhs| lhs.kind() == "object")
                        .then(|| kids.next())
                        .flatten()
                };
                if let Some(ty) = ty {
                    for ident in ast.collect_idents(ty) {
                        self.record_construction(ast.path, scope, family, ident, line);
                    }
                }
            }
            _ => {}
        }
    }

    fn record_construction(
        &mut self,
        path: &str,
        scope: UsageScope<'_>,
        family: LanguageFamily,
        name: &str,
        line: usize,
    ) {
        self.mark(path, scope, family, name, |_, _, u| {
            u.constructions.insert((path.to_string(), line));
        });
    }

    fn mark_refs(
        &mut self,
        ast: FileAst<'_>,
        scope: UsageScope<'_>,
        node: Node<'_>,
        mut update: impl FnMut(&mut RecordUsage),
    ) {
        for ident in ast.collect_idents(node) {
            self.mark(ast.path, scope, ast.family, ident, |_, _, u| update(u));
        }
    }

    fn mark(
        &mut self,
        path: &str,
        scope: UsageScope<'_>,
        family: LanguageFamily,
        name: &str,
        mut update: impl FnMut(usize, &[RecordCandidate], &mut RecordUsage),
    ) {
        let Some(indices) = self.indices_by_name.get(name) else {
            return;
        };
        let has_same_file = indices
            .iter()
            .any(|&i| self.candidates[i].family == family && self.candidates[i].path == path);
        for &i in indices {
            let cand = &self.candidates[i];
            let matched = cand.family == family
                && if has_same_file {
                    cand.path == path
                } else {
                    cand.is_visible_from(path, scope.dir, scope.crate_root)
                };
            if matched && let Some(usage) = self.usages.get_mut(i) {
                update(i, self.candidates, usage);
            }
        }
    }
}

fn callable_name(ast: FileAst<'_>, node: Node<'_>) -> String {
    node.child_by_field_name("name")
        .or_else(|| {
            node.parent()
                .filter(|p| {
                    matches!(
                        p.kind(),
                        "variable_declarator"
                            | "public_field_definition"
                            | "field_definition"
                            | "pair"
                    )
                })
                .and_then(|p| {
                    p.child_by_field_name("name")
                        .or_else(|| p.child_by_field_name("key"))
                })
        })
        .and_then(|n| ast.text(n))
        .unwrap_or("<anonymous>")
        .to_string()
}

fn is_callable_kind(family: LanguageFamily, kind: &str) -> bool {
    family.spec().callable_kinds.contains(&kind)
        || matches!(
            kind,
            "closure_expression"
                | "func_literal"
                | "lambda_expression"
                | "anonymous_method_expression"
        )
}

fn extract_param_type_nodes<'tree>(params: Node<'tree>) -> Vec<Node<'tree>> {
    if let Some(ty) = params.child_by_field_name("type") {
        return vec![ty];
    }
    let mut types = Vec::new();
    let mut cursor = params.walk();
    for child in params.named_children(&mut cursor) {
        if let Some(ty) = child.child_by_field_name("type") {
            types.push(ty);
        } else if child.kind() == "spread_parameter" {
            let mut ic = child.walk();
            types.extend(child.named_children(&mut ic).filter(|i| {
                !matches!(i.kind(), "modifiers" | "variable_declarator")
                    && !is_comment_node_kind(i.kind())
            }));
        }
    }
    types
}

fn python_enclosing_class(assignment: Node<'_>) -> Option<Node<'_>> {
    assignment
        .parent()
        .filter(|p| p.kind() == "expression_statement")?
        .parent()
        .filter(|p| p.kind() == "block")?
        .parent()
        .filter(|p| p.kind() == "class_definition")
}
