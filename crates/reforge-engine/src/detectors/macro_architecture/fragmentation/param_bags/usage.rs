use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Node;

use crate::lang::{
    ANONYMOUS_CALLABLE_KINDS, LanguageFamily, child_by_kind, first_non_comment_named_child,
    is_comment_node_kind, js_expression_name, record_parameter_list, walk_named_tree,
};
use crate::pathing::parent_dir;

use super::super::super::ast_helpers::FileAst;
use super::super::{ResolvedRustVisibility, resolve_rust_item_visibility};
use super::{CandidateVisibility, RecordCandidate, RecordUsage, has_lifetime_param};

const CONTAINER_TYPES: &[&str] = &[
    "Vec",
    "Option",
    "Result",
    "BTreeMap",
    "HashMap",
    "BTreeSet",
    "HashSet",
    "VecDeque",
    "IndexMap",
    "IndexSet",
    "Box",
    "Arc",
    "Rc",
    "SmallVec",
    "Cow",
    "Array",
    "ReadonlyArray",
    "Map",
    "Set",
    "Record",
    "Promise",
    "List",
    "Dict",
    "Optional",
    "Sequence",
    "Mapping",
    "Iterable",
    "IEnumerable",
    "list",
    "dict",
    "set",
    "tuple",
];

#[derive(Clone, Copy)]
struct UsageScope<'a> {
    dir: &'a str,
    crate_root: &'a str,
}

pub(super) struct UsageAnalyzer<'a> {
    candidates: &'a [RecordCandidate],
    indices_by_name: &'a BTreeMap<&'a str, Vec<usize>>,
    known_paths: &'a BTreeSet<&'a str>,
    ts_candidate_files: BTreeSet<&'a str>,
    ts_object_calls: Vec<(String, (bool, String), usize)>,
    pub(super) usages: Vec<RecordUsage>,
}

impl<'a> UsageAnalyzer<'a> {
    pub(super) fn new(
        candidates: &'a [RecordCandidate],
        indices_by_name: &'a BTreeMap<&'a str, Vec<usize>>,
        known_paths: &'a BTreeSet<&'a str>,
    ) -> Self {
        let ts_candidate_files = candidates
            .iter()
            .filter(|c| {
                c.family == LanguageFamily::JavaScriptTypeScript
                    && c.visibility == CandidateVisibility::SameFile
            })
            .map(|c| c.path.as_str())
            .collect();
        Self {
            candidates,
            indices_by_name,
            known_paths,
            ts_candidate_files,
            ts_object_calls: Vec::new(),
            usages: (0..candidates.len())
                .map(|_| RecordUsage::default())
                .collect(),
        }
    }

    pub(super) fn scan_file(&mut self, ast: FileAst<'_>, crate_root: &str, root: Node<'_>) {
        let dir = parent_dir(ast.path).to_string();
        let scope = UsageScope {
            dir: &dir,
            crate_root,
        };
        let track_ts_obj_calls = ast.family == LanguageFamily::JavaScriptTypeScript
            && self.ts_candidate_files.contains(ast.path);
        walk_named_tree(root, |node| {
            if ast.is_rust_cfg_test(node) {
                return false;
            }
            self.visit_types(ast, scope, node);
            self.visit_callables_and_constructions(ast, scope, node, track_ts_obj_calls);
            true
        });
    }

    pub(super) fn resolve_typescript_call_objects(&mut self) {
        if self.ts_object_calls.is_empty() {
            return;
        }
        let mut by_file: BTreeMap<&str, BTreeMap<(bool, String), Vec<usize>>> = BTreeMap::new();
        for (idx, usage) in self.usages.iter().enumerate() {
            let cand = &self.candidates[idx];
            if cand.family == LanguageFamily::JavaScriptTypeScript
                && cand.visibility == CandidateVisibility::SameFile
                && !usage.ts_callees.is_empty()
            {
                let map = by_file.entry(cand.path.as_str()).or_default();
                for key in &usage.ts_callees {
                    map.entry(key.clone()).or_default().push(idx);
                }
            }
        }
        for (path, key, line) in std::mem::take(&mut self.ts_object_calls) {
            if let Some(indices) = by_file
                .get(path.as_str())
                .and_then(|by_callee| by_callee.get(&key))
            {
                for &idx in indices {
                    self.usages[idx].constructions.insert((path.clone(), line));
                }
            }
        }
    }

    fn visit_types(&mut self, ast: FileAst<'_>, scope: UsageScope<'_>, node: Node<'_>) {
        let family = ast.family;
        match node.kind() {
            "impl_item" if family == LanguageFamily::Rust => {
                let has_items = node.child_by_field_name("trait").is_some()
                    || node
                        .child_by_field_name("body")
                        .is_some_and(|body| first_non_comment_named_child(body).is_some());
                if has_items
                    && let Some(name) = node
                        .child_by_field_name("type")
                        .and_then(|t| ast.type_ident(t))
                {
                    self.mark(ast.path, scope, family, name, |_, _, u| {
                        u.has_impl_or_methods = true
                    });
                }
            }
            "generic_type" | "generic_name" | "subscript" => {
                let base = node
                    .child_by_field_name("type")
                    .or_else(|| node.child_by_field_name("name"))
                    .or_else(|| node.named_child(0));
                if base
                    .and_then(|b| ast.type_ident(b))
                    .is_some_and(|n| CONTAINER_TYPES.contains(&n))
                {
                    if let Some(args) = node.child_by_field_name("type_arguments") {
                        self.mark_refs(ast, scope, args, |u| u.in_container_type = true);
                    } else {
                        let mut c = node.walk();
                        for arg in node.named_children(&mut c).skip(1) {
                            self.mark_refs(ast, scope, arg, |u| u.in_container_type = true);
                        }
                    }
                }
            }
            "slice_type" | "array_type" | "map_type" | "channel_type" => {
                self.mark_refs(ast, scope, node, |u| u.in_container_type = true);
            }
            "struct_item" if family == LanguageFamily::Rust => {
                let Some(outer) = node.child_by_field_name("name").and_then(|n| ast.text(n)) else {
                    return;
                };
                let Some(body) = node.child_by_field_name("body") else {
                    return;
                };
                let is_private_record = !matches!(
                    resolve_rust_item_visibility(node, ast, scope.crate_root, self.known_paths),
                    Some(ResolvedRustVisibility::Public | ResolvedRustVisibility::Crate)
                );
                let priv_borrowed = is_private_record && has_lifetime_param(node);
                let mut c = body.walk();
                for field in body.named_children(&mut c) {
                    if let Some(ty) = field.child_by_field_name("type") {
                        for ident in ast.collect_idents(ty) {
                            if ident != outer {
                                self.mark(ast.path, scope, family, ident, |i, cands, u| {
                                    if !(priv_borrowed && cands[i].path == ast.path) {
                                        u.in_owned_or_external_field = true;
                                    }
                                });
                            }
                        }
                    }
                }
            }
            "enum_variant" if family == LanguageFamily::Rust => {
                if let Some(body) = node.child_by_field_name("body") {
                    let mut c = body.walk();
                    for child in body.named_children(&mut c) {
                        let target = match body.kind() {
                            "field_declaration_list" => child.child_by_field_name("type"),
                            "ordered_field_declaration_list"
                                if !matches!(
                                    child.kind(),
                                    "visibility_modifier" | "attribute_item"
                                ) && !is_comment_node_kind(child.kind()) =>
                            {
                                Some(child)
                            }
                            _ => None,
                        };
                        if let Some(ty) = target {
                            self.mark_refs(ast, scope, ty, |u| u.in_owned_or_external_field = true);
                        }
                    }
                }
            }
            "property_signature"
            | "public_field_definition"
            | "field_definition"
            | "field_declaration"
            | "property_declaration"
                if family != LanguageFamily::Rust =>
            {
                let ty = node.child_by_field_name("type").or_else(|| {
                    child_by_kind(node, "variable_declaration")
                        .and_then(|d| d.child_by_field_name("type"))
                });
                if let Some(ty) = ty {
                    self.mark_embedded_field(ast, scope, ty, None);
                }
            }
            "record_declaration"
                if matches!(family, LanguageFamily::Java | LanguageFamily::CSharp) =>
            {
                let outer = node.child_by_field_name("name").and_then(|n| ast.text(n));
                if let Some(params) = record_parameter_list(node) {
                    let mut c = params.walk();
                    for param in params.named_children(&mut c) {
                        if let Some(ty) = param.child_by_field_name("type") {
                            self.mark_embedded_field(ast, scope, ty, outer);
                        }
                    }
                }
            }
            "assignment" if family == LanguageFamily::Python => {
                if let Some(cls) = python_enclosing_class(node)
                    && let Some(ty) = node.child_by_field_name("type")
                {
                    let outer = cls.child_by_field_name("name").and_then(|n| ast.text(n));
                    self.mark_embedded_field(ast, scope, ty, outer);
                }
            }
            _ => {}
        }
    }

    fn mark_embedded_field(
        &mut self,
        ast: FileAst<'_>,
        scope: UsageScope<'_>,
        ty: Node<'_>,
        skip_outer: Option<&str>,
    ) {
        for ident in ast.collect_idents(ty) {
            if skip_outer != Some(ident) {
                self.mark(ast.path, scope, ast.family, ident, |_, _, u| {
                    u.in_owned_or_external_field = true;
                });
            }
        }
    }

    fn visit_callables_and_constructions(
        &mut self,
        ast: FileAst<'_>,
        scope: UsageScope<'_>,
        node: Node<'_>,
        track_ts_obj_calls: bool,
    ) {
        let kind = node.kind();
        let family = ast.family;
        let line = node.start_position().row + 1;

        if is_callable_kind(family, kind)
            && let Some(params) = node
                .child_by_field_name("parameters")
                .or_else(|| node.child_by_field_name("parameter"))
        {
            if let Some(recv) = node.child_by_field_name("receiver") {
                self.mark_refs(ast, scope, recv, |u| u.has_impl_or_methods = true);
            }
            let fn_name = callable_name(ast, node);
            let is_ts_method = family == LanguageFamily::JavaScriptTypeScript
                && (kind == "method_definition"
                    || node.parent().is_some_and(|p| {
                        matches!(
                            p.kind(),
                            "public_field_definition" | "field_definition" | "pair"
                        )
                    }));
            for ty in extract_param_type_nodes(params) {
                self.mark_refs(ast, scope, ty, |u| {
                    u.callees
                        .insert((ast.path.to_string(), fn_name.clone(), line));
                    if family == LanguageFamily::JavaScriptTypeScript {
                        u.ts_callees.insert((is_ts_method, fn_name.clone()));
                    }
                });
            }
            let ret = node
                .child_by_field_name("return_type")
                .or_else(|| node.child_by_field_name("returns"))
                .or_else(|| node.child_by_field_name("result"))
                .or_else(|| {
                    (matches!(family, LanguageFamily::Java | LanguageFamily::CSharp)
                        && !matches!(
                            kind,
                            "constructor_declaration" | "compact_constructor_declaration"
                        ))
                    .then(|| node.child_by_field_name("type"))
                    .flatten()
                });
            if let Some(ret) = ret {
                self.mark_refs(ast, scope, ret, |u| u.in_return_type = true);
            }
            return;
        }

        if track_ts_obj_calls
            && kind == "call_expression"
            && let Some(key) = extract_ts_object_call_key(ast, node)
        {
            self.ts_object_calls.push((ast.path.to_string(), key, line));
            return;
        }

        match kind {
            "struct_expression" | "composite_literal" => {
                if let Some(name) = node
                    .child_by_field_name("name")
                    .or_else(|| node.child_by_field_name("type"))
                    .and_then(|t| ast.type_ident(t))
                {
                    self.record_construction(ast.path, scope, family, name, line);
                }
            }
            "call" | "object_creation_expression" | "call_expression"
                if !matches!(
                    family,
                    LanguageFamily::Rust
                        | LanguageFamily::JavaScriptTypeScript
                        | LanguageFamily::Go
                ) =>
            {
                let target = node
                    .child_by_field_name("function")
                    .or_else(|| node.child_by_field_name("type"))
                    .or_else(|| node.named_child(0));
                if let Some(name) = target.and_then(|t| ast.type_ident(t)) {
                    self.record_construction(ast.path, scope, family, name, line);
                }
            }
            "variable_declarator" | "as_expression" | "satisfies_expression"
                if family == LanguageFamily::JavaScriptTypeScript =>
            {
                let ty = if kind == "variable_declarator" {
                    node.child_by_field_name("value")
                        .is_some_and(|v| v.kind() == "object")
                        .then(|| node.child_by_field_name("type"))
                        .flatten()
                } else {
                    let mut c = node.walk();
                    let mut kids = node
                        .named_children(&mut c)
                        .filter(|ch| !is_comment_node_kind(ch.kind()));
                    kids.next()
                        .is_some_and(|lhs| lhs.kind() == "object")
                        .then(|| kids.next())
                        .flatten()
                };
                if let Some(ty) = ty {
                    for ident in ast.collect_idents(ty) {
                        self.record_construction(ast.path, scope, family, ident, line);
                    }
                }
            }
            _ => {}
        }
    }

    fn record_construction(
        &mut self,
        path: &str,
        scope: UsageScope<'_>,
        family: LanguageFamily,
        name: &str,
        line: usize,
    ) {
        self.mark(path, scope, family, name, |_, _, u| {
            u.constructions.insert((path.to_string(), line));
        });
    }

    fn mark_refs(
        &mut self,
        ast: FileAst<'_>,
        scope: UsageScope<'_>,
        node: Node<'_>,
        mut update: impl FnMut(&mut RecordUsage),
    ) {
        for ident in ast.collect_idents(node) {
            self.mark(ast.path, scope, ast.family, ident, |_, _, u| update(u));
        }
    }

    fn mark(
        &mut self,
        path: &str,
        scope: UsageScope<'_>,
        family: LanguageFamily,
        name: &str,
        mut update: impl FnMut(usize, &[RecordCandidate], &mut RecordUsage),
    ) {
        let Some(indices) = self.indices_by_name.get(name) else {
            return;
        };
        let has_same_file = indices
            .iter()
            .any(|&i| self.candidates[i].family == family && self.candidates[i].path == path);
        for &i in indices {
            let cand = &self.candidates[i];
            let matched = cand.family == family
                && if has_same_file {
                    cand.path == path
                } else {
                    cand.is_visible_from(path, scope.dir, scope.crate_root)
                };
            if matched && let Some(usage) = self.usages.get_mut(i) {
                update(i, self.candidates, usage);
            }
        }
    }
}

fn extract_ts_object_call_key(ast: FileAst<'_>, node: Node<'_>) -> Option<(bool, String)> {
    let args = node.child_by_field_name("arguments")?;
    let mut c = args.walk();
    if !args.named_children(&mut c).any(|a| a.kind() == "object") {
        return None;
    }
    let func = node.child_by_field_name("function")?;
    match func.kind() {
        "identifier" => ast.text(func).map(|n| (false, n.to_string())),
        "member_expression" => func
            .child_by_field_name("property")
            .and_then(|p| ast.text(p))
            .map(|n| (true, n.to_string())),
        _ => None,
    }
}

fn callable_name(ast: FileAst<'_>, node: Node<'_>) -> String {
    node.child_by_field_name("name")
        .and_then(|n| ast.text(n))
        .map(str::to_string)
        .or_else(|| js_expression_name(node, ast.source))
        .unwrap_or_else(|| "<anonymous>".to_string())
}

fn is_callable_kind(family: LanguageFamily, kind: &str) -> bool {
    family.spec().callable_kinds.contains(&kind) || ANONYMOUS_CALLABLE_KINDS.contains(&kind)
}

fn extract_param_type_nodes<'tree>(params: Node<'tree>) -> Vec<Node<'tree>> {
    if let Some(ty) = params.child_by_field_name("type") {
        return vec![ty];
    }
    let mut types = Vec::new();
    let mut cursor = params.walk();
    for child in params.named_children(&mut cursor) {
        if let Some(ty) = child.child_by_field_name("type") {
            types.push(ty);
        } else if child.kind() == "spread_parameter" {
            let mut ic = child.walk();
            types.extend(child.named_children(&mut ic).filter(|i| {
                !matches!(i.kind(), "modifiers" | "variable_declarator")
                    && !is_comment_node_kind(i.kind())
            }));
        }
    }
    types
}

fn python_enclosing_class(assignment: Node<'_>) -> Option<Node<'_>> {
    assignment
        .parent()
        .filter(|p| p.kind() == "expression_statement")?
        .parent()
        .filter(|p| p.kind() == "block")?
        .parent()
        .filter(|p| p.kind() == "class_definition")
}
