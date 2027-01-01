use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use tree_sitter::Node;

use crate::index::ParsedSourceFile;
use crate::lang::{
    LanguageFamily, RustVisibility, rust_visibility, rust_visibility_scope_segments,
};
use crate::model::{DependencyGraphSnapshot, DetectedEvidence};
use crate::pathing::{
    RustScopeTarget, resolve_rust_restricted_scope, rust_ancestor_scope_target,
    rust_crate_source_root,
};

use super::ast_helpers::{FileAst, eligible_macro_rel_path};

mod param_bags;
mod shred_clusters;

pub(super) enum ResolvedRustVisibility {
    Public,
    Crate,
    SelfOnly,
    Scoped { is_super: bool, dir: String },
}

fn normalize_rust_scope(target: RustScopeTarget, is_super: bool) -> ResolvedRustVisibility {
    match target {
        RustScopeTarget::CrateRoot => ResolvedRustVisibility::Crate,
        RustScopeTarget::SelfModule => ResolvedRustVisibility::SelfOnly,
        RustScopeTarget::ScopedDir(dir) => ResolvedRustVisibility::Scoped { is_super, dir },
    }
}

pub(super) fn resolve_rust_item_visibility(
    node: Node<'_>,
    ast: FileAst<'_>,
    crate_root: &str,
    known_paths: &BTreeSet<&str>,
) -> Option<ResolvedRustVisibility> {
    let has_path = |candidate: &str| known_paths.contains(candidate);
    match rust_visibility(node, ast.source) {
        None | Some(RustVisibility::SelfOnly) => Some(ResolvedRustVisibility::SelfOnly),
        Some(RustVisibility::Public) => Some(ResolvedRustVisibility::Public),
        Some(RustVisibility::Crate) => Some(ResolvedRustVisibility::Crate),
        Some(RustVisibility::Super) => Some(normalize_rust_scope(
            rust_ancestor_scope_target(ast.path, 1, &[], crate_root, has_path),
            true,
        )),
        Some(RustVisibility::Restricted) => {
            let segments = rust_visibility_scope_segments(node, ast.source)?;
            resolve_rust_restricted_scope(ast.path, &segments, crate_root, has_path)
                .map(|target| normalize_rust_scope(target, false))
        }
    }
}

pub(super) fn detect(
    root: &Path,
    parsed: &[ParsedSourceFile],
    dep_graph: &DependencyGraphSnapshot,
) -> Vec<DetectedEvidence> {
    let eligible: Vec<(String, &ParsedSourceFile)> = parsed
        .iter()
        .filter_map(|file| eligible_macro_rel_path(root, file).map(|rel| (rel, file)))
        .collect();
    let known_paths: BTreeSet<&str> = eligible.iter().map(|(path, _)| path.as_str()).collect();
    let rust_crate_roots: BTreeMap<&str, String> = eligible
        .iter()
        .filter(|(_, file)| file.family == LanguageFamily::Rust)
        .map(|(path, _)| {
            (
                path.as_str(),
                rust_crate_source_root(path, |candidate| known_paths.contains(candidate)),
            )
        })
        .collect();
    let mut detections = param_bags::detect(&eligible, &known_paths, &rust_crate_roots);
    detections.extend(shred_clusters::detect(
        root,
        &eligible,
        &known_paths,
        &rust_crate_roots,
        dep_graph,
    ));
    detections
}

#[cfg(test)]
mod tests;
