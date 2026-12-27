use tree_sitter::Node;

use crate::detectors::similarity::ParsedSourceFile;

use super::super::NODE_IDENTIFIER;
use super::super::model::FlowGraph;
use super::resolution::{canonical_path, resolution_key};
use super::{RustFileContext, RustIndex, text};

struct UseWalker<'a> {
    context: &'a RustFileContext<'a>,
    module: &'a str,
    graph: &'a mut FlowGraph,
    rust_index: &'a mut RustIndex,
}

pub(super) fn index_use(
    context: &RustFileContext<'_>,
    node: Node<'_>,
    module: &str,
    graph: &mut FlowGraph,
    rust_index: &mut RustIndex,
) {
    let Some(argument) = node.child_by_field_name("argument") else {
        return;
    };
    let mut walker = UseWalker {
        context,
        module,
        graph,
        rust_index,
    };
    walker.walk(argument, None);
}

impl UseWalker<'_> {
    fn walk(&mut self, node: Node<'_>, prefix: Option<&str>) {
        match node.kind() {
            "line_comment" | "block_comment" => {}
            "use_wildcard" => self.walk_wildcard(node, prefix),
            "use_list" => self.walk_list(node, prefix),
            "scoped_use_list" => self.walk_scoped_list(node, prefix),
            "use_as_clause" => self.walk_as_clause(node, prefix),
            NODE_IDENTIFIER | "scoped_identifier" | "self" | "super" | "crate" => {
                self.walk_leaf(node, prefix);
            }
            _ => {}
        }
    }

    fn walk_list(&mut self, node: Node<'_>, prefix: Option<&str>) {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.walk(child, prefix);
        }
    }

    fn walk_scoped_list(&mut self, node: Node<'_>, prefix: Option<&str>) {
        let next_prefix = match node.child_by_field_name("path") {
            Some(path_node) => {
                let Some(raw_path) = clean_rust_path(path_node, self.context.file) else {
                    return;
                };
                Some(join_rust_path(prefix, &raw_path))
            }
            None => prefix.map(str::to_owned),
        };
        if let Some(list) = node.child_by_field_name("list") {
            self.walk(list, next_prefix.as_deref());
        }
    }

    fn walk_wildcard(&mut self, node: Node<'_>, prefix: Option<&str>) {
        let wildcard_path = node
            .named_child(0)
            .and_then(|child| clean_rust_path(child, self.context.file));
        let combined = match (prefix, wildcard_path.as_deref()) {
            (Some(prefix), Some(path)) => Some(join_rust_path(Some(prefix), path)),
            (Some(prefix), None) => Some(prefix.to_owned()),
            (None, Some(path)) => Some(path.to_owned()),
            (None, None) => None,
        };
        let Some(raw_prefix) = combined else {
            self.graph
                .unresolved_in_module("rust", self.module, "unsupported glob Rust import");
            return;
        };
        let stripped = raw_prefix.strip_prefix("::").unwrap_or(&raw_prefix);
        if is_local_rust_prefix(stripped) {
            let target_module = canonical_path(stripped, self.module);
            self.rust_index
                .glob_imports
                .entry(resolution_key(self.context.crate_key, self.module))
                .or_default()
                .push(target_module);
        } else if let Some(crate_head) = stripped.split("::").next()
            && self.rust_index.workspace_crates.contains_key(crate_head)
        {
            self.rust_index
                .raw_glob_imports
                .entry(resolution_key(self.context.crate_key, self.module))
                .or_default()
                .push(stripped.to_owned());
        } else {
            self.graph
                .unresolved_in_module("rust", self.module, "unsupported glob Rust import");
        }
    }

    fn walk_as_clause(&mut self, node: Node<'_>, prefix: Option<&str>) {
        let Some(path_node) = node.child_by_field_name("path") else {
            return;
        };
        let Some(alias_node) = node.child_by_field_name("alias") else {
            return;
        };
        let Some(raw_path) = clean_rust_path(path_node, self.context.file) else {
            return;
        };
        let Some(alias) = text(alias_node, self.context.file) else {
            return;
        };
        if alias == "_" {
            return;
        }
        let full = if raw_path == "self" {
            let Some(prefix) = prefix else {
                return;
            };
            prefix.to_owned()
        } else {
            join_rust_path(prefix, &raw_path)
        };
        self.record_import(&alias, &full);
    }

    fn walk_leaf(&mut self, node: Node<'_>, prefix: Option<&str>) {
        let Some(raw_path) = clean_rust_path(node, self.context.file) else {
            return;
        };
        if raw_path == "self" {
            if let Some(prefix) = prefix {
                let alias = prefix.rsplit("::").next().unwrap_or(prefix);
                self.record_import(alias, prefix);
            }
            return;
        }
        let full = join_rust_path(prefix, &raw_path);
        let alias = full.rsplit("::").next().unwrap_or(&full);
        self.record_import(alias, &full);
    }

    fn record_import(&mut self, alias: &str, full_path: &str) {
        let stripped = full_path.strip_prefix("::").unwrap_or(full_path);
        let module_key = resolution_key(self.context.crate_key, self.module);
        if !is_local_rust_prefix(stripped) {
            self.rust_index
                .raw_imports
                .entry(module_key.clone())
                .or_default()
                .insert(alias.to_owned(), stripped.to_owned());
        }
        let target = canonical_path(full_path, self.module);
        self.graph
            .imports
            .entry(module_key)
            .or_default()
            .insert(alias.to_owned(), target);
    }
}

fn is_local_rust_prefix(prefix: &str) -> bool {
    prefix == "super"
        || prefix == "self"
        || prefix == "crate"
        || prefix.starts_with("super::")
        || prefix.starts_with("self::")
        || prefix.starts_with("crate::")
}

pub(super) fn clean_rust_path(node: Node<'_>, file: &ParsedSourceFile) -> Option<String> {
    let raw = text(node, file)?;
    let cleaned = raw
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect::<String>();
    (!cleaned.is_empty()).then_some(cleaned)
}

fn join_rust_path(prefix: Option<&str>, segment: &str) -> String {
    match prefix {
        Some(prefix) if !prefix.is_empty() => format!("{prefix}::{segment}"),
        _ => segment.to_owned(),
    }
}
