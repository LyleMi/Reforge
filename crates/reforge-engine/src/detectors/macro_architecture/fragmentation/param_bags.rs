use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Node;

use crate::evidence_analysis::{DetectedEvidenceInput, related_location};
use crate::index::ParsedSourceFile;
use crate::lang::{
    LanguageFamily, any_named_descendant, collect_js_module_exports, walk_named_tree,
};
use crate::model::{DetectedEvidence, DetectedMeasurement, DetectedSubject, MetricId, Rule};
use crate::pathing::{RustScopeTarget, rust_subtree_contains_file};

use super::super::ast_helpers::FileAst;

mod candidates;
mod usage;

use candidates::extract_candidate;
use usage::UsageAnalyzer;

const MIN_PARAM_BAG_FIELDS: usize = 3;
const MIN_OWNED_PARAM_BAG_FIELDS: usize = 4;
const MAX_LOCAL_BAG_CALLEES: usize = 4;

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
        rust_subtree_contains_file(&self.path, &self.subtree_prefix, other_path)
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
                RustScopeTarget::contains_rust_file(scope_dir, usage_path)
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
        walk_named_tree(file.tree.root_node(), |node| {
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

    let mut analyzer = UsageAnalyzer::new(&candidates, &indices_by_name, known_paths);
    for (path, file) in eligible {
        let crate_root = rust_crate_roots
            .get(path.as_str())
            .map_or("", String::as_str);
        analyzer.scan_file(FileAst::new(path, file), crate_root, file.tree.root_node());
    }
    analyzer.resolve_typescript_call_objects();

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

fn has_lifetime_param(node: Node<'_>) -> bool {
    node.child_by_field_name("type_parameters")
        .is_some_and(|p| any_named_descendant(p, |d| d.kind() == "lifetime"))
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
                Some(format!("callee `{fn_name}`")),
                Some(format!(
                    "param_bag_callee:{}:{path}:{fn_name}#{}",
                    candidate.name,
                    i + 1
                )),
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
                        Some(format!("constructs `{}`", candidate.name)),
                        Some(format!(
                            "param_bag_ctor:{}:{path}#{}",
                            candidate.name,
                            i + 1
                        )),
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
