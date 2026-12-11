use std::collections::BTreeMap;
use std::path::Path;

use tree_sitter::Node;

use crate::detectors::similarity::ParsedSourceFile;
use crate::lang::{
    FUNCTION_DECLARATION, FUNCTION_DEFINITION, FUNCTION_ITEM, LanguageFamily, METHOD_DECLARATION,
    METHOD_DEFINITION, adapter_for_path,
};
use crate::scan::is_test_source;
use crate::scan::paths::relative_path;

use super::FileContext;

mod js_catch;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum GamingKind {
    LineGolf,
    UnreasonedWaiver,
    SilentSwallow,
    TrivialWrapper,
}

impl GamingKind {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::LineGolf => "line_golf",
            Self::UnreasonedWaiver => "unreasoned_waiver",
            Self::SilentSwallow => "silent_swallow",
            Self::TrivialWrapper => "trivial_wrapper",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct GamingFinding {
    pub(crate) kind: GamingKind,
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) symbol: Option<String>,
    pub(crate) message: String,
}

pub(crate) fn extract_file_gaming(ctx: &FileContext<'_>, out: &mut Vec<GamingFinding>) {
    let family = adapter_for_path(&ctx.source.path).map(|adapter| adapter.family);
    let mut in_multiline_str = false;

    for (index, raw_line) in ctx.lines.iter().enumerate() {
        let trimmed = raw_line.trim();
        if toggles_triple_quote(trimmed) {
            in_multiline_str = !in_multiline_str;
            continue;
        }
        if in_multiline_str || trimmed.is_empty() || has_triple_quote(trimmed) {
            continue;
        }
        scan_gaming_line(ctx, family, index, trimmed, out);
    }
}

fn toggles_triple_quote(trimmed: &str) -> bool {
    (trimmed.matches("\"\"\"").count() + trimmed.matches("'''").count()) % 2 == 1
}

fn has_triple_quote(trimmed: &str) -> bool {
    trimmed.contains("\"\"\"") || trimmed.contains("'''")
}

fn scan_gaming_line(
    ctx: &FileContext<'_>,
    family: Option<LanguageFamily>,
    index: usize,
    trimmed: &str,
    out: &mut Vec<GamingFinding>,
) {
    let line_no = index + 1;
    if let Some(reason) = detect_unreasoned_waiver(trimmed) {
        push_gaming(out, GamingKind::UnreasonedWaiver, ctx.path, line_no, reason);
    }
    match family {
        Some(LanguageFamily::Python) => {
            if let Some(msg) = detect_python_line_golf(trimmed) {
                push_gaming(out, GamingKind::LineGolf, ctx.path, line_no, msg);
            }
            if let Some(msg) = detect_python_silent_swallow(&ctx.lines, index) {
                push_gaming(out, GamingKind::SilentSwallow, ctx.path, line_no, msg);
            }
        }
        Some(LanguageFamily::JavaScriptTypeScript)
            if js_catch::detect_js_empty_catch(&ctx.lines, index) =>
        {
            push_gaming(
                out,
                GamingKind::SilentSwallow,
                ctx.path,
                line_no,
                "empty catch block silently swallows errors without handling or comment"
                    .to_string(),
            );
        }
        _ => {}
    }
}

fn push_gaming(
    out: &mut Vec<GamingFinding>,
    kind: GamingKind,
    path: &str,
    line: usize,
    message: String,
) {
    out.push(GamingFinding {
        kind,
        path: path.to_string(),
        line,
        symbol: None,
        message,
    });
}

fn detect_unreasoned_waiver(trimmed: &str) -> Option<String> {
    if trimmed.starts_with(['"', '\'']) {
        return None;
    }
    for (marker, label) in [
        (
            "# noqa",
            "bare `# noqa` suppression lacks a rule code or reason",
        ),
        (
            "# type: ignore",
            "bare `# type: ignore` lacks an error code or justification",
        ),
        (
            "// eslint-disable-next-line",
            "bare `eslint-disable-next-line` lacks a rule name",
        ),
        (
            "// @ts-ignore",
            "`@ts-ignore` lacks an explanation; prefer `@ts-expect-error` with reason",
        ),
        (
            "// @ts-nocheck",
            "`@ts-nocheck` disables type checking for the whole file without reason",
        ),
    ] {
        if let Some(pos) = trimmed.find(marker) {
            if !comment_marker_is_outside_string(trimmed, pos) {
                continue;
            }
            let after = trimmed[pos + marker.len()..].trim();
            if after.is_empty() || after == ":" {
                return Some(label.to_string());
            }
        }
    }
    None
}

fn comment_marker_is_outside_string(line: &str, marker_pos: usize) -> bool {
    let mut quote: Option<u8> = None;
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < marker_pos && i < bytes.len() {
        let byte = bytes[i];
        match quote {
            Some(_) if byte == b'\\' => i += 1,
            Some(q) if byte == q => quote = None,
            None if byte == b'"' || byte == b'\'' || byte == b'`' => quote = Some(byte),
            _ => {}
        }
        i += 1;
    }
    quote.is_none()
}

fn detect_python_line_golf(trimmed: &str) -> Option<String> {
    if trimmed.starts_with('#') {
        return None;
    }
    let unquoted = strip_strings_and_hash_comment(trimmed);
    if (unquoted.starts_with("def ") || unquoted.starts_with("async def "))
        && let Some((_, after_params)) = unquoted.rsplit_once(')')
        && let Some((_, body)) = after_params.split_once(':')
    {
        let body = body.trim();
        if !body.is_empty()
            && !matches!(body, "..." | "pass")
            && (body.contains(';') || body.len() > 48)
        {
            return Some(
                "single-line Python function packs executable logic on the declaration line"
                    .to_string(),
            );
        }
    }
    let statements = unquoted
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .count();
    if statements >= 2 {
        return Some(format!(
            "line packs {statements} semicolon-separated Python statements onto one line"
        ));
    }
    None
}

fn strip_strings_and_hash_comment(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in line.chars() {
        match (escaped, quote, ch) {
            (true, _, _) => escaped = false,
            (false, Some(_), '\\') => escaped = true,
            (false, Some(q), c) if q == c => quote = None,
            (false, None, '#') => break,
            (false, None, c @ ('"' | '\'')) => quote = Some(c),
            (false, Some(_), _) => {}
            (false, None, c) => out.push(c),
        }
    }
    out
}

fn detect_python_silent_swallow(lines: &[&str], index: usize) -> Option<String> {
    if !is_broad_python_except(lines[index].trim()) {
        return None;
    }
    let body = collect_indented_body(lines, index)?;
    if body.len() == 1 && matches!(body[0], "pass" | "..." | "return None" | "return True") {
        return Some(format!(
            "broad exception handler silently swallows errors with `{}`",
            body[0]
        ));
    }
    None
}

fn is_broad_python_except(trimmed: &str) -> bool {
    trimmed == "except:"
        || trimmed == "except Exception:"
        || trimmed.starts_with("except Exception as ")
}

fn collect_indented_body<'a>(lines: &[&'a str], header_index: usize) -> Option<Vec<&'a str>> {
    let base_indent = count_leading_indent(lines[header_index]);
    let mut statements = Vec::new();
    for line in &lines[header_index + 1..] {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if count_leading_indent(line) <= base_indent {
            break;
        }
        if trimmed.starts_with('#') {
            return None;
        }
        statements.push(trimmed);
    }
    Some(statements)
}

fn count_leading_indent(line: &str) -> usize {
    line.bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count()
}

pub(crate) fn extract_trivial_wrappers(
    root: &Path,
    parsed_sources: &[ParsedSourceFile],
    identifier_counts: &BTreeMap<String, usize>,
    out: &mut Vec<GamingFinding>,
) {
    for parsed in parsed_sources {
        if is_test_source(&parsed.file.path) {
            continue;
        }
        let rel = relative_path(root, &parsed.file.display_path);
        walk_wrappers(
            parsed.tree.root_node(),
            parsed.file.source.as_ref(),
            &rel,
            identifier_counts,
            out,
        );
    }
}

fn walk_wrappers(
    node: Node<'_>,
    source: &str,
    path: &str,
    identifier_counts: &BTreeMap<String, usize>,
    out: &mut Vec<GamingFinding>,
) {
    let kind = node.kind();
    if matches!(
        kind,
        FUNCTION_DEFINITION
            | FUNCTION_DECLARATION
            | FUNCTION_ITEM
            | METHOD_DECLARATION
            | METHOD_DEFINITION
    ) {
        if let Some(finding) = inspect_trivial_wrapper(node, source, path, identifier_counts) {
            out.push(finding);
        }
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_wrappers(child, source, path, identifier_counts, out);
    }
}

fn inspect_trivial_wrapper(
    node: Node<'_>,
    source: &str,
    path: &str,
    identifier_counts: &BTreeMap<String, usize>,
) -> Option<GamingFinding> {
    let start_row = node.start_position().row;
    if node.end_position().row.saturating_sub(start_row) + 1 > 3 {
        return None;
    }
    let name = private_single_caller_name(node, source, identifier_counts)?;
    let stmt = single_forwarding_call_stmt(node, source)?;
    let params = extract_param_names(node, source);
    if !forwards_exact_params(stmt, &params) {
        return None;
    }
    Some(GamingFinding {
        kind: GamingKind::TrivialWrapper,
        path: path.to_string(),
        line: start_row + 1,
        symbol: Some(name.clone()),
        message: format!(
            "private single-caller wrapper `{name}` only forwards its parameters directly to `{stmt}`"
        ),
    })
}

fn private_single_caller_name(
    node: Node<'_>,
    source: &str,
    identifier_counts: &BTreeMap<String, usize>,
) -> Option<String> {
    if node
        .parent()
        .is_some_and(|parent| parent.kind() == "decorated_definition")
        || is_inside_rust_trait_impl(node, source)
    {
        return None;
    }
    let trimmed = node.utf8_text(source.as_bytes()).ok()?.trim();
    if trimmed.starts_with("pub") || trimmed.starts_with("export ") || trimmed.starts_with('@') {
        return None;
    }
    let name = node
        .child_by_field_name("name")?
        .utf8_text(source.as_bytes())
        .ok()?
        .trim();
    if (!name.starts_with('_') && node.kind() != FUNCTION_ITEM)
        || name.starts_with("__")
        || identifier_counts.get(name).copied().unwrap_or(0) > 2
    {
        return None;
    }
    Some(name.to_string())
}

fn is_inside_rust_trait_impl(node: Node<'_>, source: &str) -> bool {
    let mut current = node.parent();
    while let Some(parent) = current {
        if parent.kind() == "impl_item" {
            let header = parent
                .utf8_text(source.as_bytes())
                .ok()
                .and_then(|text| text.split('{').next())
                .unwrap_or("");
            if header.contains(" for ") {
                return true;
            }
        }
        current = parent.parent();
    }
    false
}

fn single_forwarding_call_stmt<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    let body_text = node
        .child_by_field_name("body")?
        .utf8_text(source.as_bytes())
        .ok()?
        .trim();
    let lines = body_text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && *line != "{" && *line != "}")
        .collect::<Vec<_>>();
    if lines.len() != 1 {
        return None;
    }
    let stmt = lines[0]
        .strip_prefix("return ")
        .unwrap_or(lines[0])
        .trim_end_matches(';');
    let valid =
        stmt.contains('(') && stmt.ends_with(')') && !stmt.contains(['+', '-', '*', '/', '?', '|']);
    valid.then_some(stmt)
}

fn forwards_exact_params(stmt: &str, params: &[String]) -> bool {
    if params.is_empty() {
        return false;
    }
    let call_args = stmt
        .split_once('(')
        .map(|(_, args)| args.trim_end_matches(')'))
        .unwrap_or("");
    let forwarded = call_args
        .split(',')
        .map(|arg| arg.trim().trim_start_matches('&'))
        .collect::<Vec<_>>();
    forwarded.len() == params.len()
        && forwarded
            .iter()
            .zip(params.iter())
            .all(|(arg, param)| arg == param)
}

fn extract_param_names(node: Node<'_>, source: &str) -> Vec<String> {
    let Some(params_node) = node.child_by_field_name("parameters") else {
        return Vec::new();
    };
    let text = params_node
        .utf8_text(source.as_bytes())
        .unwrap_or("")
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')');
    text.split(',')
        .filter_map(|raw| {
            let clean = raw
                .split([':', '='])
                .next()?
                .trim()
                .trim_start_matches("mut ")
                .trim_start_matches('*');
            if clean.is_empty() || matches!(clean, "self" | "&self" | "&mut self" | "cls") {
                return None;
            }
            Some(clean.to_string())
        })
        .collect()
}
