use std::path::Path;

use tree_sitter::Node;

use crate::index::{ParsedSourceFile, is_test_path};
use crate::lang::{
    LanguageCapability, LanguageFamily, RustVisibility, is_comment_node_kind,
    is_string_literal_kind, push_named_children, rust_visibility,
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
        node.utf8_text(self.source.as_bytes()).ok()
    }

    pub(super) fn text(&self, node: Node<'_>) -> Option<&'a str> {
        self.raw_text(node).map(str::trim)
    }

    pub(super) fn is_rust_cfg_test(&self, node: Node<'_>) -> bool {
        self.family == LanguageFamily::Rust
            && self.family.spec().is_inline_test_item(node, self.source)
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
        let mut stack = vec![node];
        while let Some(current) = stack.pop() {
            let is_ident = matches!(current.kind(), "type_identifier" | "identifier");
            if is_ident {
                if let Some(text) = self.text(current).filter(|text| !text.is_empty()) {
                    identifiers.push(text);
                }
            } else {
                push_named_children(current, &mut stack);
            }
        }
        identifiers
    }

    pub(super) fn rust_is_private_record(&self, node: Node<'_>) -> bool {
        !matches!(
            rust_visibility(node, self.source),
            Some(RustVisibility::Public | RustVisibility::Crate)
        )
    }
}

pub(super) fn rel_path(root: &Path, parsed: &ParsedSourceFile) -> String {
    rel_path_str(root, &parsed.file.display_path)
}

pub(super) fn rel_path_str(root: &Path, raw: &str) -> String {
    crate::pathing::relative_path(root, raw)
}

pub(super) fn is_supported_macro_file(root: &Path, parsed: &ParsedSourceFile) -> bool {
    let rel = rel_path(root, parsed);
    !is_test_path(Path::new(&rel))
        && parsed
            .family
            .spec()
            .capabilities
            .contains(LanguageCapability::Typed)
}

pub(super) fn parent_dir(path: &str) -> String {
    match path.rsplit_once('/') {
        Some((dir, _)) if !dir.is_empty() => dir.to_string(),
        _ => ".".to_string(),
    }
}
