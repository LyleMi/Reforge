use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use tree_sitter::Node;

use crate::detectors::similarity::ParsedSourceFile;
use crate::index::is_test_path;
use crate::lang::{
    FUNCTION_DECLARATION, FUNCTION_DEFINITION, FUNCTION_ITEM, LanguageFamily, METHOD_DECLARATION,
    METHOD_DEFINITION, child_by_kind,
};
use crate::scan::paths::relative_path;

use super::wrapper_visibility::{
    VisibilityContext, collect_js_module_exports, extract_private_helper_name,
};
use super::{GamingFinding, GamingKind};

const FRAGMENTED_HELPER_MAX_LINES: usize = 3;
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
        if is_test_path(&parsed.file.path)
            || matches!(
                parsed.family,
                LanguageFamily::Ruby
                    | LanguageFamily::Bash
                    | LanguageFamily::PowerShell
                    | LanguageFamily::Lean
            )
        {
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
        if count <= 2 && is_fragmented_micro_helper(node, ctx.source, ctx.family, span) {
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

/// Only count ultra-tiny single-statement micro-stubs (e.g., 1-3 line helpers with
/// a single non-branching statement) as fragmented splits so clean multi-statement
/// helper extractions from `long_function` refactorings are never punished.
fn is_fragmented_micro_helper(
    node: Node<'_>,
    source: &str,
    family: LanguageFamily,
    span: usize,
) -> bool {
    if span > FRAGMENTED_HELPER_MAX_LINES {
        return false;
    }
    let Some(body_node) = node.child_by_field_name("body").or_else(|| {
        (family == LanguageFamily::Kotlin)
            .then(|| child_by_kind(node, "function_body"))
            .flatten()
    }) else {
        return false;
    };
    let Ok(body_text) = body_node.utf8_text(source.as_bytes()) else {
        return false;
    };
    let inner = body_text
        .trim()
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .or_else(|| body_text.trim().strip_prefix('='))
        .unwrap_or(body_text.trim());
    let mut code_lines = 0usize;
    for raw_line in inner.lines() {
        let trimmed = raw_line.trim();
        if is_ignored_body_line(trimmed) {
            continue;
        }
        code_lines += 1;
        if code_lines > 1 || has_control_flow_keyword(trimmed) {
            return false;
        }
    }
    code_lines == 1
}

fn has_control_flow_keyword(trimmed: &str) -> bool {
    [
        "if ", "if(", "match ", "for ", "for(", "while ", "while(", "loop ", "loop{", "switch ",
        "switch(", "try ", "try{", "try:",
    ]
    .iter()
    .any(|kw| trimmed.starts_with(kw))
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
    if is_delegation_or_generic_specialization(&stmt) {
        return None;
    }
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

fn is_delegation_or_generic_specialization(stmt: &str) -> bool {
    let Some(open_idx) = stmt.find('(') else {
        return false;
    };
    let callee = stmt[..open_idx].trim();
    // Standard field/object delegation (`self.inner.foo(...)`, `this.inner.foo(...)`, `$this->inner->foo(...)`).
    if callee.starts_with("self.") || callee.starts_with("this.") || callee.starts_with("$this->") {
        return true;
    }
    // Generic specialization (`parse::<Config>(x)`, `parse<Config>(x)`, Go `parse[Config](x)`).
    callee.contains("::<")
        || (callee.contains('<') && callee.contains('>'))
        || (callee.contains('[') && callee.contains(']'))
}

fn private_helper_name(node: Node<'_>, ctx: &WrapperScanContext<'_>) -> Option<String> {
    let visibility = VisibilityContext {
        source: ctx.source,
        family: ctx.family,
        js_is_module: ctx.js_is_module,
        js_exported_names: &ctx.js_exported_names,
    };
    extract_private_helper_name(node, &visibility)
}

fn single_forwarding_call_stmt(
    node: Node<'_>,
    source: &str,
    family: LanguageFamily,
) -> Option<String> {
    let body_node = node.child_by_field_name("body").or_else(|| match family {
        LanguageFamily::Kotlin => child_by_kind(node, "function_body"),
        LanguageFamily::CSharp => child_by_kind(node, "arrow_expression_clause"),
        _ => None,
    })?;
    let body_text = body_node.utf8_text(source.as_bytes()).ok()?.trim();
    let inner = body_text
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .or_else(|| body_text.strip_prefix("=>"))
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
    let Some(params_node) = node
        .child_by_field_name("parameters")
        .or_else(|| match family {
            LanguageFamily::Kotlin => child_by_kind(node, "function_value_parameters"),
            LanguageFamily::Java | LanguageFamily::Php => child_by_kind(node, "formal_parameters"),
            LanguageFamily::CSharp => child_by_kind(node, "parameter_list"),
            _ => None,
        })
    else {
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
            let clean = match family {
                LanguageFamily::Java | LanguageFamily::CSharp => raw
                    .split('=')
                    .next()?
                    .split_whitespace()
                    .last()
                    .unwrap_or("")
                    .trim(),
                LanguageFamily::Php => raw
                    .split('=')
                    .next()?
                    .split_whitespace()
                    .find(|tok| {
                        tok.starts_with('$') || tok.starts_with("&$") || tok.starts_with("...$")
                    })
                    .unwrap_or("")
                    .trim_start_matches(['&', '.']),
                _ => {
                    let base = raw
                        .split([':', '='])
                        .next()?
                        .trim()
                        .trim_start_matches("mut ")
                        .trim_start_matches("val ")
                        .trim_start_matches("var ")
                        .trim_start_matches('*');
                    if family == LanguageFamily::Go {
                        base.split_whitespace().next().unwrap_or("")
                    } else {
                        base
                    }
                }
            };
            if clean.is_empty() || matches!(clean, "self" | "&self" | "&mut self" | "cls" | "this")
            {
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
