use std::path::Path;

use tree_sitter::Node;

use crate::index::{ParsedSourceFile, is_test_path};
use crate::lang::{LanguageCapability, LanguageFamily, has_rust_cfg_test_attribute};

#[derive(Clone, Copy)]
pub(super) struct AstView<'a> {
    pub(super) source: &'a str,
    pub(super) family: LanguageFamily,
}

impl<'a> AstView<'a> {
    pub(super) fn new(source: &'a str, family: LanguageFamily) -> Self {
        Self { source, family }
    }

    pub(super) fn text(&self, node: Node<'_>) -> Option<&'a str> {
        node.utf8_text(self.source.as_bytes()).ok()
    }

    pub(super) fn is_rust_cfg_test(&self, node: Node<'_>) -> bool {
        self.family == LanguageFamily::Rust && has_rust_cfg_test_attribute(node, self.source)
    }
}

pub(super) fn rel_path(root: &Path, parsed: &ParsedSourceFile) -> String {
    rel_path_str(root, &parsed.file.display_path)
}

pub(super) fn rel_path_str(root: &Path, raw: &str) -> String {
    crate::pathing::relative_path(root, raw)
}

pub(super) fn is_supported_macro_file(parsed: &ParsedSourceFile) -> bool {
    !is_test_path(Path::new(&parsed.file.display_path))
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

pub(super) fn rightmost_identifier<'a>(view: AstView<'a>, node: Node<'_>) -> Option<&'a str> {
    for field in ["name", "attribute", "property", "field"] {
        if let Some(child) = node.child_by_field_name(field) {
            return rightmost_identifier(view, child);
        }
    }
    if node.named_child_count() == 0 {
        return view
            .text(node)?
            .trim()
            .rsplit([':', '.'])
            .next()
            .filter(|part| !part.is_empty());
    }
    let mut cursor = node.walk();
    let last = node.named_children(&mut cursor).last()?;
    rightmost_identifier(view, last)
}

pub(super) fn subtree_has_leaf_text(view: AstView<'_>, node: Node<'_>, target: &str) -> bool {
    if node.named_child_count() == 0 && view.text(node) == Some(target) {
        return true;
    }
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .any(|child| subtree_has_leaf_text(view, child, target))
}
