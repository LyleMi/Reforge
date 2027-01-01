use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use tree_sitter::{Node, Tree};

use crate::index::ParsedSourceFile;
use crate::lang::{
    ATTRIBUTE_KIND, LanguageFamily, decode_ast_string_literal, expand_rust_use_argument,
    is_comment_node_kind, preceding_rust_attributes,
};
use crate::pathing::{
    normalize_lookup_path, rust_crate_root as shared_rust_crate_root,
    rust_module_directory as shared_rust_module_directory,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum InlineModSegment {
    Name(String),
    PathOverride(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RustModuleSpecifier {
    Standard {
        inline_path: Vec<InlineModSegment>,
        name: String,
    },
    PathOverride {
        inline_path: Vec<InlineModSegment>,
        path: String,
    },
}

pub(super) fn resolve_rust_inline_mod_dir(
    source_parent: &Path,
    file_module_dir: &Path,
    inline_path: &[InlineModSegment],
    is_path_override: bool,
) -> PathBuf {
    if inline_path.is_empty() {
        return if is_path_override {
            source_parent.to_path_buf()
        } else {
            file_module_dir.to_path_buf()
        };
    }
    let mut dir = match &inline_path[0] {
        InlineModSegment::Name(seg) => file_module_dir.join(seg.strip_prefix("r#").unwrap_or(seg)),
        InlineModSegment::PathOverride(seg) => source_parent.join(seg),
    };
    for segment in &inline_path[1..] {
        match segment {
            InlineModSegment::Name(seg) => {
                dir = dir.join(seg.strip_prefix("r#").unwrap_or(seg));
            }
            InlineModSegment::PathOverride(seg) => {
                dir = dir.join(seg);
            }
        }
    }
    dir
}

#[derive(Debug, Default)]
pub(super) struct RustFileDependencies {
    pub(super) includes: Vec<String>,
    pub(super) modules: Vec<RustModuleSpecifier>,
    pub(super) uses: Vec<(Vec<InlineModSegment>, Vec<String>)>,
}

pub(super) fn collect_rust_file_dependencies<'a>(
    parsed_by_path: &BTreeMap<&'a str, &ParsedSourceFile>,
) -> BTreeMap<&'a str, RustFileDependencies> {
    parsed_by_path
        .iter()
        .filter(|(_, parsed)| parsed.family == LanguageFamily::Rust)
        .map(|(&path, parsed)| {
            (
                path,
                extract_rust_file_dependencies(&parsed.tree, parsed.file.source.as_ref()),
            )
        })
        .collect()
}

fn record_pass_context(
    target: PathBuf,
    desired: PathBuf,
    next_contexts: &mut BTreeMap<PathBuf, PathBuf>,
    ambiguous: &mut BTreeSet<PathBuf>,
) {
    if ambiguous.contains(&target) {
        return;
    }
    match next_contexts.get(&target) {
        None => {
            next_contexts.insert(target, desired);
        }
        Some(existing) if *existing == desired => {}
        Some(_) => {
            next_contexts.remove(&target);
            ambiguous.insert(target);
        }
    }
}

pub(super) fn rust_module_contexts(
    parsed_by_path: &BTreeMap<&str, &ParsedSourceFile>,
    rust_deps: &BTreeMap<&str, RustFileDependencies>,
    index: &BTreeMap<PathBuf, String>,
) -> BTreeMap<PathBuf, PathBuf> {
    let mut contexts: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    let mut ambiguous: BTreeSet<PathBuf> = BTreeSet::new();
    let max_passes = rust_deps.len().max(1) + 1;
    for _ in 0..max_passes {
        let mut next_contexts = BTreeMap::new();
        for (&path, deps) in rust_deps {
            let Some(parsed) = parsed_by_path.get(path) else {
                continue;
            };
            let source = &parsed.file;
            let Some(parent) = source.path.parent() else {
                continue;
            };
            let normalized_source = normalize_lookup_path(&source.path);
            let context = contexts
                .get(&normalized_source)
                .cloned()
                .unwrap_or_else(|| rust_module_directory(&source.path, index));
            for included in &deps.includes {
                let included = normalize_lookup_path(&parent.join(included));
                if index.contains_key(&included) {
                    record_pass_context(
                        included,
                        context.clone(),
                        &mut next_contexts,
                        &mut ambiguous,
                    );
                }
            }
            for module in &deps.modules {
                if let RustModuleSpecifier::PathOverride {
                    inline_path,
                    path: override_path,
                } = module
                {
                    let base = resolve_rust_inline_mod_dir(parent, &context, inline_path, true);
                    let target = normalize_lookup_path(&base.join(override_path));
                    if index.contains_key(&target) {
                        let target_dir = target.parent().unwrap_or(&base).to_path_buf();
                        record_pass_context(target, target_dir, &mut next_contexts, &mut ambiguous);
                    }
                }
            }
        }
        if next_contexts == contexts {
            break;
        }
        contexts = next_contexts;
    }
    contexts
}

pub(super) fn rust_module_directory(path: &Path, index: &BTreeMap<PathBuf, String>) -> PathBuf {
    shared_rust_module_directory(path, |candidate| index.contains_key(candidate))
}

pub(super) fn rust_crate_root(
    source_path: &Path,
    index: &BTreeMap<PathBuf, String>,
    root: &Path,
) -> PathBuf {
    shared_rust_crate_root(source_path, |candidate| index.contains_key(candidate), root)
}

pub(super) fn extract_rust_file_dependencies(tree: &Tree, source: &str) -> RustFileDependencies {
    let mut deps = RustFileDependencies::default();
    let mut inline_stack = Vec::new();
    walk_rust_file_dependencies(tree.root_node(), source, &mut inline_stack, &mut deps);
    deps
}

fn walk_rust_file_dependencies(
    node: Node<'_>,
    source: &str,
    inline_stack: &mut Vec<InlineModSegment>,
    deps: &mut RustFileDependencies,
) {
    if crate::lang::LanguageFamily::Rust
        .spec()
        .is_inline_test_item(node, source)
    {
        return;
    }
    match node.kind() {
        "mod_item" => {
            let name = node
                .child_by_field_name("name")
                .and_then(|n| n.utf8_text(source.as_bytes()).ok());
            let path_attr = rust_path_attribute(node, source);
            if let Some(body) = node.child_by_field_name("body") {
                let segment = match (path_attr, name) {
                    (Some(override_dir), _) => Some(InlineModSegment::PathOverride(override_dir)),
                    (None, Some(mod_name)) => Some(InlineModSegment::Name(mod_name.to_string())),
                    (None, None) => None,
                };
                if let Some(seg) = segment {
                    inline_stack.push(seg);
                    walk_rust_file_dependencies(body, source, inline_stack, deps);
                    inline_stack.pop();
                } else {
                    walk_rust_file_dependencies(body, source, inline_stack, deps);
                }
            } else if let Some(name) = name {
                let spec = match path_attr {
                    Some(override_path) => RustModuleSpecifier::PathOverride {
                        inline_path: inline_stack.clone(),
                        path: override_path,
                    },
                    None => RustModuleSpecifier::Standard {
                        inline_path: inline_stack.clone(),
                        name: name.to_string(),
                    },
                };
                deps.modules.push(spec);
            }
            return;
        }
        "use_declaration" => {
            if let Some(arg) = node.child_by_field_name("argument") {
                for mut segments in expand_rust_use_argument(arg, source) {
                    if segments.last().is_some_and(|seg| seg == "*") {
                        segments.pop();
                    }
                    if !segments.is_empty() {
                        deps.uses.push((inline_stack.clone(), segments));
                    }
                }
            }
            return;
        }
        "macro_invocation" => {
            if node
                .child_by_field_name("macro")
                .and_then(|m| m.utf8_text(source.as_bytes()).ok())
                == Some("include")
                && let Some(path) = direct_macro_string_literal_value(node, source)
            {
                deps.includes.push(path);
                return;
            }
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk_rust_file_dependencies(child, source, inline_stack, deps);
    }
}

fn rust_path_attribute(node: Node<'_>, source: &str) -> Option<String> {
    preceding_rust_attributes(node).find_map(|attr| extract_path_attr_value(attr, source))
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
        .filter(|child| !is_comment_node_kind(child.kind()))
        .collect();
    if meaningful.len() == 1
        && matches!(
            meaningful[0].kind(),
            "string_literal" | "raw_string_literal"
        )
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
        let deps = extract_rust_file_dependencies(&tree, source);

        assert_eq!(deps.includes, vec!["generated/a.rs", "generated/b.rs"]);
        assert_eq!(
            deps.modules,
            vec![
                RustModuleSpecifier::PathOverride {
                    inline_path: Vec::new(),
                    path: "custom/one.rs".into(),
                },
                RustModuleSpecifier::PathOverride {
                    inline_path: Vec::new(),
                    path: "custom/two.rs".into(),
                },
                RustModuleSpecifier::Standard {
                    inline_path: Vec::new(),
                    name: "plain".into(),
                },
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
        let deps = extract_rust_file_dependencies(&tree, source);

        assert_eq!(deps.includes, vec!["prod_inc.rs"]);
        assert_eq!(
            deps.modules,
            vec![
                RustModuleSpecifier::Standard {
                    inline_path: Vec::new(),
                    name: "prod".into(),
                },
                RustModuleSpecifier::PathOverride {
                    inline_path: Vec::new(),
                    path: "custom/prod_override.rs".into(),
                },
            ]
        );
    }

    #[test]
    fn skips_comments_inside_rust_use_trees() {
        let source = r#"
use crate::{
    /* note */ alpha,
    beta::/* mid */gamma,
    // trailing comment
    delta::*,
};
"#;
        let tree = parse_rust(source);
        let deps = extract_rust_file_dependencies(&tree, source);

        assert_eq!(
            deps.uses,
            vec![
                (Vec::new(), vec!["crate".into(), "alpha".into()]),
                (
                    Vec::new(),
                    vec!["crate".into(), "beta".into(), "gamma".into()]
                ),
                (Vec::new(), vec!["crate".into(), "delta".into()]),
            ]
        );
    }
}
