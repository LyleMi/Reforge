use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Node;

use crate::index::ParsedSourceFile;
use crate::lang::{
    IDENTIFIER_KIND, LanguageFamily, LanguageSpec, NAME_FIELD, is_comment_node_kind,
    is_string_literal_kind,
};

#[derive(Default)]
pub(super) struct CSharpTypeIndex {
    by_namespace: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    by_qualified_name: BTreeMap<String, Vec<String>>,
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
        let source = parsed.file.source.as_ref();
        let mut namespaces = Vec::new();
        let mut types = Vec::new();
        collect_csharp_declarations(
            parsed.tree.root_node(),
            spec,
            source,
            &mut namespaces,
            &mut types,
        );
        let namespace = namespaces.first().cloned().unwrap_or_default();
        for type_name in types {
            let paths = index
                .by_namespace
                .entry(namespace.clone())
                .or_default()
                .entry(type_name.clone())
                .or_default();
            if !paths.contains(&parsed.file.display_path) {
                paths.push(parsed.file.display_path.clone());
            }
            if !namespace.is_empty() {
                let qualified = format!("{namespace}.{type_name}");
                let paths = index.by_qualified_name.entry(qualified).or_default();
                if !paths.contains(&parsed.file.display_path) {
                    paths.push(parsed.file.display_path.clone());
                }
            }
        }
    }
    index
}

fn collect_csharp_declarations(
    node: Node<'_>,
    spec: &'static LanguageSpec,
    source: &str,
    namespaces: &mut Vec<String>,
    types: &mut Vec<String>,
) {
    match node.kind() {
        "namespace_declaration" | "file_scoped_namespace_declaration" => {
            if let Some(name) = node
                .child_by_field_name(NAME_FIELD)
                .and_then(|n| n.utf8_text(source.as_bytes()).ok())
            {
                let cleaned = compact_qualified_name(name);
                if !cleaned.is_empty() {
                    namespaces.push(cleaned);
                }
            }
        }
        _ => {
            if let Some(type_name) = spec.extract_type_name(node, source) {
                types.push(type_name);
            }
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_csharp_declarations(child, spec, source, namespaces, types);
    }
}

#[derive(Default)]
struct CSharpFileRefs {
    declared_namespaces: Vec<String>,
    imported_namespaces: Vec<String>,
    static_imports: Vec<String>,
    aliases: Vec<(String, String)>,
    identifiers: BTreeSet<String>,
    qualified_chains: BTreeSet<String>,
}

pub(super) fn resolve_csharp_dependencies(
    parsed: &ParsedSourceFile,
    index: &CSharpTypeIndex,
) -> Vec<String> {
    let mut refs = CSharpFileRefs::default();
    collect_csharp_refs(
        parsed.tree.root_node(),
        parsed.file.source.as_ref(),
        &mut refs,
    );

    let mut targets = BTreeSet::new();
    add_namespace_targets(
        refs.declared_namespaces
            .iter()
            .map(String::as_str)
            .chain(refs.imported_namespaces.iter().map(String::as_str))
            .chain(std::iter::once("")),
        &refs.identifiers,
        index,
        &mut targets,
    );
    add_static_targets(&refs.static_imports, index, &mut targets);
    add_alias_targets(refs.aliases, &refs.identifiers, index, &mut targets);
    add_qualified_reference_targets(&refs.qualified_chains, index, &mut targets);
    targets.into_iter().collect()
}

fn collect_csharp_refs(node: Node<'_>, source: &str, refs: &mut CSharpFileRefs) {
    let kind = node.kind();
    if is_comment_node_kind(kind) || matches!(kind, "character_literal") {
        return;
    }
    if is_string_literal_kind(kind) {
        if kind.contains("interpolated") {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if child.kind() == "interpolation" {
                    collect_csharp_refs(child, source, refs);
                }
            }
        }
        return;
    }

    match kind {
        "namespace_declaration" | "file_scoped_namespace_declaration" => {
            if let Some(name) = node
                .child_by_field_name(NAME_FIELD)
                .and_then(|n| n.utf8_text(source.as_bytes()).ok())
            {
                let cleaned = compact_qualified_name(name);
                if !cleaned.is_empty() {
                    refs.declared_namespaces.push(cleaned);
                }
            }
        }
        "using_directive" => {
            parse_csharp_using_directive(node, source, refs);
            return;
        }
        IDENTIFIER_KIND => {
            if let Ok(text) = node.utf8_text(source.as_bytes())
                && !text.is_empty()
            {
                refs.identifiers.insert(text.to_string());
            }
        }
        "qualified_name" | "member_access_expression" => {
            if let Ok(text) = node.utf8_text(source.as_bytes()) {
                let chain = compact_qualified_name(text);
                if chain.contains('.') {
                    refs.qualified_chains.insert(chain);
                }
            }
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_csharp_refs(child, source, refs);
    }
}

fn parse_csharp_using_directive(node: Node<'_>, source: &str, refs: &mut CSharpFileRefs) {
    let mut is_static = false;
    let mut has_equals = false;
    let mut named_items = Vec::new();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if !child.is_named() {
            match child.kind() {
                "static" => is_static = true,
                "=" => has_equals = true,
                _ => {}
            }
        } else if !is_comment_node_kind(child.kind())
            && let Ok(text) = child.utf8_text(source.as_bytes())
        {
            let cleaned = compact_qualified_name(text);
            if !cleaned.is_empty() {
                named_items.push(cleaned);
            }
        }
    }

    if has_equals && named_items.len() >= 2 {
        refs.aliases
            .push((named_items[0].clone(), named_items[1].clone()));
    } else if let Some(target) = named_items.into_iter().next() {
        if is_static {
            refs.static_imports.push(target);
        } else {
            refs.imported_namespaces.push(target);
        }
    }
}

fn compact_qualified_name(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_whitespace()).collect()
}

fn add_namespace_targets<'a>(
    namespaces: impl Iterator<Item = &'a str>,
    identifiers: &BTreeSet<String>,
    index: &CSharpTypeIndex,
    targets: &mut BTreeSet<String>,
) {
    let mut seen_namespaces = BTreeSet::new();
    for namespace in namespaces {
        if !seen_namespaces.insert(namespace) {
            continue;
        }
        let Some(types) = index.by_namespace.get(namespace) else {
            continue;
        };
        if identifiers.len() < types.len() {
            for ident in identifiers {
                if let Some(paths) = types.get(ident) {
                    targets.extend(paths.iter().cloned());
                }
            }
        } else {
            for (type_name, paths) in types {
                if identifiers.contains(type_name) {
                    targets.extend(paths.iter().cloned());
                }
            }
        }
    }
}

fn add_static_targets(
    static_imports: &[String],
    index: &CSharpTypeIndex,
    targets: &mut BTreeSet<String>,
) {
    for qualified in static_imports {
        if let Some(paths) = index.by_qualified_name.get(qualified) {
            targets.extend(paths.iter().cloned());
        }
    }
}

fn add_alias_targets(
    aliases: Vec<(String, String)>,
    identifiers: &BTreeSet<String>,
    index: &CSharpTypeIndex,
    targets: &mut BTreeSet<String>,
) {
    for (alias, qualified) in aliases {
        if !identifiers.contains(&alias) {
            continue;
        }
        if let Some(paths) = index.by_qualified_name.get(&qualified) {
            targets.extend(paths.iter().cloned());
        }
    }
}

fn add_qualified_reference_targets(
    chains: &BTreeSet<String>,
    index: &CSharpTypeIndex,
    targets: &mut BTreeSet<String>,
) {
    if index.by_qualified_name.is_empty() {
        return;
    }

    for chain in chains {
        if let Some(paths) = index.by_qualified_name.get(chain) {
            targets.extend(paths.iter().cloned());
        }
        let mut prefix = String::new();
        for (idx, part) in chain.split('.').enumerate() {
            if idx > 0 {
                prefix.push('.');
            }
            prefix.push_str(part);
            if idx >= 1
                && let Some(paths) = index.by_qualified_name.get(&prefix)
            {
                targets.extend(paths.iter().cloned());
            }
        }
    }
}
