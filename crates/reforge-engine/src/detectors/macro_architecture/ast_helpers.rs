use std::path::Path;

use tree_sitter::Node;

use crate::index::{ParsedSourceFile, is_test_path};
use crate::lang::{
    LanguageCapability, LanguageFamily, is_comment_node_kind, is_string_literal_kind, node_text,
    node_trimmed_text, walk_named_tree,
};

#[derive(Clone, Copy)]
pub(super) struct FileAst<'a> {
    pub(super) path: &'a str,
    pub(super) source: &'a str,
    pub(super) family: LanguageFamily,
}

impl<'a> FileAst<'a> {
    pub(super) fn new(path: &'a str, file: &'a ParsedSourceFile) -> Self {
        Self {
            path,
            source: file.file.source.as_ref(),
            family: file.family,
        }
    }

    pub(super) fn raw_text(&self, node: Node<'_>) -> Option<&'a str> {
        node_text(node, self.source)
    }

    pub(super) fn text(&self, node: Node<'_>) -> Option<&'a str> {
        node_trimmed_text(node, self.source)
    }

    pub(super) fn is_rust_cfg_test(&self, node: Node<'_>) -> bool {
        self.family.spec().is_inline_test_item(node, self.source)
    }

    fn rightmost_identifier(&self, node: Node<'_>) -> Option<&'a str> {
        for field in ["name", "attribute", "property", "field"] {
            if let Some(child) = node.child_by_field_name(field) {
                return self.rightmost_identifier(child);
            }
        }
        if node.named_child_count() == 0 {
            return self
                .raw_text(node)?
                .trim()
                .rsplit([':', '.'])
                .next()
                .filter(|part| !part.is_empty());
        }
        let mut cursor = node.walk();
        let last = node.named_children(&mut cursor).last()?;
        self.rightmost_identifier(last)
    }

    pub(super) fn subtree_has_leaf_text(&self, node: Node<'_>, target: &str) -> bool {
        let kind = node.kind();
        if is_comment_node_kind(kind) || is_string_literal_kind(kind) || kind == "string_content" {
            return false;
        }
        if node.named_child_count() == 0 && self.raw_text(node) == Some(target) {
            return true;
        }
        let mut cursor = node.walk();
        node.children(&mut cursor)
            .any(|child| self.subtree_has_leaf_text(child, target))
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
            let mut cursor = node.walk();
            node.named_children(&mut cursor).last()
        };
        next.and_then(|child| self.type_ident(child))
            .or_else(|| self.rightmost_identifier(node))
    }

    pub(super) fn collect_idents(&self, node: Node<'_>) -> Vec<&'a str> {
        let mut identifiers = Vec::new();
        walk_named_tree(node, |current| {
            if matches!(current.kind(), "type_identifier" | "identifier") {
                if let Some(text) = self.text(current) {
                    identifiers.push(text);
                }
                false
            } else {
                true
            }
        });
        identifiers
    }
}

pub(super) fn eligible_macro_rel_path(root: &Path, parsed: &ParsedSourceFile) -> Option<String> {
    if !parsed
        .family
        .spec()
        .capabilities
        .contains(LanguageCapability::Typed)
    {
        return None;
    }
    let rel = crate::pathing::relative_path(root, &parsed.file.display_path);
    (!is_test_path(Path::new(&rel))).then_some(rel)
}
