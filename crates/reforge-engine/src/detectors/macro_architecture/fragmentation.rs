use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use tree_sitter::Node;

use crate::index::ParsedSourceFile;
use crate::lang::{
    LanguageFamily, RustVisibility, push_named_children, rust_visibility,
    rust_visibility_scope_segments,
};
use crate::model::{DependencyGraphSnapshot, DetectedEvidence, RelatedLocation};
use crate::pathing::{
    RustScopeTarget, resolve_rust_restricted_scope, rust_ancestor_scope_target,
    rust_crate_source_root,
};

use super::ast_helpers::{FileAst, is_supported_macro_file, rel_path};

mod param_bags;
mod shred_clusters;

pub(super) enum ResolvedRustVisibility {
    Public,
    Crate,
    SelfOnly,
    Super(RustScopeTarget),
    Restricted(RustScopeTarget),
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
        Some(RustVisibility::Super) => Some(ResolvedRustVisibility::Super(
            rust_ancestor_scope_target(ast.path, 1, &[], crate_root, has_path),
        )),
        Some(RustVisibility::Restricted) => {
            let segments = rust_visibility_scope_segments(node, ast.source)?;
            resolve_rust_restricted_scope(ast.path, &segments, crate_root, has_path)
                .map(ResolvedRustVisibility::Restricted)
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
        .filter(|file| is_supported_macro_file(root, file))
        .map(|file| (rel_path(root, file), file))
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

pub(super) fn is_parent_basename(path: &str) -> bool {
    let base = path.rsplit('/').next().unwrap_or(path);
    matches!(base, "mod.rs" | "lib.rs" | "main.rs" | "__init__.py")
        || (!base.ends_with(".rs") && strip_extension(base) == "index")
}

fn strip_extension(path: &str) -> &str {
    path.rsplit_once('.')
        .filter(|(_, ext)| !ext.contains('/'))
        .map_or(path, |(stem, _)| stem)
}

pub(super) fn related_location(
    path: &str,
    line: usize,
    name: String,
    entity_key: String,
) -> RelatedLocation {
    RelatedLocation {
        path: path.to_string(),
        line,
        name: Some(name),
        entity_key: Some(entity_key),
    }
}

pub(super) fn count_named_children(node: Option<Node<'_>>, kind: &str) -> usize {
    node.map_or(0, |container| {
        let mut cursor = container.walk();
        container
            .named_children(&mut cursor)
            .filter(|child| child.kind() == kind)
            .count()
    })
}

pub(super) fn walk_ast<'tree>(root: Node<'tree>, mut visit: impl FnMut(Node<'tree>) -> bool) {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if visit(node) {
            push_named_children(node, &mut stack);
        }
    }
}

pub(super) fn any_descendant<'tree>(
    root: Node<'tree>,
    mut predicate: impl FnMut(Node<'tree>) -> bool,
) -> bool {
    let mut found = false;
    walk_ast(root, |node| {
        found |= predicate(node);
        !found
    });
    found
}

#[cfg(test)]
mod tests;
