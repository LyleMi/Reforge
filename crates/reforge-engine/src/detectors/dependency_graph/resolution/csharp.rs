use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Node;

use crate::index::ParsedSourceFile;
use crate::lang::{
    CSHARP_NAMESPACE_KINDS, IDENTIFIER_KIND, LanguageFamily, LanguageSpec, NAME_FIELD,
    node_compact_text, node_trimmed_text,
};

mod refs;

use refs::{
    CSharpFileRefs, collect_type_node, extract_qualified_chain, resolve_csharp_dependencies,
};

#[derive(Clone, Debug)]
struct CSharpAlias {
    target: String,
    extra_refs: BTreeSet<String>,
}

enum UsingKind {
    Namespace(String),
    Static(String),
    Alias(String, CSharpAlias),
}

#[derive(Default)]
pub(super) struct CSharpTypeIndex {
    by_fqn: BTreeMap<String, Vec<String>>,
    static_members: BTreeMap<String, BTreeSet<String>>,
    global_namespaces: BTreeSet<String>,
    global_static_imports: BTreeSet<String>,
    global_aliases: BTreeMap<String, CSharpAlias>,
}

pub(super) fn csharp_type_index(
    parsed_by_path: &BTreeMap<&str, &ParsedSourceFile>,
) -> CSharpTypeIndex {
    let spec = LanguageFamily::CSharp.spec();
    let mut index = CSharpTypeIndex::default();
    for parsed in parsed_by_path
        .values()
        .filter(|parsed| parsed.family == LanguageFamily::CSharp)
    {
        let mut ns_stack = Vec::new();
        let mut type_stack = Vec::new();
        collect_declarations(
            parsed.tree.root_node(),
            spec,
            parsed.file.source.as_ref(),
            &parsed.file.display_path,
            &mut ns_stack,
            &mut type_stack,
            &mut index,
        );
    }
    index
}

pub(super) fn add_csharp_dependencies(
    parsed: &ParsedSourceFile,
    index: &CSharpTypeIndex,
    graph: &mut super::super::DependencyGraph,
) -> usize {
    for target in resolve_csharp_dependencies(parsed, index) {
        graph.add_edge(parsed.file.display_path.clone(), target);
    }
    0
}

fn collect_declarations(
    node: Node<'_>,
    spec: &'static LanguageSpec,
    source: &str,
    path: &str,
    ns_stack: &mut Vec<String>,
    type_stack: &mut Vec<String>,
    index: &mut CSharpTypeIndex,
) {
    let kind = node.kind();
    if kind == "using_directive" {
        if let Some((true, using)) = parse_using(node, source) {
            match using {
                UsingKind::Namespace(ns) => {
                    index.global_namespaces.insert(ns);
                }
                UsingKind::Alias(name, alias) => {
                    index.global_aliases.insert(name, alias);
                }
                UsingKind::Static(target) => {
                    index.global_static_imports.insert(target);
                }
            }
        }
        return;
    }

    let is_block_ns = kind == "namespace_declaration";
    let pushed_ns =
        CSHARP_NAMESPACE_KINDS.contains(&kind) && push_namespace(node, source, ns_stack);
    let mut pushed_type = false;

    if !pushed_ns && let Some(type_name) = spec.extract_type_name(node, source) {
        if !type_stack.is_empty() {
            record_static_member(ns_stack, type_stack, &type_name, index);
        }
        type_stack.push(type_name);
        let fqn = stack_fqn(ns_stack, type_stack);
        let paths = index.by_fqn.entry(fqn).or_default();
        if !paths.iter().any(|existing| existing == path) {
            paths.push(path.to_string());
        }
        pushed_type = true;
    } else if !type_stack.is_empty() {
        collect_member_names(node, source, ns_stack, type_stack, index);
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_declarations(child, spec, source, path, ns_stack, type_stack, index);
    }
    if pushed_type {
        type_stack.pop();
    }
    if pushed_ns && is_block_ns {
        ns_stack.pop();
    }
}

fn collect_member_names(
    node: Node<'_>,
    source: &str,
    ns_stack: &[String],
    type_stack: &[String],
    index: &mut CSharpTypeIndex,
) {
    match node.kind() {
        "method_declaration"
        | "property_declaration"
        | "event_declaration"
        | "enum_member_declaration" => {
            if let Some(name) = node
                .child_by_field_name(NAME_FIELD)
                .and_then(|n| node_trimmed_text(n, source))
            {
                record_static_member(ns_stack, type_stack, name, index);
            }
        }
        "variable_declarator"
            if node.parent().and_then(|p| p.parent()).is_some_and(|gp| {
                matches!(gp.kind(), "field_declaration" | "event_field_declaration")
            }) =>
        {
            if let Some(name) = node
                .child_by_field_name(NAME_FIELD)
                .or_else(|| node.named_child(0))
                .and_then(|n| node_trimmed_text(n, source))
            {
                record_static_member(ns_stack, type_stack, name, index);
            }
        }
        _ => {}
    }
}

fn record_static_member(
    ns_stack: &[String],
    type_stack: &[String],
    member_name: &str,
    index: &mut CSharpTypeIndex,
) {
    if !member_name.is_empty() && !type_stack.is_empty() {
        let fqn = stack_fqn(ns_stack, type_stack);
        index
            .static_members
            .entry(fqn)
            .or_default()
            .insert(member_name.to_string());
    }
}

fn parse_using(node: Node<'_>, source: &str) -> Option<(bool, UsingKind)> {
    let parsed = crate::lang::parse_csharp_using_parts(node);
    let named = parsed.named_children;

    let target_text =
        |n: Node<'_>| extract_qualified_chain(n, source).or_else(|| node_compact_text(n, source));

    if parsed.has_eq && named.len() >= 2 {
        let alias_name = node_compact_text(named[0], source)?;
        let target = target_text(named[1])?;
        let mut alias_refs = CSharpFileRefs::default();
        collect_type_node(named[1], source, true, &mut alias_refs);
        let mut extra_refs = alias_refs.identifiers;
        extra_refs.extend(alias_refs.qualified_chains);
        return Some((
            parsed.is_global,
            UsingKind::Alias(alias_name, CSharpAlias { target, extra_refs }),
        ));
    }

    let target = target_text(named.into_iter().next()?)?;
    let kind = if parsed.is_static {
        UsingKind::Static(target)
    } else {
        UsingKind::Namespace(target)
    };
    Some((parsed.is_global, kind))
}

fn push_namespace(node: Node<'_>, source: &str, ns_stack: &mut Vec<String>) -> bool {
    let Some(cleaned) = node
        .child_by_field_name(NAME_FIELD)
        .and_then(|n| node_compact_text(n, source))
    else {
        return false;
    };
    ns_stack.push(cleaned);
    true
}

fn stack_fqn(ns_stack: &[String], type_stack: &[String]) -> String {
    join_fqn(&ns_stack.join("."), &type_stack.join("."))
}

fn join_fqn(ns: &str, name: &str) -> String {
    if ns.is_empty() {
        name.to_string()
    } else {
        format!("{ns}.{name}")
    }
}

fn strip_global(text: &str) -> (bool, &str) {
    text.strip_prefix("global::")
        .map_or((false, text), |rest| (true, rest))
}

fn is_qualified(text: &str) -> bool {
    text.contains('.') || text.starts_with("global::")
}

fn is_type_name_kind(kind: &str) -> bool {
    matches!(
        kind,
        IDENTIFIER_KIND | "generic_name" | "qualified_name" | "alias_qualified_name"
    )
}
