use std::collections::BTreeMap;
use std::path::Path;

use tree_sitter::Node;

use crate::detectors::similarity::ParsedSourceFile;
use crate::lang::{
    FUNCTION_DECLARATION, FUNCTION_DEFINITION, FUNCTION_ITEM, METHOD_DECLARATION, METHOD_DEFINITION,
};
use crate::scan::is_test_source;
use crate::scan::paths::relative_path;

use super::{GamingFinding, GamingKind};

const FRAGMENTED_HELPER_MAX_LINES: usize = 6;
const FRAGMENTED_SPLIT_MIN_HELPERS: usize = 5;

struct WrapperScanContext<'a> {
    source: &'a str,
    path: &'a str,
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
        let ctx = WrapperScanContext {
            source: parsed.file.source.as_ref(),
            path: &rel,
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
    let Some(name) = private_helper_name(node, ctx.source) else {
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
    if span <= 3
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
    let stmt = single_forwarding_call_stmt(node, ctx.source)?;
    let params = extract_param_names(node, ctx.source);
    if !forwards_exact_params(stmt, &params) {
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

fn private_helper_name(node: Node<'_>, source: &str) -> Option<String> {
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
        .child_by_field_name("name")?
        .utf8_text(source.as_bytes())
        .ok()?
        .trim();
    if name.starts_with("__") || name.chars().next().is_some_and(char::is_uppercase) {
        return None;
    }
    let is_private_lang_fn = matches!(node.kind(), FUNCTION_ITEM | FUNCTION_DECLARATION);
    if !name.starts_with('_') && !is_private_lang_fn {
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
