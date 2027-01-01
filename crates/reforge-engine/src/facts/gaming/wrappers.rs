use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;

use tree_sitter::Node;

use crate::index::ParsedSourceFile;
use crate::lang::{
    BRANCH_DECISION_KINDS, FUNCTION_DECLARATION, FUNCTION_DEFINITION, FUNCTION_ITEM,
    LanguageFamily, LanguageSpec, METHOD_DECLARATION, METHOD_DEFINITION, NESTING_CONTAINER_KINDS,
    call_argument_nodes, callable_body_node, callable_parameters_node, collect_js_module_exports,
    enclosing_rust_impl_trait, extract_callee_text, first_non_comment_named_child,
    has_modifier_token, identifier_like, is_call_node_kind, node_line_span, node_trimmed_text,
    non_comment_named_children, unwrap_argument_wrapper, walk_named_tree,
};
use crate::pathing::{parent_dir, rust_module_subtree_prefix, rust_subtree_contains_file};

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
    file_counts: Option<&'a BTreeMap<String, usize>>,
    package_counts: Option<&'a BTreeMap<String, usize>>,
    all_file_counts: &'a BTreeMap<String, BTreeMap<String, usize>>,
}

impl WrapperScanContext<'_> {
    fn identifier_count(&self, node: Node<'_>, name: &str) -> usize {
        let lookup = |map: Option<&BTreeMap<String, usize>>| {
            map.and_then(|c| c.get(name)).copied().unwrap_or(0)
        };
        match self.family {
            LanguageFamily::Rust if node.parent().is_some_and(|p| p.kind() == "block") => {
                lookup(self.file_counts)
            }
            LanguageFamily::Rust => {
                lookup_rust_subtree_count(self.path, name, self.all_file_counts)
            }
            LanguageFamily::Go => lookup(self.package_counts),
            LanguageFamily::Java if !has_modifier_token(node, self.source, &["private"]) => {
                lookup(self.package_counts.or(self.file_counts))
            }
            _ => lookup(self.file_counts),
        }
    }
}

#[derive(Default)]
struct FileSplitStats {
    total_private: usize,
    tiny_single_caller: Vec<(String, usize)>,
}

pub(crate) fn extract_trivial_wrappers(
    gaming_files: &[(&str, &ParsedSourceFile)],
    package_identifier_counts: &BTreeMap<(LanguageFamily, String), BTreeMap<String, usize>>,
    file_identifier_counts: &BTreeMap<String, BTreeMap<String, usize>>,
    out: &mut Vec<GamingFinding>,
) {
    for &(rel, parsed) in gaming_files {
        let spec = parsed.family.spec();
        let source = parsed.file.source.as_ref();
        let root_node = parsed.tree.root_node();
        let (js_is_module, js_exported_names) =
            if parsed.family == LanguageFamily::JavaScriptTypeScript {
                collect_js_module_exports(root_node, source)
            } else {
                (false, BTreeSet::new())
            };
        let dir = parent_dir(rel).to_string();
        let ctx = WrapperScanContext {
            source,
            path: rel,
            family: parsed.family,
            spec,
            js_is_module,
            js_exported_names,
            file_counts: file_identifier_counts.get(rel),
            package_counts: package_identifier_counts.get(&(parsed.family, dir)),
            all_file_counts: file_identifier_counts,
        };
        let mut stats = FileSplitStats::default();
        walk_wrappers(root_node, &ctx, &mut stats, out);
        emit_fragmented_split(rel, &stats, out);
    }
}

fn lookup_rust_subtree_count(
    rel: &str,
    name: &str,
    all_counts: &BTreeMap<String, BTreeMap<String, usize>>,
) -> usize {
    let mut total = all_counts
        .get(rel)
        .and_then(|c| c.get(name))
        .copied()
        .unwrap_or(0);
    let Some(prefix) = rust_module_subtree_prefix(rel) else {
        return total;
    };
    let iter: Box<dyn Iterator<Item = (&String, &BTreeMap<String, usize>)>> = if prefix.is_empty() {
        Box::new(all_counts.iter())
    } else {
        Box::new(
            all_counts
                .range::<str, _>((Bound::Included(prefix.as_str()), Bound::Unbounded))
                .take_while(|(p, _)| p.starts_with(&prefix)),
        )
    };
    for (path, counts) in iter {
        if path != rel
            && rust_subtree_contains_file(rel, &prefix, path)
            && let Some(&count) = counts.get(name)
        {
            total += count;
        }
    }
    total
}

fn emit_fragmented_split(path: &str, stats: &FileSplitStats, out: &mut Vec<GamingFinding>) {
    let tiny = stats.tiny_single_caller.len();
    if tiny < FRAGMENTED_SPLIT_MIN_HELPERS || tiny * 5 < stats.total_private * 3 {
        return;
    }
    let names = stats
        .tiny_single_caller
        .iter()
        .take(4)
        .map(|(n, _)| n.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    out.push(GamingFinding {
        kind: GamingKind::FragmentedSplit,
        path: path.to_string(),
        line: stats.tiny_single_caller[0].1,
        symbol: None,
        message: format!(
            "file fragments private logic into {tiny}/{} tiny single-caller helpers ({names})",
            stats.total_private
        ),
    });
}

fn walk_wrappers(
    root: Node<'_>,
    ctx: &WrapperScanContext<'_>,
    stats: &mut FileSplitStats,
    out: &mut Vec<GamingFinding>,
) {
    walk_named_tree(root, |node| {
        if ctx.spec.is_inline_test_item(node, ctx.source) {
            return false;
        }
        if matches!(
            node.kind(),
            FUNCTION_DEFINITION
                | FUNCTION_DECLARATION
                | FUNCTION_ITEM
                | METHOD_DECLARATION
                | METHOD_DEFINITION
        ) {
            inspect_callable_node(node, ctx, stats, out);
        }
        true
    });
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
    let span = node_line_span(node);
    let count = ctx.identifier_count(node, &name);
    if !is_method_callable(node, ctx.family) {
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

fn is_fragmented_micro_helper(node: Node<'_>, span: usize) -> bool {
    if span > FRAGMENTED_HELPER_MAX_LINES {
        return false;
    }
    let Some(body) = callable_body_node(node) else {
        return false;
    };
    let stmts = non_comment_named_children(body);
    stmts.len() == 1
        && !BRANCH_DECISION_KINDS.contains(&stmts[0].kind())
        && !NESTING_CONTAINER_KINDS.contains(&stmts[0].kind())
}

fn is_method_callable(node: Node<'_>, family: LanguageFamily) -> bool {
    if matches!(node.kind(), METHOD_DECLARATION | METHOD_DEFINITION) {
        return true;
    }
    match (family, node.kind()) {
        (LanguageFamily::Rust, FUNCTION_ITEM) => node
            .parent()
            .filter(|p| p.kind() == "declaration_list")
            .and_then(|l| l.parent())
            .is_some_and(|o| matches!(o.kind(), "impl_item" | "trait_item")),
        (LanguageFamily::Python, FUNCTION_DEFINITION) => {
            let block = match node.parent() {
                Some(p) if p.kind() == "decorated_definition" => p.parent(),
                other => other,
            };
            block
                .filter(|b| b.kind() == "block")
                .and_then(|b| b.parent())
                .is_some_and(|o| o.kind() == "class_definition")
        }
        _ => false,
    }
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
    let params = callable_parameters_node(node)
        .map(|p| ctx.spec.extract_parameters(p, ctx.source))
        .unwrap_or_default();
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
    let mut cur = callable_body_node(node)?;
    for _ in 0..6 {
        let kind = cur.kind();
        if is_call_node_kind(kind) {
            return Some(cur);
        }
        let children = non_comment_named_children(cur);
        if children.len() != 1
            || !(kind == "expression_list"
                || kind.ends_with("block")
                || kind.ends_with("_body")
                || kind.ends_with("_clause")
                || kind.starts_with("return_")
                || kind.starts_with("expression_")
                || kind.starts_with("compound_")
                || kind.starts_with("parenthesized_"))
        {
            return None;
        }
        cur = children[0];
    }
    is_call_node_kind(cur.kind()).then_some(cur)
}

fn is_delegation_or_generic_specialization(call_node: Node<'_>, source: &str) -> bool {
    if call_node.child_by_field_name("type_arguments").is_some()
        || call_node.child_by_field_name("function").is_some_and(|f| {
            f.kind() == "generic_function" || f.child_by_field_name("type_arguments").is_some()
        })
    {
        return true;
    }
    let callee = extract_callee_text(call_node, source).unwrap_or_default();
    callee.starts_with("self.")
        || callee.starts_with("this.")
        || callee.contains("::<")
        || (callee.contains('<') && callee.contains('>'))
        || (callee.contains('[') && callee.contains(']'))
}

fn call_forwards_exact_params(call_node: Node<'_>, source: &str, params: &[String]) -> bool {
    let arg_nodes = call_argument_nodes(call_node);
    if arg_nodes.len() != params.len() {
        return false;
    }
    arg_nodes
        .into_iter()
        .zip(params)
        .all(|(arg, param)| extract_simple_forwarded_arg(arg, source).as_deref() == Some(param))
}

fn extract_simple_forwarded_arg(node: Node<'_>, source: &str) -> Option<String> {
    let mut inner = unwrap_argument_wrapper(node);
    if inner.kind() == "reference_expression" {
        let value = inner
            .child_by_field_name("value")
            .or_else(|| first_non_comment_named_child(inner))?;
        inner = unwrap_argument_wrapper(value);
    }
    let text = node_trimmed_text(inner, source)?;
    let stripped = text
        .strip_prefix("&mut ")
        .or_else(|| text.strip_prefix('&'))
        .unwrap_or(text)
        .trim();
    identifier_like(stripped).then(|| stripped.to_string())
}

fn extract_private_helper_name(node: Node<'_>, ctx: &WrapperScanContext<'_>) -> Option<String> {
    if node
        .parent()
        .is_some_and(|p| matches!(p.kind(), "decorated_definition" | "export_statement"))
        || enclosing_rust_impl_trait(node).is_some()
    {
        return None;
    }
    let name = node_trimmed_text(node.child_by_field_name("name")?, ctx.source)?;
    if name.starts_with("__") {
        return None;
    }
    let is_private = if ctx.family == LanguageFamily::JavaScriptTypeScript {
        !name.chars().next().is_some_and(char::is_uppercase)
            && !ctx.js_exported_names.contains(name)
            && (name.starts_with('_') || (node.kind() == FUNCTION_DECLARATION && ctx.js_is_module))
    } else {
        ctx.family.is_private_callable(node, name, ctx.source)
    };
    is_private.then(|| name.to_string())
}
