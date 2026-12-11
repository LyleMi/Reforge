use std::collections::BTreeSet;

use tree_sitter::Node;

use crate::detectors::similarity::ParsedSourceFile;

use super::FileContext;
use super::resources::quoted_literals;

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
];

#[derive(Debug, Clone)]
pub(crate) struct VocabularySet {
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) name: String,
    pub(crate) tokens: BTreeSet<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct NamedConstant {
    pub(crate) path: String,
    pub(crate) line: usize,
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
    if COLLECTION_NODE_KINDS.contains(&kind) {
        let tokens = extract_collection_tokens(node, source, kind);
        if is_domain_vocabulary(&tokens) {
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
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_collections(child, source, path, out);
    }
}

fn extract_collection_tokens(node: Node<'_>, source: &str, kind: &str) -> BTreeSet<String> {
    let mut tokens = BTreeSet::new();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        let maybe_str = if matches!(kind, "dictionary" | "object") {
            pair_key_literal(child, source)
        } else {
            direct_string_literal(child, source)
        };
        if let Some(token) = maybe_str.and_then(normalize_vocab_token) {
            tokens.insert(token);
        }
    }
    tokens
}

fn pair_key_literal(node: Node<'_>, source: &str) -> Option<String> {
    if !matches!(node.kind(), "pair" | "property" | "dict_entry") {
        return None;
    }
    let key = node
        .child_by_field_name("key")
        .or_else(|| node.named_child(0))?;
    direct_string_literal(key, source)
}

fn direct_string_literal(node: Node<'_>, source: &str) -> Option<String> {
    let kind = node.kind();
    if !matches!(
        kind,
        "string" | "string_literal" | "interpreted_string_literal" | "raw_string_literal"
    ) {
        return None;
    }
    let text = node.utf8_text(source.as_bytes()).ok()?.trim();
    unquote_literal(text)
}

fn unquote_literal(raw: &str) -> Option<String> {
    let stripped = raw
        .trim_start_matches(['r', 'b', 'u', 'f', 'R', 'B', 'U', 'F'])
        .trim();
    if stripped.len() < 2 {
        return None;
    }
    let first = stripped.as_bytes()[0];
    let last = stripped.as_bytes()[stripped.len() - 1];
    if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
        let inner = &stripped[1..stripped.len() - 1];
        if inner.contains('"') || inner.contains('\'') {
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
    for _ in 0..4 {
        let parent = current?;
        if let Some(name_node) = parent
            .child_by_field_name("left")
            .or_else(|| parent.child_by_field_name("name"))
            .or_else(|| parent.child_by_field_name("pattern"))
        {
            let text = name_node.utf8_text(source.as_bytes()).ok()?.trim();
            let ident = text
                .split([':', '=', ' '])
                .next()
                .unwrap_or(text)
                .trim_start_matches("mut ");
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
                path: ctx.path.to_string(),
                line: index + 1,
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
    if !is_constant_name(name) {
        return None;
    }
    let rhs = strip_trailing_comment_outside_quotes(rhs_raw)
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

fn strip_trailing_comment_outside_quotes(text: &str) -> &str {
    let bytes = text.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if let Some(active) = quote {
            if byte == b'\\' {
                i += 2;
                continue;
            }
            if byte == active {
                quote = None;
            }
            i += 1;
            continue;
        }
        if byte == b'#' || (byte == b'/' && bytes.get(i + 1) == Some(&b'/')) {
            return &text[..i];
        }
        if matches!(byte, b'"' | b'\'') {
            quote = Some(byte);
        }
        i += 1;
    }
    text
}

fn is_constant_name(name: &str) -> bool {
    name.len() >= 4
        && name.len() <= 56
        && name.contains('_')
        && name
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_')
        && name.chars().any(|ch| ch.is_ascii_uppercase())
}
