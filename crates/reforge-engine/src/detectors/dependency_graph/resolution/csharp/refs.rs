use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Node;

use crate::index::ParsedSourceFile;
use crate::lang::{
    CSHARP_NAMESPACE_KINDS, IDENTIFIER_KIND, LanguageFamily, LanguageSpec, NAME_FIELD,
    csharp_switch_section_case_nodes, is_comment_node_kind, is_string_literal_kind,
    node_trimmed_text,
};

use super::{
    CSharpAlias, CSharpTypeIndex, UsingKind, is_qualified, is_type_name_kind, join_fqn,
    parse_using, push_namespace, strip_global,
};

#[derive(Default)]
pub(super) struct CSharpFileRefs {
    declared_namespaces: Vec<String>,
    imported_namespaces: Vec<String>,
    static_imports: Vec<String>,
    aliases: BTreeMap<String, CSharpAlias>,
    own_types: BTreeSet<String>,
    pub(super) identifiers: BTreeSet<String>,
    bare_identifiers: BTreeSet<String>,
    pub(super) qualified_chains: BTreeSet<String>,
}

impl CSharpFileRefs {
    fn record_ref(&mut self, text: String) {
        if is_qualified(&text) {
            self.qualified_chains.insert(text);
        } else if !text.is_empty() {
            self.identifiers.insert(text);
        }
    }
}

pub(super) fn resolve_csharp_dependencies(
    parsed: &ParsedSourceFile,
    index: &CSharpTypeIndex,
) -> Vec<String> {
    let mut refs = CSharpFileRefs::default();
    let collect_bare = !index.global_static_imports.is_empty();
    collect_refs(
        parsed.tree.root_node(),
        LanguageFamily::CSharp.spec(),
        parsed.file.source.as_ref(),
        collect_bare,
        &mut Vec::new(),
        &mut refs,
    );

    expand_aliases(&mut refs, &index.global_aliases);

    let mut enclosing = Vec::new();
    for ns in &refs.declared_namespaces {
        let mut cur = ns.as_str();
        while !cur.is_empty() {
            enclosing.push(cur);
            cur = cur.rsplit_once('.').map_or("", |(parent, _)| parent);
        }
    }
    let mut visible = Vec::new();
    let mut seen = BTreeSet::new();
    for ns in enclosing
        .iter()
        .copied()
        .chain(refs.imported_namespaces.iter().map(String::as_str))
        .chain(index.global_namespaces.iter().map(String::as_str))
        .chain(std::iter::once(""))
    {
        let norm = strip_global(ns).1;
        if seen.insert(norm) {
            visible.push(norm);
        }
    }
    enclosing.push("");

    let mut targets = BTreeSet::new();
    for &ns in &visible {
        for ident in &refs.identifiers {
            if !refs.own_types.contains(ident) {
                extend_fqn(&index.by_fqn, &join_fqn(ns, ident), &mut targets);
            }
        }
    }
    add_static_targets(&refs.static_imports, &enclosing, index, None, &mut targets);
    if collect_bare {
        add_static_targets(
            &index.global_static_imports,
            &[""],
            index,
            Some(&refs.bare_identifiers),
            &mut targets,
        );
    }
    add_qualified_targets(&refs.qualified_chains, &visible, index, &mut targets);
    targets.into_iter().collect()
}

fn expand_aliases(refs: &mut CSharpFileRefs, global_aliases: &BTreeMap<String, CSharpAlias>) {
    let lookup = |name: &str| refs.aliases.get(name).or_else(|| global_aliases.get(name));
    let mut extra = Vec::new();
    let mut applied = BTreeSet::new();
    let mut push_alias = |name: &str, expanded: String, alias: &CSharpAlias| {
        extra.push(expanded);
        if applied.insert(name.to_string()) {
            extra.extend(alias.extra_refs.iter().cloned());
        }
    };
    for ident in &refs.identifiers {
        if let Some(alias) = lookup(ident) {
            push_alias(ident, alias.target.clone(), alias);
        }
    }
    for chain in &refs.qualified_chains {
        if let Some((head, rest)) = chain.split_once('.')
            && let Some(alias) = lookup(head)
        {
            push_alias(head, format!("{}.{rest}", alias.target), alias);
        }
    }
    for item in extra {
        refs.record_ref(item);
    }
}

fn collect_refs(
    node: Node<'_>,
    spec: &'static LanguageSpec,
    source: &str,
    collect_bare: bool,
    ns_stack: &mut Vec<String>,
    refs: &mut CSharpFileRefs,
) {
    let kind = node.kind();
    if is_comment_node_kind(kind) || kind == "character_literal" {
        return;
    }
    if is_string_literal_kind(kind) {
        if kind.contains("interpolated") {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if child.kind() == "interpolation" {
                    collect_refs(child, spec, source, collect_bare, ns_stack, refs);
                }
            }
        }
        return;
    }

    let mut pop_ns = false;
    match kind {
        k if CSHARP_NAMESPACE_KINDS.contains(&k) => {
            if push_namespace(node, source, ns_stack) {
                refs.declared_namespaces.push(ns_stack.join("."));
                pop_ns = kind == "namespace_declaration";
            }
        }
        "using_directive" => {
            if let Some((_, using)) = parse_using(node, source) {
                match using {
                    UsingKind::Namespace(ns) => refs.imported_namespaces.push(ns),
                    UsingKind::Static(target) => refs.static_imports.push(target),
                    UsingKind::Alias(name, alias) => {
                        refs.aliases.insert(name, alias);
                    }
                }
            }
            return;
        }
        "type_argument_list" => {
            collect_type_arguments(node, source, refs);
            return;
        }
        _ => collect_node_refs(node, spec, source, collect_bare, refs),
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_refs(child, spec, source, collect_bare, ns_stack, refs);
    }
    if pop_ns {
        ns_stack.pop();
    }
}

fn collect_node_refs(
    node: Node<'_>,
    spec: &'static LanguageSpec,
    source: &str,
    collect_bare: bool,
    refs: &mut CSharpFileRefs,
) {
    match node.kind() {
        "base_list" | "explicit_interface_specifier" | "type_pattern" | "constant_pattern" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if node.kind() != "constant_pattern" || is_type_name_kind(child.kind()) {
                    collect_type_node(child, source, false, refs);
                }
            }
        }
        "as_expression" | "is_expression" => {
            if let Some(right) = node.child_by_field_name("right") {
                collect_type_node(right, source, false, refs);
            }
        }
        "switch_section" => {
            for child in csharp_switch_section_case_nodes(node) {
                if is_type_name_kind(child.kind()) {
                    collect_type_node(child, source, false, refs);
                }
            }
        }
        "attribute" => {
            if let Some(name) = node.child_by_field_name(NAME_FIELD) {
                collect_attribute_name(name, source, refs);
            }
        }
        "member_access_expression" => {
            let nested = node.parent().is_some_and(|p| {
                p.kind() == "member_access_expression"
                    && p.child_by_field_name("expression")
                        .is_some_and(|e| e.id() == node.id())
            });
            if !nested
                && let Some(chain) = extract_qualified_chain(node, source)
                && is_qualified(&chain)
            {
                refs.qualified_chains.insert(chain);
            }
            if let Some(expr) = node.child_by_field_name("expression")
                && matches!(
                    expr.kind(),
                    IDENTIFIER_KIND | "generic_name" | "alias_qualified_name"
                )
            {
                collect_type_node(expr, source, false, refs);
            }
        }
        IDENTIFIER_KIND if collect_bare => {
            let is_name_slot = node.parent().is_some_and(|p| {
                p.child_by_field_name(NAME_FIELD)
                    .is_some_and(|n| n.id() == node.id())
                    && (p.kind().ends_with("_declaration")
                        || matches!(
                            p.kind(),
                            "member_access_expression"
                                | "qualified_name"
                                | "alias_qualified_name"
                                | "variable_declarator"
                                | "parameter"
                        ))
            });
            if !is_name_slot && let Some(text) = node_trimmed_text(node, source) {
                refs.bare_identifiers.insert(text.to_string());
            }
        }
        _ => {
            if let Some(type_name) = spec.extract_type_name(node, source) {
                refs.own_types.insert(type_name);
            }
        }
    }

    for field in ["type", "returns"] {
        if let Some(child) = node.child_by_field_name(field) {
            collect_type_node(child, source, false, refs);
        }
    }
}

fn collect_attribute_name(node: Node<'_>, source: &str, refs: &mut CSharpFileRefs) {
    collect_type_node(node, source, false, refs);
    if let Some(name) = extract_qualified_chain(node, source)
        && !name.is_empty()
        && !name.ends_with("Attribute")
    {
        refs.record_ref(format!("{name}Attribute"));
    }
}

pub(super) fn collect_type_node(
    node: Node<'_>,
    source: &str,
    with_args: bool,
    refs: &mut CSharpFileRefs,
) {
    match node.kind() {
        IDENTIFIER_KIND => {
            if let Some(text) = node_trimmed_text(node, source) {
                refs.identifiers.insert(text.to_string());
            }
        }
        "generic_name" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if child.kind() == IDENTIFIER_KIND {
                    collect_type_node(child, source, with_args, refs);
                } else if with_args && child.kind() == "type_argument_list" {
                    collect_type_arguments(child, source, refs);
                }
            }
        }
        "qualified_name" | "alias_qualified_name" => {
            if let Some(chain) = extract_qualified_chain(node, source)
                && (is_qualified(&chain) || node.kind() == "alias_qualified_name")
            {
                refs.record_ref(chain);
            }
            if with_args {
                collect_qualified_type_args(node, source, refs);
            }
        }
        "nullable_type"
        | "array_type"
        | "pointer_type"
        | "ref_type"
        | "scoped_type"
        | "tuple_element"
        | "function_pointer_parameter"
        | "primary_constructor_base_type" => {
            if let Some(inner) = node.child_by_field_name("type") {
                collect_type_node(inner, source, with_args, refs);
            }
        }
        "tuple_type" | "function_pointer_type" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                collect_type_node(child, source, with_args, refs);
            }
        }
        _ => {}
    }
}

fn collect_qualified_type_args(node: Node<'_>, source: &str, refs: &mut CSharpFileRefs) {
    if node.kind() == "type_argument_list" {
        collect_type_arguments(node, source, refs);
    } else if matches!(
        node.kind(),
        "qualified_name" | "alias_qualified_name" | "generic_name"
    ) {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            collect_qualified_type_args(child, source, refs);
        }
    }
}

fn collect_type_arguments(list: Node<'_>, source: &str, refs: &mut CSharpFileRefs) {
    let mut cursor = list.walk();
    for arg in list.named_children(&mut cursor) {
        collect_type_node(arg, source, true, refs);
    }
}

pub(super) fn extract_qualified_chain(node: Node<'_>, source: &str) -> Option<String> {
    match node.kind() {
        IDENTIFIER_KIND => node_trimmed_text(node, source).map(str::to_string),
        "generic_name" => {
            let mut cursor = node.walk();
            let ident = node
                .named_children(&mut cursor)
                .find(|c| c.kind() == IDENTIFIER_KIND)?;
            node_trimmed_text(ident, source).map(str::to_string)
        }
        "alias_qualified_name" => {
            let alias = node_trimmed_text(node.child_by_field_name("alias")?, source)?;
            let right = extract_qualified_chain(node.child_by_field_name(NAME_FIELD)?, source)?;
            let sep = if alias == "global" { "::" } else { "." };
            Some(format!("{alias}{sep}{right}"))
        }
        "qualified_name" | "member_access_expression" => {
            let left_node = node
                .child_by_field_name("qualifier")
                .or_else(|| node.child_by_field_name("expression"))?;
            let left = extract_qualified_chain(left_node, source)?;
            let right = extract_qualified_chain(node.child_by_field_name(NAME_FIELD)?, source)?;
            Some(format!("{left}.{right}"))
        }
        _ => None,
    }
}

fn add_static_targets<'a>(
    imports: impl IntoIterator<Item = &'a String>,
    enclosing: &[&str],
    index: &CSharpTypeIndex,
    bare_refs: Option<&BTreeSet<String>>,
    targets: &mut BTreeSet<String>,
) {
    let matches_member = |fqn: &str| {
        bare_refs.is_none_or(|ids| {
            index
                .static_members
                .get(fqn)
                .is_some_and(|members| members.iter().any(|m| ids.contains(m)))
        })
    };
    for raw in imports {
        let (global_only, qualified) = strip_global(raw);
        let namespaces: &[&str] = if global_only { &[""] } else { enclosing };
        for &ns in namespaces {
            let candidate = join_fqn(ns, qualified);
            if matches_member(&candidate) {
                extend_fqn(&index.by_fqn, &candidate, targets);
            }
        }
    }
}

fn add_qualified_targets(
    chains: &BTreeSet<String>,
    visible: &[&str],
    index: &CSharpTypeIndex,
    targets: &mut BTreeSet<String>,
) {
    if index.by_fqn.is_empty() {
        return;
    }
    for chain in chains {
        let (global_only, body) = strip_global(chain);
        let mut prefix = String::new();
        for (idx, part) in body.split('.').enumerate() {
            if idx > 0 {
                prefix.push('.');
            }
            prefix.push_str(part);
            if idx == 0 {
                if global_only {
                    extend_fqn(&index.by_fqn, &prefix, targets);
                }
                continue;
            }
            extend_fqn(&index.by_fqn, &prefix, targets);
            if !global_only {
                for &ns in visible.iter().filter(|ns| !ns.is_empty()) {
                    extend_fqn(&index.by_fqn, &join_fqn(ns, &prefix), targets);
                }
            }
        }
    }
}

fn extend_fqn(by_fqn: &BTreeMap<String, Vec<String>>, fqn: &str, targets: &mut BTreeSet<String>) {
    if let Some(paths) = by_fqn.get(fqn) {
        targets.extend(paths.iter().cloned());
    }
}
