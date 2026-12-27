use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use tree_sitter::Node;

use crate::detectors::similarity::ParsedSourceFile;
use crate::lang::{
    FUNCTION_DECLARATION, FUNCTION_DEFINITION, FUNCTION_ITEM, LanguageFamily, METHOD_DECLARATION,
    METHOD_DEFINITION, child_by_kind,
};
use crate::scan::asmdef::is_test_source;
use crate::scan::paths::relative_path;

use super::{GamingFinding, GamingKind};

const FRAGMENTED_HELPER_MAX_LINES: usize = 6;
const FRAGMENTED_SPLIT_MIN_HELPERS: usize = 5;
const TRIVIAL_WRAPPER_MAX_LINES: usize = 12;

struct WrapperScanContext<'a> {
    source: &'a str,
    path: &'a str,
    family: LanguageFamily,
    js_is_module: bool,
    js_exported_names: BTreeSet<String>,
    identifier_counts: &'a BTreeMap<String, usize>,
}

#[derive(Default)]
struct FileSplitStats {
    total_private: usize,
    tiny_single_caller: Vec<(String, usize)>,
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
        let source = parsed.file.source.as_ref();
        let (js_is_module, js_exported_names) =
            if parsed.family == LanguageFamily::JavaScriptTypeScript {
                collect_js_module_exports(parsed.tree.root_node(), source)
            } else {
                (false, BTreeSet::new())
            };
        let ctx = WrapperScanContext {
            source,
            path: &rel,
            family: parsed.family,
            js_is_module,
            js_exported_names,
            identifier_counts,
        };
        let mut stats = FileSplitStats::default();
        walk_wrappers(parsed.tree.root_node(), &ctx, &mut stats, out);
        emit_fragmented_split(&rel, &stats, out);
    }
}

fn collect_js_module_exports(root: Node<'_>, source: &str) -> (bool, BTreeSet<String>) {
    let mut is_module = false;
    let mut exported = BTreeSet::new();
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        let kind = child.kind();
        if kind == "import_statement" {
            is_module = true;
        } else if kind == "export_statement" {
            is_module = true;
            if let Ok(text) = child.utf8_text(source.as_bytes()) {
                collect_js_export_statement_names(text, &mut exported);
            }
        } else if let Ok(text) = child.utf8_text(source.as_bytes()) {
            collect_commonjs_export_names(text, &mut exported);
        }
    }
    (is_module, exported)
}

fn collect_js_export_statement_names(text: &str, exported: &mut BTreeSet<String>) {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("export default ") {
        let ident = rest
            .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '$'))
            .next()
            .unwrap_or("");
        if !ident.is_empty() {
            exported.insert(ident.to_string());
        }
    }
    if let Some(open) = trimmed.find('{')
        && let Some(close) = trimmed[open + 1..].find('}')
    {
        for spec in trimmed[open + 1..open + 1 + close].split(',') {
            let local = spec.split_whitespace().next().unwrap_or("").trim();
            if !local.is_empty() {
                exported.insert(local.to_string());
            }
        }
    }
}

fn collect_commonjs_export_names(text: &str, exported: &mut BTreeSet<String>) {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("exports.") {
            collect_exports_dot_line(rest, exported);
        } else if trimmed.starts_with("module.exports")
            && let Some((_, rhs)) = trimmed.split_once('=')
        {
            collect_module_exports_rhs(rhs, exported);
        }
    }
}

fn collect_exports_dot_line(rest: &str, exported: &mut BTreeSet<String>) {
    let Some((lhs, rhs)) = rest.split_once('=') else {
        return;
    };
    insert_js_ident(lhs.trim(), exported);
    let rhs_ident = rhs
        .trim()
        .trim_end_matches(';')
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '$'))
        .next()
        .unwrap_or("");
    insert_js_ident(rhs_ident, exported);
}

fn collect_module_exports_rhs(rhs: &str, exported: &mut BTreeSet<String>) {
    let rhs_trimmed = rhs.trim().trim_end_matches(';');
    let Some(open) = rhs_trimmed.find('{') else {
        insert_js_ident(rhs_trimmed.trim(), exported);
        return;
    };
    let Some(close) = rhs_trimmed[open + 1..].find('}') else {
        return;
    };
    for entry in rhs_trimmed[open + 1..open + 1 + close].split(',') {
        for part in entry.split(':') {
            insert_js_ident(part.trim(), exported);
        }
    }
}

fn insert_js_ident(ident: &str, exported: &mut BTreeSet<String>) {
    if !ident.is_empty()
        && ident
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '$')
    {
        exported.insert(ident.to_string());
    }
}

fn emit_fragmented_split(path: &str, stats: &FileSplitStats, out: &mut Vec<GamingFinding>) {
    let tiny = stats.tiny_single_caller.len();
    if tiny < FRAGMENTED_SPLIT_MIN_HELPERS || tiny * 5 < stats.total_private * 3 {
        return;
    }
    let first_line = stats.tiny_single_caller[0].1;
    let names = stats
        .tiny_single_caller
        .iter()
        .take(4)
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    out.push(GamingFinding {
        kind: GamingKind::FragmentedSplit,
        path: path.to_string(),
        line: first_line,
        symbol: None,
        message: format!(
            "file fragments private logic into {tiny}/{} tiny single-caller helpers ({names})",
            stats.total_private
        ),
    });
}

fn walk_wrappers(
    node: Node<'_>,
    ctx: &WrapperScanContext<'_>,
    stats: &mut FileSplitStats,
    out: &mut Vec<GamingFinding>,
) {
    if is_callable_kind(node.kind()) {
        inspect_callable_node(node, ctx, stats, out);
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_wrappers(child, ctx, stats, out);
    }
}

fn inspect_callable_node(
    node: Node<'_>,
    ctx: &WrapperScanContext<'_>,
    stats: &mut FileSplitStats,
    out: &mut Vec<GamingFinding>,
) {
    let Some(name) = private_helper_name(node, ctx) else {
        return;
    };
    let start_row = node.start_position().row;
    let span = node.end_position().row.saturating_sub(start_row) + 1;
    let count = ctx.identifier_counts.get(&name).copied().unwrap_or(0);
    if !matches!(node.kind(), METHOD_DECLARATION | METHOD_DEFINITION) {
        stats.total_private += 1;
        if span <= FRAGMENTED_HELPER_MAX_LINES && count <= 2 {
            stats.tiny_single_caller.push((name.clone(), start_row + 1));
        }
    }
    if span <= TRIVIAL_WRAPPER_MAX_LINES
        && count <= 2
        && let Some(finding) = inspect_trivial_wrapper(node, ctx, name, start_row)
    {
        out.push(finding);
    }
}

fn is_callable_kind(kind: &str) -> bool {
    matches!(
        kind,
        FUNCTION_DEFINITION
            | FUNCTION_DECLARATION
            | FUNCTION_ITEM
            | METHOD_DECLARATION
            | METHOD_DEFINITION
    )
}

fn inspect_trivial_wrapper(
    node: Node<'_>,
    ctx: &WrapperScanContext<'_>,
    name: String,
    start_row: usize,
) -> Option<GamingFinding> {
    let stmt = single_forwarding_call_stmt(node, ctx.source, ctx.family)?;
    let params = extract_param_names(node, ctx.source, ctx.family);
    if !forwards_exact_params(&stmt, &params) {
        return None;
    }
    Some(GamingFinding {
        kind: GamingKind::TrivialWrapper,
        path: ctx.path.to_string(),
        line: start_row + 1,
        symbol: Some(name.clone()),
        message: format!(
            "private single-caller wrapper `{name}` only forwards its parameters directly to `{stmt}`"
        ),
    })
}

fn private_helper_name(node: Node<'_>, ctx: &WrapperScanContext<'_>) -> Option<String> {
    let source = ctx.source;
    let parent_exempt = node
        .parent()
        .is_some_and(|parent| matches!(parent.kind(), "decorated_definition" | "export_statement"));
    if parent_exempt || is_inside_rust_trait_impl(node, source) {
        return None;
    }
    let trimmed = node.utf8_text(source.as_bytes()).ok()?.trim();
    if trimmed.starts_with("pub") || trimmed.starts_with("export ") || trimmed.starts_with('@') {
        return None;
    }
    let name = node
        .child_by_field_name("name")
        .or_else(|| {
            (ctx.family == LanguageFamily::Kotlin)
                .then(|| child_by_kind(node, "simple_identifier"))
                .flatten()
        })?
        .utf8_text(source.as_bytes())
        .ok()?
        .trim();
    if name.starts_with("__") || name.chars().next().is_some_and(char::is_uppercase) {
        return None;
    }

    let is_private = match ctx.family {
        LanguageFamily::Rust => node.kind() == FUNCTION_ITEM,
        LanguageFamily::Go => node.kind() == FUNCTION_DECLARATION,
        LanguageFamily::Kotlin => has_kotlin_private_modifier(node, source) || name.starts_with('_'),
        LanguageFamily::JavaScriptTypeScript => {
            if ctx.js_exported_names.contains(name) {
                return None;
            }
            if name.starts_with('_') {
                true
            } else {
                node.kind() == FUNCTION_DECLARATION && ctx.js_is_module
            }
        }
        _ => name.starts_with('_'),
    };
    is_private.then(|| name.to_string())
}

fn has_kotlin_private_modifier(node: Node<'_>, source: &str) -> bool {
    child_by_kind(node, "modifiers")
        .and_then(|modifiers| modifiers.utf8_text(source.as_bytes()).ok())
        .is_some_and(|text| text.split_whitespace().any(|token| token == "private"))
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

fn single_forwarding_call_stmt(
    node: Node<'_>,
    source: &str,
    family: LanguageFamily,
) -> Option<String> {
    let body_node = node.child_by_field_name("body").or_else(|| {
        (family == LanguageFamily::Kotlin)
            .then(|| child_by_kind(node, "function_body"))
            .flatten()
    })?;
    let body_text = body_node.utf8_text(source.as_bytes()).ok()?.trim();
    let inner = body_text
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .or_else(|| body_text.strip_prefix('='))
        .unwrap_or(body_text);

    let collapsed = collapse_single_body_statement(inner)?;
    let stmt = collapsed
        .trim()
        .strip_prefix("return ")
        .unwrap_or(collapsed.trim())
        .trim();
    let stmt = stmt.strip_prefix("await ").unwrap_or(stmt).trim();
    let stmt = stmt.trim_end_matches(';').trim();
    let stmt = stmt.strip_suffix('?').unwrap_or(stmt).trim();
    let stmt = stmt.strip_suffix(".await").unwrap_or(stmt).trim();
    let stmt = stmt.strip_suffix('?').unwrap_or(stmt).trim();

    if !is_pure_call_expression(stmt) {
        return None;
    }
    Some(stmt.to_string())
}

fn collapse_single_body_statement(inner: &str) -> Option<String> {
    let mut joined = String::new();
    let mut depths = [0isize; 3];
    let mut started_stmt = false;

    for raw_line in inner.lines() {
        let trimmed = raw_line.trim();
        if is_ignored_body_line(trimmed) {
            continue;
        }
        if started_stmt && depths.iter().all(|&d| d <= 0) {
            // Multiple separate statements in body.
            return None;
        }
        if !joined.is_empty() {
            joined.push(' ');
        }
        joined.push_str(trimmed);
        started_stmt = true;
        update_delimiter_depths(trimmed, &mut depths);
    }

    if !started_stmt || depths != [0, 0, 0] {
        return None;
    }
    let without_trailing_semi = joined.trim().trim_end_matches(';').trim();
    if without_trailing_semi.contains(';') {
        return None;
    }
    Some(joined)
}

fn is_ignored_body_line(trimmed: &str) -> bool {
    trimmed.is_empty()
        || trimmed.starts_with("//")
        || trimmed.starts_with('#')
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
}

fn update_delimiter_depths(text: &str, depths: &mut [isize; 3]) {
    for ch in text.chars() {
        match ch {
            '(' => depths[0] += 1,
            ')' => depths[0] -= 1,
            '[' => depths[1] += 1,
            ']' => depths[1] -= 1,
            '{' => depths[2] += 1,
            '}' => depths[2] -= 1,
            _ => {}
        }
    }
}

fn is_pure_call_expression(stmt: &str) -> bool {
    let Some(open_idx) = stmt.find('(') else {
        return false;
    };
    if !stmt.ends_with(')') {
        return false;
    }
    let callee = stmt[..open_idx].trim();
    if callee.is_empty() || callee.contains(['+', '-', '*', '/', '?', '|', '=']) {
        return false;
    }
    // Verify the opening `(` closes at the very end `)` (rejects `foo(a) + bar(b)`).
    let mut depth = 0usize;
    for (offset, ch) in stmt[open_idx..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return open_idx + offset == stmt.len() - 1;
                }
            }
            '+' | '-' | '*' | '/' | '?' | '|' => return false,
            _ => {}
        }
    }
    false
}

fn forwards_exact_params(stmt: &str, params: &[String]) -> bool {
    if params.is_empty() {
        return false;
    }
    let Some((_, args_with_close)) = stmt.split_once('(') else {
        return false;
    };
    let call_args = args_with_close.trim_end_matches(')').trim();
    let forwarded = split_top_level_commas(call_args)
        .into_iter()
        .map(|arg| {
            let trimmed = arg.trim();
            trimmed
                .strip_prefix("&mut ")
                .or_else(|| trimmed.strip_prefix('&'))
                .unwrap_or(trimmed)
                .trim()
        })
        .filter(|arg| !arg.is_empty())
        .collect::<Vec<_>>();
    forwarded.len() == params.len()
        && forwarded
            .iter()
            .zip(params.iter())
            .all(|(arg, param)| arg == param)
}

fn extract_param_names(node: Node<'_>, source: &str, family: LanguageFamily) -> Vec<String> {
    let Some(params_node) = node.child_by_field_name("parameters").or_else(|| {
        (family == LanguageFamily::Kotlin)
            .then(|| child_by_kind(node, "function_value_parameters"))
            .flatten()
    }) else {
        return Vec::new();
    };
    let text = params_node
        .utf8_text(source.as_bytes())
        .unwrap_or("")
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')');
    split_top_level_commas(text)
        .into_iter()
        .filter_map(|raw| {
            let clean = raw
                .split([':', '='])
                .next()?
                .trim()
                .trim_start_matches("mut ")
                .trim_start_matches("val ")
                .trim_start_matches("var ")
                .trim_start_matches('*');
            let clean = if family == LanguageFamily::Go {
                clean.split_whitespace().next().unwrap_or("")
            } else {
                clean
            };
            if clean.is_empty() || matches!(clean, "self" | "&self" | "&mut self" | "cls") {
                return None;
            }
            Some(clean.to_string())
        })
        .collect()
}

fn split_top_level_commas(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depths = [0usize; 4];
    let mut start = 0usize;

    for (idx, ch) in text.char_indices() {
        if ch == ',' && depths == [0, 0, 0, 0] {
            parts.push(&text[start..idx]);
            start = idx + 1;
        } else {
            step_nested_depths(ch, &mut depths);
        }
    }
    if start <= text.len() {
        let tail = &text[start..];
        if !tail.trim().is_empty() {
            parts.push(tail);
        }
    }
    parts
}

fn step_nested_depths(ch: char, depths: &mut [usize; 4]) {
    match ch {
        '<' => depths[0] += 1,
        '>' => depths[0] = depths[0].saturating_sub(1),
        '(' => depths[1] += 1,
        ')' => depths[1] = depths[1].saturating_sub(1),
        '[' => depths[2] += 1,
        ']' => depths[2] = depths[2].saturating_sub(1),
        '{' => depths[3] += 1,
        '}' => depths[3] = depths[3].saturating_sub(1),
        _ => {}
    }
}
