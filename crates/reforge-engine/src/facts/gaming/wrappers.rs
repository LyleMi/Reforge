use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use tree_sitter::Node;

use crate::index::{ParsedSourceFile, is_test_path};
use crate::lang::{
    BRANCH_DECISION_KINDS, FUNCTION_DECLARATION, FUNCTION_DEFINITION, FUNCTION_ITEM,
    LanguageCapability, LanguageFamily, LanguageSpec, METHOD_DECLARATION, METHOD_DEFINITION,
    call_arguments_node, child_by_kind, extract_callee_text, is_call_node_kind,
    is_comment_node_kind,
};
use crate::pathing::relative_path;

use super::{GamingFinding, GamingKind};

const FRAGMENTED_HELPER_MAX_LINES: usize = 3;
const FRAGMENTED_SPLIT_MIN_HELPERS: usize = 5;
const TRIVIAL_WRAPPER_MAX_LINES: usize = 12;

struct WrapperScanContext<'a> {
    source: &'a str,
    path: &'a str,
    family: LanguageFamily,
    spec: &'static LanguageSpec,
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
        let spec = parsed.family.spec();
        let rel = relative_path(root, &parsed.file.display_path);
        if is_test_path(Path::new(&rel))
            || !spec.capabilities.contains(LanguageCapability::AntiGaming)
        {
            continue;
        }
        let source = parsed.file.source.as_ref();
        let root_node = parsed.tree.root_node();
        let (js_is_module, js_exported_names) =
            if parsed.family == LanguageFamily::JavaScriptTypeScript {
                collect_js_module_exports(root_node, source)
            } else {
                (false, BTreeSet::new())
            };
        let ctx = WrapperScanContext {
            source,
            path: &rel,
            family: parsed.family,
            spec,
            js_is_module,
            js_exported_names,
            identifier_counts,
        };
        let mut stats = FileSplitStats::default();
        walk_wrappers(root_node, &ctx, &mut stats, out);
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
    if (ctx.spec.is_inline_test_module)(node, ctx.source) {
        return;
    }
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
    let Some(name) = extract_private_helper_name(node, ctx) else {
        return;
    };
    let start_row = node.start_position().row;
    let span = node.end_position().row.saturating_sub(start_row) + 1;
    let count = ctx.identifier_counts.get(&name).copied().unwrap_or(0);
    if !matches!(node.kind(), METHOD_DECLARATION | METHOD_DEFINITION) {
        stats.total_private += 1;
        if count <= 2 && is_fragmented_micro_helper(node, span) {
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

fn callable_body_node(node: Node<'_>) -> Option<Node<'_>> {
    node.child_by_field_name("body")
        .or_else(|| child_by_kind(node, "function_body"))
        .or_else(|| child_by_kind(node, "arrow_expression_clause"))
}

/// Only count ultra-tiny single-statement micro-stubs (e.g., 1-3 line helpers with
/// a single non-branching statement) as fragmented splits so clean multi-statement
/// helper extractions from `long_function` refactorings are never punished.
fn is_fragmented_micro_helper(node: Node<'_>, span: usize) -> bool {
    if span > FRAGMENTED_HELPER_MAX_LINES {
        return false;
    }
    let Some(body_node) = callable_body_node(node) else {
        return false;
    };
    let stmts = non_comment_named_children(body_node);
    if stmts.len() != 1 {
        return false;
    }
    let stmt = stmts[0];
    !BRANCH_DECISION_KINDS.contains(&stmt.kind()) && stmt.kind() != "try_statement"
}

fn non_comment_named_children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|child| !is_comment_node_kind(child.kind()))
        .collect()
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
    let call_node = single_forwarding_call_node(node)?;
    let stmt_text = call_node.utf8_text(ctx.source.as_bytes()).ok()?.trim();
    if is_delegation_or_generic_specialization(call_node, ctx.source) {
        return None;
    }
    let params = extract_normalized_params(node, ctx);
    if params.is_empty() || !call_forwards_exact_params(call_node, ctx.source, &params) {
        return None;
    }
    Some(GamingFinding {
        kind: GamingKind::TrivialWrapper,
        path: ctx.path.to_string(),
        line: start_row + 1,
        symbol: Some(name.clone()),
        message: format!(
            "private single-caller wrapper `{name}` only forwards its parameters directly to `{stmt_text}`"
        ),
    })
}

fn single_forwarding_call_node(node: Node<'_>) -> Option<Node<'_>> {
    let body_node = callable_body_node(node)?;
    let mut current = body_node;
    for _ in 0..6 {
        let kind = current.kind();
        if is_call_node_kind(kind) {
            return Some(current);
        }
        let children = non_comment_named_children(current);
        if children.len() != 1 {
            return None;
        }
        let child = children[0];
        let can_unwrap = kind == "expression_list"
            || kind.ends_with("block")
            || kind.ends_with("_body")
            || kind.ends_with("_clause")
            || kind.starts_with("return_")
            || kind.starts_with("expression_")
            || kind.starts_with("compound_")
            || kind.starts_with("await_")
            || kind.starts_with("try_")
            || kind.starts_with("parenthesized_");
        if !can_unwrap {
            return None;
        }
        current = child;
    }
    is_call_node_kind(current.kind()).then_some(current)
}

fn is_delegation_or_generic_specialization(call_node: Node<'_>, source: &str) -> bool {
    let callee_text = extract_callee_text(call_node, source).unwrap_or_default();
    if callee_text.starts_with("self.")
        || callee_text.starts_with("this.")
        || callee_text.starts_with("$this->")
    {
        return true;
    }
    callee_text.contains("::<")
        || (callee_text.contains('<') && callee_text.contains('>'))
        || (callee_text.contains('[') && callee_text.contains(']'))
}

fn extract_normalized_params(node: Node<'_>, ctx: &WrapperScanContext<'_>) -> Vec<String> {
    let params_node = node
        .child_by_field_name("parameters")
        .or_else(|| child_by_kind(node, "function_value_parameters"))
        .or_else(|| child_by_kind(node, "formal_parameters"))
        .or_else(|| child_by_kind(node, "parameter_list"));
    let Some(params_node) = params_node else {
        return Vec::new();
    };
    ctx.spec.extract_parameters(params_node, ctx.source)
}

fn call_forwards_exact_params(call_node: Node<'_>, source: &str, params: &[String]) -> bool {
    let Some(args_node) = call_arguments_node(call_node) else {
        return false;
    };
    let mut args = Vec::new();
    let mut cursor = args_node.walk();
    for child in args_node.named_children(&mut cursor) {
        if is_comment_node_kind(child.kind()) {
            continue;
        }
        let Some(ident) = extract_simple_forwarded_arg(child, source) else {
            return false;
        };
        args.push(ident);
    }
    args.len() == params.len()
        && args
            .iter()
            .zip(params.iter())
            .all(|(arg, param)| arg == param)
}

fn extract_simple_forwarded_arg(node: Node<'_>, source: &str) -> Option<String> {
    let inner = match node.kind() {
        "reference_expression" => node
            .child_by_field_name("value")
            .or_else(|| node.named_child(0))?,
        "argument" | "value_argument" => node.named_child(0)?,
        _ => node,
    };
    let text = inner.utf8_text(source.as_bytes()).ok()?.trim();
    let stripped = text
        .strip_prefix("&mut ")
        .or_else(|| text.strip_prefix('&'))
        .unwrap_or(text)
        .trim()
        .trim_start_matches('$');
    if stripped.is_empty()
        || !stripped
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return None;
    }
    Some(stripped.to_ascii_lowercase())
}

fn collect_js_module_exports(root: Node<'_>, source: &str) -> (bool, BTreeSet<String>) {
    let mut is_module = false;
    let mut exported = BTreeSet::new();
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        match child.kind() {
            "import_statement" => is_module = true,
            "export_statement" => {
                is_module = true;
                collect_js_export_node_names(child, source, &mut exported);
            }
            _ => collect_commonjs_export_nodes(child, source, &mut exported),
        }
    }
    (is_module, exported)
}

fn collect_js_export_node_names(node: Node<'_>, source: &str, exported: &mut BTreeSet<String>) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "identifier" => {
                if let Ok(text) = child.utf8_text(source.as_bytes()) {
                    insert_js_ident(text.trim(), exported);
                }
            }
            "export_clause" => {
                let mut ec = child.walk();
                for spec in child.named_children(&mut ec) {
                    if let Some(name) = spec
                        .child_by_field_name("name")
                        .or_else(|| spec.named_child(0))
                        && let Ok(text) = name.utf8_text(source.as_bytes())
                    {
                        insert_js_ident(text.trim(), exported);
                    }
                }
            }
            _ => {}
        }
    }
}

fn collect_commonjs_export_nodes(node: Node<'_>, source: &str, exported: &mut BTreeSet<String>) {
    if node.kind() == "assignment_expression"
        && let (Some(left), Some(right)) = (
            node.child_by_field_name("left"),
            node.child_by_field_name("right"),
        )
        && let Ok(lhs) = left.utf8_text(source.as_bytes())
    {
        let lhs = lhs.trim();
        if let Some(prop) = lhs.strip_prefix("exports.") {
            insert_js_ident(prop.trim(), exported);
            if let Ok(rhs) = right.utf8_text(source.as_bytes()) {
                insert_js_ident(rhs.trim(), exported);
            }
        } else if lhs == "module.exports" {
            collect_module_exports_rhs_node(right, source, exported);
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_commonjs_export_nodes(child, source, exported);
    }
}

fn collect_module_exports_rhs_node(node: Node<'_>, source: &str, exported: &mut BTreeSet<String>) {
    if node.kind() == "object" {
        let mut cursor = node.walk();
        for prop in node.named_children(&mut cursor) {
            if let Ok(text) = prop.utf8_text(source.as_bytes()) {
                for part in text.split(':') {
                    insert_js_ident(part.trim(), exported);
                }
            }
        }
    } else if let Ok(text) = node.utf8_text(source.as_bytes()) {
        insert_js_ident(text.trim(), exported);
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

fn extract_private_helper_name(node: Node<'_>, ctx: &WrapperScanContext<'_>) -> Option<String> {
    if is_exempt_callable(node, ctx.family, ctx.source) {
        return None;
    }
    let name = callable_name(node, ctx.source)?;
    if name.starts_with("__") {
        return None;
    }
    is_private_callable(node, name, ctx).then(|| name.to_string())
}

fn is_exempt_callable(node: Node<'_>, family: LanguageFamily, source: &str) -> bool {
    let parent_exempt = node
        .parent()
        .is_some_and(|parent| matches!(parent.kind(), "decorated_definition" | "export_statement"));
    if parent_exempt || is_inside_rust_trait_impl(node) {
        return true;
    }
    if family == LanguageFamily::Rust {
        return crate::lang::rust_visibility(node, source).is_some();
    }
    let Ok(text) = node.utf8_text(source.as_bytes()) else {
        return true;
    };
    let trimmed = text.trim();
    trimmed.starts_with("public ")
        || trimmed.starts_with("export ")
        || (family == LanguageFamily::Python && trimmed.starts_with('@'))
}

fn callable_name<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    node.child_by_field_name("name")
        .or_else(|| child_by_kind(node, "simple_identifier"))?
        .utf8_text(source.as_bytes())
        .ok()
        .map(str::trim)
}

fn is_private_callable(node: Node<'_>, name: &str, ctx: &WrapperScanContext<'_>) -> bool {
    if ctx.family == LanguageFamily::JavaScriptTypeScript {
        let starts_upper = name.chars().next().is_some_and(char::is_uppercase);
        return !starts_upper
            && !ctx.js_exported_names.contains(name)
            && (name.starts_with('_')
                || (node.kind() == FUNCTION_DECLARATION && ctx.js_is_module));
    }
    ctx.family.is_private_callable(node, name, ctx.source)
}

fn is_inside_rust_trait_impl(node: Node<'_>) -> bool {
    let mut current = node.parent();
    while let Some(parent) = current {
        if parent.kind() == "impl_item" && parent.child_by_field_name("trait").is_some() {
            return true;
        }
        current = parent.parent();
    }
    false
}
