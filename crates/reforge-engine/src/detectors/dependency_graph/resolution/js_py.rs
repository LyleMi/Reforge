use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use tree_sitter::{Node, Tree};

use crate::lang::{
    IDENTIFIER_KIND, decode_ast_string_literal, is_comment_node_kind, push_named_children,
};
use crate::pathing::normalize_lookup_path;

pub(super) fn identifier_like(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|character| character == '_' || character.is_ascii_alphanumeric())
}

pub(super) fn javascript_import_specifiers(tree: &Tree, source: &str) -> Vec<String> {
    let mut specifiers = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "import_statement" | "export_statement" => {
                if let Some(src) = node.child_by_field_name("source")
                    && let Some(spec) = decode_ast_string_literal(src, source)
                {
                    specifiers.push(spec);
                }
            }
            "import_require_clause" => {
                let src = node.child_by_field_name("source").or_else(|| {
                    let mut cursor = node.walk();
                    node.named_children(&mut cursor)
                        .find(|child| child.kind() == "string")
                });
                if let Some(src) = src
                    && let Some(spec) = decode_ast_string_literal(src, source)
                {
                    specifiers.push(spec);
                }
            }
            "call_expression" => {
                if let Some(func) = node.child_by_field_name("function")
                    && is_js_import_or_require(func, source)
                    && let Some(args) = node.child_by_field_name("arguments")
                    && let Some(first_arg) = first_non_comment_named_child(args)
                    && first_arg.kind() == "string"
                    && let Some(spec) = decode_ast_string_literal(first_arg, source)
                {
                    specifiers.push(spec);
                }
            }
            _ => {}
        }
        push_named_children(node, &mut stack);
    }
    specifiers
}

fn first_non_comment_named_child(node: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .find(|child| !is_comment_node_kind(child.kind()))
}

fn is_js_import_or_require(func: Node<'_>, source: &str) -> bool {
    func.kind() == "import"
        || (func.kind() == IDENTIFIER_KIND
            && func.utf8_text(source.as_bytes()).ok() == Some("require"))
}

#[derive(Debug, Clone)]
pub(super) struct PythonImportStatement {
    pub(super) dots: usize,
    pub(super) module: Vec<String>,
    pub(super) names: Vec<String>,
}

pub(super) fn python_import_statements(tree: &Tree, source: &str) -> Vec<PythonImportStatement> {
    let mut imports = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "import_statement" => {
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    let target = if child.kind() == "aliased_import" {
                        child.child_by_field_name("name")
                    } else {
                        Some(child)
                    };
                    if let Some(name_node) = target
                        && let Ok(text) = name_node.utf8_text(source.as_bytes())
                    {
                        let segments = dotted_segments(text);
                        if !segments.is_empty() {
                            imports.push(PythonImportStatement {
                                dots: 0,
                                module: segments,
                                names: Vec::new(),
                            });
                        }
                    }
                }
                continue;
            }
            "import_from_statement" => {
                if let Some(stmt) = extract_python_from_import(node, source) {
                    imports.push(stmt);
                }
                continue;
            }
            _ => {}
        }
        push_named_children(node, &mut stack);
    }
    imports
}

fn extract_python_from_import(node: Node<'_>, source: &str) -> Option<PythonImportStatement> {
    let module_node = node.child_by_field_name("module_name")?;
    let (dots, module) = match module_node.kind() {
        "relative_import" => {
            let mut dots = 0usize;
            let mut module = Vec::new();
            let mut cursor = module_node.walk();
            for child in module_node.named_children(&mut cursor) {
                match child.kind() {
                    "import_prefix" => {
                        if let Ok(text) = child.utf8_text(source.as_bytes()) {
                            dots = text.chars().filter(|&ch| ch == '.').count();
                        }
                    }
                    "dotted_name" => {
                        if let Ok(text) = child.utf8_text(source.as_bytes()) {
                            module = dotted_segments(text);
                        }
                    }
                    _ => {}
                }
            }
            (dots, module)
        }
        "dotted_name" => {
            let text = module_node.utf8_text(source.as_bytes()).ok()?;
            (0, dotted_segments(text))
        }
        _ => return None,
    };

    let mut names = Vec::new();
    let mut cursor = node.walk();
    for child in node.children_by_field_name("name", &mut cursor) {
        let name_node = if child.kind() == "aliased_import" {
            child.child_by_field_name("name")
        } else {
            Some(child)
        };
        if let Some(target) = name_node
            && let Ok(text) = target.utf8_text(source.as_bytes())
        {
            let trimmed = text.trim();
            if identifier_like(trimmed) {
                names.push(trimmed.to_string());
            }
        }
    }

    Some(PythonImportStatement {
        dots,
        module,
        names,
    })
}

fn dotted_segments(text: &str) -> Vec<String> {
    text.split('.')
        .map(str::trim)
        .filter(|seg| identifier_like(seg))
        .map(str::to_string)
        .collect()
}

pub(super) fn python_local_search_roots(
    base_dir: &Path,
    root: &Path,
    index: &BTreeMap<PathBuf, String>,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut push_unique = |candidate: PathBuf| {
        let norm = normalize_lookup_path(&candidate);
        if !roots.contains(&norm) {
            roots.push(norm);
        }
    };

    let normalized_base = normalize_lookup_path(base_dir);
    let base_is_package = index.contains_key(&normalized_base.join("__init__.py"));
    let mut dir = normalized_base.clone();
    let mut outermost_pkg_root = None;
    while index.contains_key(&dir.join("__init__.py")) {
        if let Some(parent) = dir.parent() {
            let parent_buf = parent.to_path_buf();
            outermost_pkg_root = Some(parent_buf.clone());
            dir = parent_buf;
        } else {
            break;
        }
    }
    if let Some(pkg_root) = outermost_pkg_root {
        push_unique(pkg_root);
    }
    push_unique(root.to_path_buf());
    push_unique(root.join("src"));
    if !base_is_package {
        push_unique(normalized_base);
    }
    roots
}

pub(super) fn resolve_ts_nodenext_extension(
    candidate: &Path,
    index: &BTreeMap<PathBuf, String>,
) -> Option<String> {
    let ext = candidate.extension().and_then(|ext| ext.to_str())?;
    let fallbacks: &[&str] = match ext {
        "js" => &["ts", "tsx"],
        "jsx" => &["tsx", "ts"],
        "mjs" => &["mts"],
        "cjs" => &["cts"],
        _ => return None,
    };
    fallbacks.iter().find_map(|fallback_ext| {
        index
            .get(&normalize_lookup_path(
                &candidate.with_extension(fallback_ext),
            ))
            .cloned()
    })
}
