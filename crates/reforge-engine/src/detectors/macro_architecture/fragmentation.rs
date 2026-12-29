use std::path::Path;

use tree_sitter::Node;

use crate::index::ParsedSourceFile;
use crate::lang::{RustVisibility, push_named_children, rust_visibility};
use crate::model::{DependencyGraphSnapshot, DetectedEvidence, RelatedLocation};

use super::ast_helpers::{AstView, is_supported_macro_file, rel_path, rightmost_identifier};

mod param_bags;
mod shred_clusters;

pub(super) fn detect(
    root: &Path,
    parsed: &[ParsedSourceFile],
    dep_graph: &DependencyGraphSnapshot,
) -> Vec<DetectedEvidence> {
    let eligible: Vec<(String, &ParsedSourceFile)> = parsed
        .iter()
        .filter(|file| is_supported_macro_file(file))
        .map(|file| (rel_path(root, file), file))
        .collect();
    let mut detections = param_bags::detect(&eligible);
    detections.extend(shred_clusters::detect(root, &eligible, dep_graph));
    detections
}

#[derive(Clone, Copy)]
pub(super) struct FileAst<'a> {
    pub(super) path: &'a str,
    pub(super) view: AstView<'a>,
}

impl<'a> FileAst<'a> {
    pub(super) fn new(path: &'a str, file: &'a ParsedSourceFile) -> Self {
        Self {
            path,
            view: AstView::new(file.file.source.as_ref(), file.family),
        }
    }

    pub(super) fn text(&self, node: Node<'_>) -> Option<&'a str> {
        self.view.text(node).map(str::trim)
    }

    pub(super) fn type_ident(&self, node: Node<'_>) -> Option<&'a str> {
        if let Some(inner) = node
            .child_by_field_name("type")
            .or_else(|| node.child_by_field_name("name"))
        {
            return self.type_ident(inner);
        }
        let next = if node.kind().contains("generic") {
            node.named_child(0)
        } else {
            named_children(node).into_iter().last()
        };
        next.and_then(|child| self.type_ident(child))
            .or_else(|| rightmost_identifier(self.view, node))
    }

    pub(super) fn collect_idents(&self, node: Node<'_>) -> Vec<&'a str> {
        let mut identifiers = Vec::new();
        walk_ast(node, |current| {
            let is_ident = matches!(
                current.kind(),
                "type_identifier" | "identifier" | "simple_identifier"
            );
            if is_ident && let Some(text) = self.text(current).filter(|text| !text.is_empty()) {
                identifiers.push(text);
            }
            !is_ident
        });
        identifiers
    }

    pub(super) fn rust_is_private_record(&self, node: Node<'_>) -> Option<bool> {
        match rust_visibility(node, self.view.source) {
            None => Some(true),
            Some(RustVisibility::Restricted) => Some(false),
            Some(RustVisibility::Public | RustVisibility::Crate) => None,
        }
    }
}

pub(super) fn is_parent_basename(path: &str) -> bool {
    let base = path.rsplit('/').next().unwrap_or(path);
    matches!(base, "mod.rs" | "lib.rs" | "main.rs" | "__init__.py")
        || (!base.ends_with(".rs") && strip_extension(base) == "index")
}

pub(super) fn strip_extension(path: &str) -> &str {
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

pub(super) fn named_children<'tree>(node: Node<'tree>) -> Vec<Node<'tree>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

pub(super) fn count_named_children(node: Option<Node<'_>>, kind: &str) -> usize {
    node.map_or(0, |container| {
        named_children(container)
            .into_iter()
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
