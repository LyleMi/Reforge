//! Core AST types, node/field constants, and tree helpers (leaf layer of `crate::lang`).

use tree_sitter::Node;

mod callables;
mod params;

pub(super) use callables::{
    count_go_imports, count_js_ts_imports, extract_csharp_callable, extract_go_callable,
    extract_java_callable, extract_js_ts_callable, extract_lean_callable, extract_python_callable,
    extract_rust_callable,
};
pub(super) use params::{
    field_named_parameter_names, go_parameter_names, js_ts_parameter_names, lean_parameter_names,
    python_parameter_names, rust_parameter_names,
};

pub(crate) const PYTHON_LANGUAGE: &str = "python";
pub(crate) const LEAN_LANGUAGE: &str = "lean";
pub(crate) const JAVASCRIPT_LANGUAGE: &str = "javascript";
pub(crate) const TYPESCRIPT_LANGUAGE: &str = "typescript";

pub(crate) const BODY_FIELD: &str = "body";
pub(crate) const NAME_FIELD: &str = "name";
pub(crate) const PARAMETERS_FIELD: &str = "parameters";

pub(crate) const ARROW_FUNCTION: &str = "arrow_function";
pub(crate) const FUNCTION_DECLARATION: &str = "function_declaration";
pub(crate) const FUNCTION_DEFINITION: &str = "function_definition";
pub(crate) const FUNCTION_ITEM: &str = "function_item";
pub(crate) const GENERATOR_FUNCTION_DECLARATION: &str = "generator_function_declaration";
pub(crate) const METHOD_DECLARATION: &str = "method_declaration";
pub(crate) const METHOD_DEFINITION: &str = "method_definition";

pub(crate) const IDENTIFIER_KIND: &str = "identifier";
pub(crate) const ATTRIBUTE_KIND: &str = "attribute";
pub(crate) const FIELD_IDENTIFIER_KIND: &str = "field_identifier";
pub(crate) const PROPERTY_IDENTIFIER_KIND: &str = "property_identifier";
pub(crate) const SHORTHAND_PROPERTY_IDENTIFIER_KIND: &str = "shorthand_property_identifier";

#[derive(Clone, Copy)]
pub(crate) struct DepGraphSpec {
    pub(crate) extensions: &'static [&'static str],
    pub(crate) directory_index_file: Option<&'static str>,
    pub(crate) supports_ts_nodenext: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallableBinding {
    Declared,
    Variable,
    MemberExpression,
    Anonymous,
}

#[derive(Debug, Clone)]
pub(crate) struct CallableNode<'tree> {
    pub(crate) name: Option<String>,
    pub(crate) binding: CallableBinding,
    pub(crate) parameters: Option<Node<'tree>>,
    pub(crate) body: Node<'tree>,
}

pub(crate) fn is_binding_identifier_kind(kind: &str) -> bool {
    matches!(
        kind,
        IDENTIFIER_KIND
            | FIELD_IDENTIFIER_KIND
            | PROPERTY_IDENTIFIER_KIND
            | SHORTHAND_PROPERTY_IDENTIFIER_KIND
            | "constant"
            | "name"
            | "variable_name"
    )
}

pub(crate) fn is_comment_node_kind(kind: &str) -> bool {
    kind.contains("comment") || kind == "marginalia"
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RustVisibility {
    Public,
    Crate,
    Restricted,
}

pub(crate) fn rust_visibility(node: Node<'_>, source: &str) -> Option<RustVisibility> {
    let mut cursor = node.walk();
    let vis = node
        .children(&mut cursor)
        .find(|child| child.kind() == "visibility_modifier")?;
    if vis.named_child_count() == 0 {
        return Some(RustVisibility::Public);
    }
    let mut vis_cursor = vis.walk();
    let is_crate = vis.named_children(&mut vis_cursor).any(|child| {
        child.kind() == "crate"
            || child
                .utf8_text(source.as_bytes())
                .ok()
                .is_some_and(|text| text.trim() == "crate")
    });
    if is_crate {
        Some(RustVisibility::Crate)
    } else {
        Some(RustVisibility::Restricted)
    }
}

pub(crate) fn child_by_kind<'tree>(node: Node<'tree>, kind: &str) -> Option<Node<'tree>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .find(|child| child.kind() == kind)
}

pub(crate) fn push_named_children<'tree>(node: Node<'tree>, stack: &mut Vec<Node<'tree>>) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        stack.push(child);
    }
}

pub(crate) fn node_name_text(node: Node<'_>, source: &str) -> Option<String> {
    node.child_by_field_name(NAME_FIELD)?
        .utf8_text(source.as_bytes())
        .ok()
        .map(str::to_string)
}

pub(crate) fn normalize_identifier(text: &str) -> String {
    text.trim_matches(|ch: char| !ch.is_alphanumeric() && ch != '_')
        .to_ascii_lowercase()
}

pub(crate) fn count_named_descendants(node: Node<'_>, kind: &str) -> usize {
    let mut count = usize::from(node.kind() == kind);
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        count += count_named_descendants(child, kind);
    }
    count
}

pub(crate) fn never_inline_test_module(_node: Node<'_>, _source: &str) -> bool {
    false
}

pub(crate) fn lean_declaration_has_modifier(node: Node<'_>, source: &str, modifier: &str) -> bool {
    let decl = if node.kind() == "declaration" {
        node
    } else if let Some(parent) = node.parent().filter(|p| p.kind() == "declaration") {
        parent
    } else {
        return false;
    };
    child_by_kind(decl, "decl_modifiers")
        .and_then(|mods| mods.utf8_text(source.as_bytes()).ok())
        .is_some_and(|text| text.split_whitespace().any(|token| token == modifier))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_rust_visibility_and_comment_kinds() {
        let source = r#"
fn publish() {}
pub fn plain_pub() {}
pub async fn async_pub() {}
pub(crate) fn crate_pub() {}
pub(in crate) fn in_crate_pub() {}
pub(super) fn super_pub() {}
pub(self) fn self_pub() {}
pub(in crate::inner) fn scoped_pub() {}
"#;
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        let tree = parser.parse(source, None).unwrap();
        let mut cursor = tree.root_node().walk();
        let visibilities: Vec<(String, Option<RustVisibility>)> = tree
            .root_node()
            .named_children(&mut cursor)
            .filter(|node| node.kind() == FUNCTION_ITEM)
            .map(|node| {
                let name = node
                    .child_by_field_name(NAME_FIELD)
                    .unwrap()
                    .utf8_text(source.as_bytes())
                    .unwrap()
                    .to_string();
                (name, rust_visibility(node, source))
            })
            .collect();

        assert_eq!(
            visibilities,
            vec![
                ("publish".into(), None),
                ("plain_pub".into(), Some(RustVisibility::Public)),
                ("async_pub".into(), Some(RustVisibility::Public)),
                ("crate_pub".into(), Some(RustVisibility::Crate)),
                ("in_crate_pub".into(), Some(RustVisibility::Crate)),
                ("super_pub".into(), Some(RustVisibility::Restricted)),
                ("self_pub".into(), Some(RustVisibility::Restricted)),
                ("scoped_pub".into(), Some(RustVisibility::Restricted)),
            ]
        );
        assert!(is_comment_node_kind("line_comment"));
        assert!(is_comment_node_kind("doc_comment"));
        assert!(is_comment_node_kind("marginalia"));
        assert!(!is_comment_node_kind("string_literal"));
    }
}
