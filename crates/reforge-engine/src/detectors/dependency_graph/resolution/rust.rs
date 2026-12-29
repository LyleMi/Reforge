use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use tree_sitter::{Node, Tree};

use crate::index::ParsedSourceFile;
use crate::lang::{
    ATTRIBUTE_KIND, LanguageFamily, decode_ast_string_literal, has_rust_cfg_test_attribute,
};
use crate::pathing::normalize_lookup_path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RustModuleSpecifier {
    Standard(String),
    PathOverride(String, String),
}

pub(super) fn rust_module_contexts(
    parsed_by_path: &BTreeMap<&str, &ParsedSourceFile>,
    index: &BTreeMap<PathBuf, String>,
) -> BTreeMap<PathBuf, PathBuf> {
    let mut contexts = BTreeMap::new();
    for parsed in parsed_by_path
        .values()
        .filter(|parsed| parsed.family == LanguageFamily::Rust)
    {
        let source = &parsed.file;
        let Some(parent) = source.path.parent() else {
            continue;
        };
        let context = rust_module_directory(&source.path);
        for included in rust_include_specifiers(&parsed.tree, source.source.as_ref()) {
            let included = normalize_lookup_path(&parent.join(included));
            if index.contains_key(&included) {
                contexts.insert(included, context.clone());
            }
        }
        for module in rust_module_specifiers(&parsed.tree, source.source.as_ref()) {
            if let RustModuleSpecifier::PathOverride(_, override_path) = module {
                let target = normalize_lookup_path(&parent.join(override_path));
                if index.contains_key(&target) {
                    let target_dir = target.parent().unwrap_or(parent).to_path_buf();
                    contexts.insert(target, target_dir);
                }
            }
        }
    }
    contexts
}

pub(super) fn rust_module_directory(path: &Path) -> PathBuf {
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    match path.file_stem().and_then(|stem| stem.to_str()) {
        Some("main" | "lib" | "mod") | None => parent.to_path_buf(),
        Some(stem) => parent.join(stem),
    }
}

pub(super) fn rust_crate_root(
    source_path: &Path,
    index: &BTreeMap<PathBuf, String>,
    root: &Path,
) -> PathBuf {
    let normalized = normalize_lookup_path(source_path);
    let mut src_fallback = None;
    for ancestor in normalized.ancestors().skip(1) {
        if ancestor.as_os_str().is_empty() {
            break;
        }
        if index.contains_key(&ancestor.join("lib.rs"))
            || index.contains_key(&ancestor.join("main.rs"))
        {
            return ancestor.to_path_buf();
        }
        if src_fallback.is_none()
            && ancestor.file_name().and_then(|name| name.to_str()) == Some("src")
        {
            src_fallback = Some(ancestor.to_path_buf());
        }
    }
    src_fallback.unwrap_or_else(|| normalize_lookup_path(root))
}

pub(super) fn rust_include_specifiers(tree: &Tree, source: &str) -> Vec<String> {
    let mut includes = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if has_rust_cfg_test_attribute(node, source) {
            continue;
        }
        if node.kind() == "macro_invocation"
            && node
                .child_by_field_name("macro")
                .and_then(|m| m.utf8_text(source.as_bytes()).ok())
                == Some("include")
            && let Some(path) = direct_macro_string_literal_value(node, source)
        {
            includes.push(path);
            continue;
        }
        let mut cursor = node.walk();
        let children: Vec<_> = node.named_children(&mut cursor).collect();
        stack.extend(children.into_iter().rev());
    }
    includes
}

pub(super) fn rust_module_specifiers(tree: &Tree, source: &str) -> Vec<RustModuleSpecifier> {
    let mut modules = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if node.kind() == "mod_item" {
            if has_rust_cfg_test_attribute(node, source) {
                continue;
            }
            if let Some(body) = node.child_by_field_name("body") {
                stack.push(body);
                continue;
            }
            if let Some(name) = node
                .child_by_field_name("name")
                .and_then(|n| n.utf8_text(source.as_bytes()).ok())
            {
                let spec = match rust_path_attribute(node, source) {
                    Some(override_path) => {
                        RustModuleSpecifier::PathOverride(name.to_string(), override_path)
                    }
                    None => RustModuleSpecifier::Standard(name.to_string()),
                };
                modules.push(spec);
            }
            continue;
        }
        let mut cursor = node.walk();
        let children: Vec<_> = node.named_children(&mut cursor).collect();
        stack.extend(children.into_iter().rev());
    }
    modules
}

fn rust_path_attribute(node: Node<'_>, source: &str) -> Option<String> {
    let mut sibling = node.prev_sibling();
    while let Some(prev) = sibling {
        match prev.kind() {
            "line_comment" | "block_comment" => {
                sibling = prev.prev_sibling();
            }
            "attribute_item" => {
                if let Some(path) = extract_path_attr_value(prev, source) {
                    return Some(path);
                }
                sibling = prev.prev_sibling();
            }
            _ => break,
        }
    }
    None
}

fn extract_path_attr_value(attr_item: Node<'_>, source: &str) -> Option<String> {
    let mut cursor = attr_item.walk();
    let attr = attr_item
        .named_children(&mut cursor)
        .find(|child| child.kind() == ATTRIBUTE_KIND)?;
    let mut inner = attr.walk();
    let mut named = attr.named_children(&mut inner);
    let key = named.next()?.utf8_text(source.as_bytes()).ok()?;
    if key != "path" {
        return None;
    }
    first_string_literal_value(attr, source)
}

pub(super) fn rust_use_paths(tree: &Tree, source: &str) -> Vec<(usize, Vec<String>)> {
    let mut results = Vec::new();
    let mut stack = vec![(tree.root_node(), 0usize)];
    while let Some((node, inline_mod_depth)) = stack.pop() {
        match node.kind() {
            "mod_item" => {
                if !has_rust_cfg_test_attribute(node, source)
                    && let Some(body) = node.child_by_field_name("body")
                {
                    stack.push((body, inline_mod_depth + 1));
                }
                continue;
            }
            "use_declaration" => {
                if !has_rust_cfg_test_attribute(node, source)
                    && let Some(arg) = node.child_by_field_name("argument")
                {
                    let mut collector = UsePathCollector {
                        source,
                        inline_mod_depth,
                        prefix: Vec::new(),
                        paths: &mut results,
                    };
                    collector.visit(arg);
                }
                continue;
            }
            _ => {}
        }

        let mut cursor = node.walk();
        let children: Vec<_> = node.named_children(&mut cursor).collect();
        stack.extend(children.into_iter().rev().map(|c| (c, inline_mod_depth)));
    }
    results
}

struct UsePathCollector<'a> {
    source: &'a str,
    inline_mod_depth: usize,
    prefix: Vec<String>,
    paths: &'a mut Vec<(usize, Vec<String>)>,
}

impl UsePathCollector<'_> {
    fn visit(&mut self, node: Node<'_>) {
        let saved_len = self.prefix.len();
        if let Some(list) = node.child_by_field_name("list") {
            if let Some(path) = node.child_by_field_name("path") {
                self.push_scoped_segments(path);
            }
            self.visit(list);
        } else if node.child_by_field_name("alias").is_some() {
            if let Some(path) = node.child_by_field_name("path") {
                self.visit(path);
            }
        } else if let Some(path) = node.child_by_field_name("path") {
            self.push_scoped_segments(path);
            if let Some(name) = node.child_by_field_name("name")
                && let Ok(text) = name.utf8_text(self.source.as_bytes())
                && !text.is_empty()
            {
                self.prefix.push(text.to_string());
            }
            if !self.prefix.is_empty() {
                self.paths
                    .push((self.inline_mod_depth, self.prefix.clone()));
            }
        } else if node.kind() == "use_list" {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                self.visit(child);
            }
        } else if node.kind() == "use_wildcard" {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                self.push_scoped_segments(child);
            }
            if !self.prefix.is_empty() {
                self.paths
                    .push((self.inline_mod_depth, self.prefix.clone()));
            }
        } else if node.named_child_count() == 0
            && let Ok(text) = node.utf8_text(self.source.as_bytes())
            && !text.is_empty()
        {
            if text == "self" && !self.prefix.is_empty() {
                self.paths
                    .push((self.inline_mod_depth, self.prefix.clone()));
            } else {
                self.prefix.push(text.to_string());
                self.paths
                    .push((self.inline_mod_depth, self.prefix.clone()));
            }
        }
        self.prefix.truncate(saved_len);
    }

    fn push_scoped_segments(&mut self, node: Node<'_>) {
        if let Some(path) = node.child_by_field_name("path") {
            self.push_scoped_segments(path);
            if let Some(name) = node.child_by_field_name("name") {
                self.push_scoped_segments(name);
            }
            return;
        }
        if let Ok(text) = node.utf8_text(self.source.as_bytes())
            && !text.is_empty()
        {
            self.prefix.push(text.to_string());
        }
    }
}

/// Extract a string literal ONLY when it is the sole direct argument of a macro
/// invocation (e.g. `include!("foo.rs")`), ignoring dynamic expressions like
/// `include!(concat!(env!("OUT_DIR"), "/bindings.rs"))`.
fn direct_macro_string_literal_value(macro_node: Node<'_>, source: &str) -> Option<String> {
    let mut cursor = macro_node.walk();
    let token_tree = macro_node
        .named_children(&mut cursor)
        .find(|child| child.kind() == "token_tree")?;
    let mut inner = token_tree.walk();
    let meaningful: Vec<Node<'_>> = token_tree
        .named_children(&mut inner)
        .filter(|child| !crate::lang::is_comment_node_kind(child.kind()))
        .collect();
    if meaningful.len() == 1
        && matches!(meaningful[0].kind(), "string_literal" | "raw_string_literal")
    {
        return decode_ast_string_literal(meaningful[0], source);
    }
    None
}

fn first_string_literal_value(node: Node<'_>, source: &str) -> Option<String> {
    if matches!(node.kind(), "string_literal" | "raw_string_literal") {
        return decode_ast_string_literal(node, source);
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if let Some(found) = first_string_literal_value(child, source) {
            return Some(found);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_rust(source: &str) -> Tree {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        parser.parse(source, None).unwrap()
    }

    #[test]
    fn decodes_standard_and_raw_string_paths_in_includes_and_path_attrs() {
        let source = r##"
include!("generated/a.rs");
include!(r#"generated/b.rs"#);
include!(not_a_string);
include!(concat!(env!("OUT_DIR"), "/bindings.rs"));

#[path = "custom/one.rs"]
mod one;

#[path = r#"custom/two.rs"#]
mod two;

mod plain;
"##;
        let tree = parse_rust(source);

        assert_eq!(
            rust_include_specifiers(&tree, source),
            vec!["generated/a.rs", "generated/b.rs"]
        );
        assert_eq!(
            rust_module_specifiers(&tree, source),
            vec![
                RustModuleSpecifier::PathOverride("one".into(), "custom/one.rs".into()),
                RustModuleSpecifier::PathOverride("two".into(), "custom/two.rs".into()),
                RustModuleSpecifier::Standard("plain".into()),
            ]
        );
    }

    #[test]
    fn skips_cfg_test_external_modules_and_includes() {
        let source = r##"
include!("prod_inc.rs");

#[cfg(test)]
include!("test_inc.rs");

#[cfg(test)]
mod inline_tests {
    include!("nested_test_inc.rs");
}

mod prod;

#[path = "custom/prod_override.rs"]
mod prod_override;

#[cfg(test)]
mod ignored_tests;

#[cfg(test)]
#[path = "custom/ignored_tests.rs"]
mod ignored_path_tests;

#[path = "custom/ignored_tests_reordered.rs"]
#[cfg(test)]
mod ignored_reordered_tests;
"##;
        let tree = parse_rust(source);

        assert_eq!(rust_include_specifiers(&tree, source), vec!["prod_inc.rs"]);
        assert_eq!(
            rust_module_specifiers(&tree, source),
            vec![
                RustModuleSpecifier::Standard("prod".into()),
                RustModuleSpecifier::PathOverride(
                    "prod_override".into(),
                    "custom/prod_override.rs".into()
                ),
            ]
        );
    }
}
