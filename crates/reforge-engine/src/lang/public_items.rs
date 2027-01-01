//! Per-language public-API item counters wired into `LanguageSpec::count_public_items`.

use std::collections::BTreeSet;

use tree_sitter::Node;

use super::ast::{
    FUNCTION_DECLARATION, METHOD_DECLARATION, NAME_FIELD, RustVisibility, child_by_kind,
    has_modifier_token, lean_declaration_has_modifier, rust_visibility,
    unwrap_python_decorated_def,
};

pub(crate) fn count_rust_public_items(
    root: Node<'_>,
    source: &str,
    callable_kinds: &[&str],
    type_kinds: &[&str],
    import_kinds: &[&str],
    include_tests: bool,
    is_inline_test: impl Fn(Node<'_>) -> bool,
) -> usize {
    const RUST_PUBLIC_EXTRA_KINDS: &[&str] =
        &["type_item", "const_item", "static_item", "mod_item"];
    let mut cursor = root.walk();
    root.named_children(&mut cursor)
        .filter(|child| {
            if !include_tests && is_inline_test(*child) {
                return false;
            }
            let kind = child.kind();
            let is_item = callable_kinds.contains(&kind)
                || (type_kinds.contains(&kind) && kind != "impl_item")
                || import_kinds.contains(&kind)
                || RUST_PUBLIC_EXTRA_KINDS.contains(&kind);
            is_item && has_unrestricted_rust_pub_visibility(*child, source)
        })
        .count()
}

pub(crate) fn has_unrestricted_rust_pub_visibility(node: Node<'_>, source: &str) -> bool {
    rust_visibility(node, source) == Some(RustVisibility::Public)
}

pub(crate) fn count_js_ts_public_items(root: Node<'_>, _source: &str) -> usize {
    let mut cursor = root.walk();
    root.named_children(&mut cursor)
        .filter(|child| child.kind() == "export_statement")
        .count()
}

pub(crate) fn count_python_public_items(root: Node<'_>, source: &str) -> usize {
    let mut cursor = root.walk();
    root.named_children(&mut cursor)
        .filter_map(unwrap_python_decorated_def)
        .filter(|child| {
            child
                .child_by_field_name(NAME_FIELD)
                .and_then(|name| name.utf8_text(source.as_bytes()).ok())
                .is_some_and(|name| !name.starts_with('_'))
        })
        .count()
}

pub(crate) fn count_go_public_items(root: Node<'_>, source: &str) -> usize {
    let mut count = 0;
    let mut cursor = root.walk();
    for child in root.named_children(&mut cursor) {
        match child.kind() {
            FUNCTION_DECLARATION | METHOD_DECLARATION => {
                if child
                    .child_by_field_name(NAME_FIELD)
                    .and_then(|name| name.utf8_text(source.as_bytes()).ok())
                    .is_some_and(|name| name.chars().next().is_some_and(char::is_uppercase))
                {
                    count += 1;
                }
            }
            "type_declaration" => {
                let mut inner = child.walk();
                for spec_node in child.named_children(&mut inner) {
                    if matches!(spec_node.kind(), "type_spec" | "type_alias")
                        && spec_node
                            .child_by_field_name(NAME_FIELD)
                            .and_then(|name| name.utf8_text(source.as_bytes()).ok())
                            .is_some_and(|name| name.chars().next().is_some_and(char::is_uppercase))
                    {
                        count += 1;
                    }
                }
            }
            _ => {}
        }
    }
    count
}

pub(crate) fn count_java_public_items(
    root: Node<'_>,
    source: &str,
    type_kinds: &[&str],
    member_kinds: &[&str],
) -> usize {
    let mut count = 0;
    let mut cursor = root.walk();
    for child in root.named_children(&mut cursor) {
        if type_kinds.contains(&child.kind()) {
            if has_modifier_token(child, source, &["public"]) {
                count += 1;
                count += count_java_public_members(child, source, type_kinds, member_kinds);
            }
        } else if has_modifier_token(child, source, &["public"]) {
            count += 1;
        }
    }
    count
}

fn count_java_public_members(
    type_node: Node<'_>,
    source: &str,
    type_kinds: &[&str],
    member_kinds: &[&str],
) -> usize {
    let is_interface = matches!(
        type_node.kind(),
        "interface_declaration" | "annotation_type_declaration"
    );
    let Some(body) = child_by_kind(type_node, "class_body")
        .or_else(|| child_by_kind(type_node, "interface_body"))
        .or_else(|| child_by_kind(type_node, "enum_body"))
        .or_else(|| child_by_kind(type_node, "annotation_type_body"))
    else {
        return 0;
    };
    count_java_public_body_members(body, is_interface, source, type_kinds, member_kinds)
}

fn count_java_public_body_members(
    body: Node<'_>,
    is_interface: bool,
    source: &str,
    type_kinds: &[&str],
    member_kinds: &[&str],
) -> usize {
    let mut count = 0;
    let mut cursor = body.walk();
    for member in body.named_children(&mut cursor) {
        let kind = member.kind();
        if kind == "enum_body_declarations" {
            count += count_java_public_body_members(
                member,
                is_interface,
                source,
                type_kinds,
                member_kinds,
            );
            continue;
        }
        let is_exposed = kind == "enum_constant"
            || has_modifier_token(member, source, &["public"])
            || (is_interface && !has_modifier_token(member, source, &["private"]));
        if type_kinds.contains(&kind) {
            if is_exposed {
                count += 1;
                count += count_java_public_members(member, source, type_kinds, member_kinds);
            }
            continue;
        }
        let is_member = member_kinds.contains(&kind)
            || matches!(
                kind,
                "constant_declaration" | "annotation_type_element_declaration"
            );
        if is_member && is_exposed {
            count += 1;
        }
    }
    count
}

pub(crate) fn count_csharp_public_items(
    scope: Node<'_>,
    source: &str,
    type_kinds: &[&str],
) -> usize {
    count_csharp_public_items_in(scope, source, type_kinds, false)
}

fn count_csharp_public_items_in(
    scope: Node<'_>,
    source: &str,
    type_kinds: &[&str],
    in_public_interface: bool,
) -> usize {
    let mut count = 0;
    let mut cursor = scope.walk();
    for child in scope.named_children(&mut cursor) {
        let kind = child.kind();
        if super::node_kinds::CSHARP_SCOPE_KINDS.contains(&kind) {
            count += count_csharp_public_items_in(child, source, type_kinds, in_public_interface);
            continue;
        }
        let is_exposed = has_modifier_token(child, source, &["public"])
            || (in_public_interface
                && !has_modifier_token(child, source, &["private", "internal", "protected"])
                && (type_kinds.contains(&kind)
                    || matches!(
                        kind,
                        METHOD_DECLARATION
                            | "property_declaration"
                            | "event_field_declaration"
                            | "event_declaration"
                            | "indexer_declaration"
                    )));
        if is_exposed {
            count += 1;
            if let Some(body) = child_by_kind(child, "declaration_list") {
                count += count_csharp_public_items_in(
                    body,
                    source,
                    type_kinds,
                    kind == "interface_declaration",
                );
            }
        }
    }
    count
}

pub(crate) fn count_lean_public_items(
    scope: Node<'_>,
    source: &str,
    callable_kinds: &[&str],
    type_kinds: &[&str],
) -> usize {
    let mut count = 0;
    let mut cursor = scope.walk();
    for child in scope.named_children(&mut cursor) {
        if matches!(child.kind(), "namespace" | "section") {
            count += count_lean_public_items(child, source, callable_kinds, type_kinds);
            continue;
        }
        if child.kind() != "declaration"
            || lean_declaration_has_modifier(child, source, "private")
            || lean_declaration_has_modifier(child, source, "local")
        {
            continue;
        }
        let mut inner = child.walk();
        if child.named_children(&mut inner).any(|decl| {
            let kind = decl.kind();
            callable_kinds.contains(&kind)
                || type_kinds.contains(&kind)
                || matches!(kind, "axiom" | "constant")
        }) {
            count += 1;
        }
    }
    count
}

/// Collect module-level exported identifier names from ES (`export ...`, `export { T }`,
/// `export type { T }`) and CommonJS (`exports.foo`, `module.exports = ...`) statements.
pub(crate) fn collect_js_module_exports(root: Node<'_>, source: &str) -> (bool, BTreeSet<String>) {
    let mut is_module = false;
    let mut exported = BTreeSet::new();
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        match child.kind() {
            "import_statement" => is_module = true,
            "export_statement" => {
                is_module = true;
                collect_js_export_node_names(child, source, &mut exported);
            }
            _ => collect_commonjs_export_nodes(child, source, &mut is_module, &mut exported),
        }
    }
    (is_module, exported)
}

fn collect_js_export_node_names(node: Node<'_>, source: &str, exported: &mut BTreeSet<String>) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "identifier" => {
                if let Ok(text) = child.utf8_text(source.as_bytes()) {
                    insert_js_ident(text.trim(), exported);
                }
            }
            "export_clause" => {
                let mut ec = child.walk();
                for spec in child.named_children(&mut ec) {
                    if let Some(name) = spec
                        .child_by_field_name("name")
                        .or_else(|| spec.named_child(0))
                        && let Ok(text) = name.utf8_text(source.as_bytes())
                    {
                        insert_js_ident(text.trim(), exported);
                    }
                }
            }
            "object" => collect_module_exports_rhs_node(child, source, exported),
            "lexical_declaration" | "variable_declaration" => {
                let mut decl_cursor = child.walk();
                for decl in child.named_children(&mut decl_cursor) {
                    if decl.kind() == "variable_declarator"
                        && let Some(value) = decl.child_by_field_name("value")
                    {
                        if value.kind() == "identifier" {
                            if let Ok(text) = value.utf8_text(source.as_bytes()) {
                                insert_js_ident(text.trim(), exported);
                            }
                        } else if value.kind() == "object" {
                            collect_module_exports_rhs_node(value, source, exported);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn collect_commonjs_export_nodes(
    node: Node<'_>,
    source: &str,
    is_module: &mut bool,
    exported: &mut BTreeSet<String>,
) {
    if node.kind() == "assignment_expression"
        && let (Some(left), Some(right)) = (
            node.child_by_field_name("left"),
            node.child_by_field_name("right"),
        )
        && let Ok(lhs) = left.utf8_text(source.as_bytes())
    {
        let lhs = lhs.trim();
        if let Some(prop) = lhs
            .strip_prefix("exports.")
            .or_else(|| lhs.strip_prefix("module.exports."))
        {
            *is_module = true;
            insert_js_ident(prop.trim(), exported);
            if let Ok(rhs) = right.utf8_text(source.as_bytes()) {
                insert_js_ident(rhs.trim(), exported);
            }
        } else if lhs == "module.exports" {
            *is_module = true;
            collect_module_exports_rhs_node(right, source, exported);
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_commonjs_export_nodes(child, source, is_module, exported);
    }
}

fn collect_module_exports_rhs_node(node: Node<'_>, source: &str, exported: &mut BTreeSet<String>) {
    if node.kind() == "object" {
        let mut cursor = node.walk();
        for prop in node.named_children(&mut cursor) {
            if let Ok(text) = prop.utf8_text(source.as_bytes()) {
                for part in text.split(':') {
                    insert_js_ident(part.trim(), exported);
                }
            }
        }
    } else if let Ok(text) = node.utf8_text(source.as_bytes()) {
        insert_js_ident(text.trim(), exported);
    }
}

fn insert_js_ident(ident: &str, exported: &mut BTreeSet<String>) {
    if !ident.is_empty()
        && ident
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '$')
    {
        exported.insert(ident.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::super::specs::LanguageFamily;

    #[test]
    fn counts_java_annotation_elements_and_public_enum_constants() {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_java::LANGUAGE.into())
            .unwrap();
        let spec = LanguageFamily::Java.spec();

        let ann = "public @interface Tag { String value(); int level() default 1; }";
        let ann_tree = parser.parse(ann, None).unwrap();
        // Tag + value + level = 3
        assert_eq!(spec.count_public_items(ann_tree.root_node(), ann, false), 3);

        let enum_src = "public enum Color { RED, GREEN; private void internal() {} }";
        let enum_tree = parser.parse(enum_src, None).unwrap();
        // Color + RED + GREEN = 3 (private internal excluded)
        assert_eq!(
            spec.count_public_items(enum_tree.root_node(), enum_src, false),
            3
        );
    }
}
