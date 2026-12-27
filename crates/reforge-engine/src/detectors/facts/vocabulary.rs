use std::collections::BTreeSet;

use tree_sitter::Node;

use crate::detectors::similarity::ParsedSourceFile;

use super::context::{FileContext, quoted_literals};

const GENERIC_TOKENS: &[&str] = &[
    "get",
    "post",
    "put",
    "patch",
    "delete",
    "head",
    "options",
    "true",
    "false",
    "null",
    "none",
    "utf-8",
    "utf8",
    "ascii",
    "json",
    "yaml",
    "yml",
    "toml",
    "xml",
    "html",
    "text",
    "csv",
    "id",
    "name",
    "type",
    "kind",
    "key",
    "value",
    "values",
    "data",
    "item",
    "items",
    "list",
    "error",
    "errors",
    "message",
    "msg",
    "detail",
    "details",
    "code",
    "status",
    "ok",
    "path",
    "line",
    "lines",
    "file",
    "files",
    "dir",
    "root",
    "url",
    "uri",
    "host",
    "port",
    "http",
    "https",
    "src",
    "dst",
    "out",
    "in",
    "all",
    "any",
    "default",
    "auto",
    "off",
    "on",
    "yes",
    "no",
    "min",
    "max",
    "count",
    "total",
    "size",
    "len",
    "length",
    "start",
    "end",
    "index",
    "created_at",
    "updated_at",
    "timestamp",
    "version",
    "format",
    "output",
    "input",
    "mode",
    "description",
    "title",
    "label",
    "summary",
    "notes",
    "reason",
    "source",
    "target",
];

const COLLECTION_NODE_KINDS: &[&str] = &[
    "set",
    "list",
    "tuple",
    "array",
    "array_expression",
    "dictionary",
    "object",
    // Go, Java, C#, Kotlin, PHP, Ruby AST collection nodes:
    "literal_value",
    "array_initializer",
    "initializer_expression",
    "collection_expression",
    "collection_literal",
    "array_creation_expression",
    "hash",
    "string_array",
];

const COLLECTION_FACTORY_CALLS: &[&str] = &[
    "setOf",
    "mutableSetOf",
    "hashSetOf",
    "linkedSetOf",
    "listOf",
    "mutableListOf",
    "arrayOf",
    "Set.of",
    "List.of",
    "Arrays.asList",
    "ImmutableSet.of",
    "ImmutableList.of",
];

#[derive(Debug, Clone)]
pub(crate) struct VocabularySet {
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) name: String,
    pub(crate) tokens: BTreeSet<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct DeclLocation {
    pub(crate) path: String,
    pub(crate) line: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct NamedConstant {
    pub(crate) location: DeclLocation,
    pub(crate) name: String,
    pub(crate) value: String,
}

pub(crate) fn extract_parsed_vocabularies(
    rel_path: &str,
    parsed: &ParsedSourceFile,
    out: &mut Vec<VocabularySet>,
) {
    let source = parsed.file.source.as_ref();
    let root = parsed.tree.root_node();
    walk_collections(root, source, rel_path, out);
}

fn walk_collections(node: Node<'_>, source: &str, path: &str, out: &mut Vec<VocabularySet>) {
    let kind = node.kind();
    let tokens = if COLLECTION_NODE_KINDS.contains(&kind) {
        Some(extract_collection_tokens(node, source, kind))
    } else if let Some(args_node) = collection_factory_args_node(node, source) {
        Some(extract_collection_tokens(args_node, source, args_node.kind()))
    } else {
        None
    };

    if let Some(tokens) = tokens
        && is_domain_vocabulary(&tokens)
    {
        let name = enclosing_binding_name(node, source)
            .unwrap_or_else(|| format!("literal_set@L{}", node.start_position().row + 1));
        out.push(VocabularySet {
            path: path.to_string(),
            line: node.start_position().row + 1,
            name,
            tokens,
        });
        return;
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_collections(child, source, path, out);
    }
}

fn collection_factory_args_node<'tree>(node: Node<'tree>, source: &str) -> Option<Node<'tree>> {
    match node.kind() {
        "call_expression" => {
            let mut cursor = node.walk();
            let mut children = node.named_children(&mut cursor);
            let callee = children.next()?;
            let callee_text = callee.utf8_text(source.as_bytes()).ok()?.trim();
            if !COLLECTION_FACTORY_CALLS.contains(&callee_text) {
                return None;
            }
            let mut arg_cursor = node.walk();
            node.named_children(&mut arg_cursor).find(|child| {
                matches!(
                    child.kind(),
                    "call_suffix" | "value_arguments" | "argument_list" | "arguments"
                )
            })
        }
        "method_invocation" => {
            let full_text = node.utf8_text(source.as_bytes()).ok()?.trim();
            let callee_prefix = full_text.split('(').next()?.trim();
            if !COLLECTION_FACTORY_CALLS.contains(&callee_prefix) {
                return None;
            }
            node.child_by_field_name("arguments")
        }
        _ => None,
    }
}

fn extract_collection_tokens(node: Node<'_>, source: &str, kind: &str) -> BTreeSet<String> {
    let container = if kind == "call_suffix" {
        let mut cursor = node.walk();
        let found = node
            .named_children(&mut cursor)
            .find(|child| child.kind() == "value_arguments");
        found.unwrap_or(node)
    } else {
        node
    };
    let mut tokens = BTreeSet::new();
    let mut cursor = container.walk();
    for child in container.children(&mut cursor) {
        let maybe_str = if matches!(kind, "dictionary" | "object" | "hash") {
            pair_key_literal(child, source)
        } else {
            extract_element_string_literal(child, source)
        };
        if let Some(token) = maybe_str.and_then(normalize_vocab_token) {
            tokens.insert(token);
        }
    }
    tokens
}

fn extract_element_string_literal(node: Node<'_>, source: &str) -> Option<String> {
    if let Some(lit) = direct_string_literal(node, source) {
        return Some(lit);
    }
    match node.kind() {
        // Go slice/map literal elements (`[]string{"a"}`, `map[string]int{"a": 1}`),
        // PHP array elements (`["a", "b"]`, `["a" => 1]`),
        // C# collection expression elements, Kotlin `value_argument` wrappers:
        "literal_element"
        | "keyed_element"
        | "array_element_initializer"
        | "expression_element"
        | "value_argument"
        | "argument" => {
            let inner = node
                .child_by_field_name("key")
                .or_else(|| node.named_child(0))?;
            extract_element_string_literal(inner, source)
        }
        _ => None,
    }
}

fn pair_key_literal(node: Node<'_>, source: &str) -> Option<String> {
    if !matches!(node.kind(), "pair" | "property" | "dict_entry" | "keyed_element") {
        return None;
    }
    let key = node
        .child_by_field_name("key")
        .or_else(|| node.named_child(0))?;
    extract_element_string_literal(key, source)
}

fn direct_string_literal(node: Node<'_>, source: &str) -> Option<String> {
    let kind = node.kind();
    if kind == "bare_string" {
        let text = node.utf8_text(source.as_bytes()).ok()?.trim();
        return (!text.is_empty()).then(|| text.to_string());
    }
    if !matches!(
        kind,
        "string"
            | "string_literal"
            | "interpreted_string_literal"
            | "raw_string_literal"
            | "verbatim_string_literal"
            | "encapsed_string"
    ) {
        return None;
    }
    let text = node.utf8_text(source.as_bytes()).ok()?.trim();
    unquote_literal(text)
}

fn unquote_literal(raw: &str) -> Option<String> {
    let stripped = raw
        .trim_start_matches(['@', '$', 'r', 'b', 'u', 'f', 'R', 'B', 'U', 'F'])
        .trim();
    if stripped.len() < 2 {
        return None;
    }
    let first = stripped.as_bytes()[0];
    let last = stripped.as_bytes()[stripped.len() - 1];
    if (first == b'"' && last == b'"')
        || (first == b'\'' && last == b'\'')
        || (first == b'`' && last == b'`')
    {
        let inner = &stripped[1..stripped.len() - 1];
        if inner.contains('"') || inner.contains('\'') || inner.contains('`') {
            return None;
        }
        return Some(inner.to_string());
    }
    None
}

fn normalize_vocab_token(raw: String) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() < 3 || trimmed.len() > 40 {
        return None;
    }
    if trimmed.contains([' ', '\t', '\n', '\r', '/', '\\', ':', '*', '?', '{', '}']) {
        return None;
    }
    if trimmed.starts_with("--") || trimmed.starts_with('.') {
        return None;
    }
    let valid_chars = trimmed
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'));
    if !valid_chars || !trimmed.chars().any(|ch| ch.is_ascii_alphabetic()) {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

fn is_domain_vocabulary(tokens: &BTreeSet<String>) -> bool {
    if tokens.len() < 3 || tokens.len() > 40 {
        return false;
    }
    let non_generic = tokens
        .iter()
        .filter(|token| !GENERIC_TOKENS.contains(&token.as_str()))
        .count();
    non_generic >= 3 && non_generic * 5 >= tokens.len() * 3
}

fn enclosing_binding_name(node: Node<'_>, source: &str) -> Option<String> {
    let mut current = node.parent();
    for _ in 0..6 {
        let parent = current?;
        let name_node = parent
            .child_by_field_name("left")
            .or_else(|| parent.child_by_field_name("name"))
            .or_else(|| parent.child_by_field_name("pattern"))
            .or_else(|| {
                (parent.kind() == "property_declaration")
                    .then(|| crate::lang::child_by_kind(parent, "variable_declaration"))
                    .flatten()
                    .and_then(|decl| crate::lang::child_by_kind(decl, "simple_identifier"))
            });
        if let Some(name_node) = name_node {
            let text = name_node.utf8_text(source.as_bytes()).ok()?.trim();
            let ident = text
                .split([':', '=', ' '])
                .next()
                .unwrap_or(text)
                .trim_start_matches("mut ")
                .trim_start_matches('$');
            if !ident.is_empty()
                && ident.len() <= 64
                && ident
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '.')
            {
                return Some(ident.to_string());
            }
        }
        current = parent.parent();
    }
    None
}

pub(crate) fn extract_text_vocabularies(ctx: &FileContext<'_>, out: &mut Vec<VocabularySet>) {
    for (index, line) in ctx.lines.iter().enumerate() {
        let trimmed = line.trim();
        if !trimmed.contains(['[', '{', '(']) {
            continue;
        }
        let tokens = quoted_literals(trimmed)
            .into_iter()
            .filter_map(normalize_vocab_token)
            .collect::<BTreeSet<_>>();
        if is_domain_vocabulary(&tokens) {
            let name = line_binding_name(trimmed, index + 1);
            out.push(VocabularySet {
                path: ctx.path.to_string(),
                line: index + 1,
                name,
                tokens,
            });
        }
    }
}

fn line_binding_name(trimmed: &str, line_no: usize) -> String {
    trimmed
        .split('=')
        .next()
        .map(str::trim)
        .filter(|head| {
            !head.is_empty()
                && head.len() <= 48
                && head
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        })
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("literal_set@L{line_no}"))
}

pub(crate) fn extract_file_constants(ctx: &FileContext<'_>, out: &mut Vec<NamedConstant>) {
    for (index, line) in ctx.lines.iter().enumerate() {
        if line.starts_with([' ', '\t']) {
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(['#', '/', '*']) {
            continue;
        }
        if let Some((name, value)) = parse_top_level_constant(trimmed) {
            out.push(NamedConstant {
                location: DeclLocation {
                    path: ctx.path.to_string(),
                    line: index + 1,
                },
                name,
                value,
            });
        }
    }
}

fn parse_top_level_constant(trimmed: &str) -> Option<(String, String)> {
    let body = trimmed
        .strip_prefix("export ")
        .or_else(|| trimmed.strip_prefix("pub "))
        .unwrap_or(trimmed);
    let body = body
        .strip_prefix("const ")
        .or_else(|| body.strip_prefix("let "))
        .unwrap_or(body);
    let (lhs, rhs_raw) = body.split_once('=')?;
    let name = lhs.split(':').next()?.trim();
    if !super::is_upper_snake_ident(name, 4, 56, true) {
        return None;
    }
    let rhs = super::strip_trailing_comment_outside_quotes(rhs_raw)
        .trim()
        .trim_end_matches(';');
    if rhs.is_empty() || rhs.len() > 64 {
        return None;
    }
    let is_scalar = rhs.starts_with(['"', '\''])
        || rhs
            .chars()
            .all(|ch| ch.is_ascii_digit() || matches!(ch, '.' | '_' | '-'));
    if !is_scalar {
        return None;
    }
    Some((name.to_string(), rhs.to_string()))
}

pub(crate) fn cluster_vocabularies(vocabularies: &[VocabularySet]) -> Vec<Vec<&VocabularySet>> {
    let mut ordered = vocabularies.iter().collect::<Vec<_>>();
    ordered.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then(left.line.cmp(&right.line))
            .then(left.name.cmp(&right.name))
    });
    let mut used = vec![false; ordered.len()];
    let mut clusters = Vec::new();
    for i in 0..ordered.len() {
        if used[i] {
            continue;
        }
        let seed = ordered[i];
        let mut members = vec![seed];
        let mut member_indices = vec![i];
        for j in (i + 1)..ordered.len() {
            let candidate = ordered[j];
            if !used[j]
                && candidate.path != seed.path
                && vocab_sets_overlap(&seed.tokens, &candidate.tokens)
            {
                member_indices.push(j);
                members.push(candidate);
            }
        }
        if members.len() >= 2 {
            for idx in member_indices {
                used[idx] = true;
            }
            clusters.push(members);
        }
    }
    clusters
}

fn vocab_sets_overlap(left: &BTreeSet<String>, right: &BTreeSet<String>) -> bool {
    let shared = left.intersection(right).count();
    let union = left.union(right).count();
    shared >= 3 && union > 0 && shared * 2 >= union
}

pub(crate) fn common_vocab_tokens(cluster: &[&VocabularySet]) -> Vec<String> {
    let Some((first, rest)) = cluster.split_first() else {
        return Vec::new();
    };
    let mut intersection = first.tokens.clone();
    for item in rest {
        intersection.retain(|token| item.tokens.contains(token));
    }
    intersection.into_iter().collect()
}
