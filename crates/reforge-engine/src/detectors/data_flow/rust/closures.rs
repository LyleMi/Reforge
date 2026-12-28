use std::collections::BTreeMap;

use tree_sitter::Node;

use crate::model::FlowNodeKind;

use super::super::NODE_IDENTIFIER;
use super::super::model::NodeId;
use super::FunctionAnalyzer;
use super::resolution::resolve_function;
use super::types::{extract_simple_type_name, unwrap_result_or_option};
use super::{ResolvedCallSite, dedup, text, unwrap_parens};

pub(super) struct CombinatorSite<'a> {
    pub method_name: &'a str,
    pub receiver_sources: &'a [NodeId],
    pub receiver_type: Option<&'a str>,
    pub line: usize,
    pub call_ordinal: usize,
}

pub(super) fn find_node_by_span<'tree>(
    root: Node<'tree>,
    start: usize,
    end: usize,
    kind: &str,
) -> Option<Node<'tree>> {
    if root.start_byte() == start && root.end_byte() == end && root.kind() == kind {
        return Some(root);
    }
    let mut cursor = root.walk();
    for child in root.named_children(&mut cursor) {
        if child.start_byte() <= start
            && child.end_byte() >= end
            && let Some(found) = find_node_by_span(child, start, end, kind)
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn try_eval_combinator_method(
    analyzer: &mut FunctionAnalyzer<'_>,
    call: Node<'_>,
    site: &CombinatorSite<'_>,
) -> Option<Vec<NodeId>> {
    let arguments = call.child_by_field_name("arguments")?;
    let mut cursor = arguments.walk();
    let arg_nodes = arguments.named_children(&mut cursor).collect::<Vec<_>>();
    let item_type = site.receiver_type.and_then(unwrap_result_or_option);

    if arg_nodes.len() == 1 && is_single_arg_combinator(site.method_name) {
        return eval_single_arg_combinator(analyzer, unwrap_parens(arg_nodes[0]), site, item_type);
    }
    if arg_nodes.len() == 1
        && matches!(
            site.method_name,
            "unwrap_or_else" | "ok_or_else" | "with_context"
        )
    {
        let arg = unwrap_parens(arg_nodes[0]);
        if arg.kind() == "closure_expression" {
            let fallback = eval_closure_with_args(analyzer, arg, &[], &[]);
            let mut merged = site.receiver_sources.to_vec();
            if site.method_name == "unwrap_or_else" {
                merged.extend(fallback);
            }
            return Some(dedup(merged));
        }
    }
    if arg_nodes.len() == 2 && matches!(site.method_name, "fold" | "try_fold") {
        let closure = unwrap_parens(arg_nodes[1]);
        if closure.kind() == "closure_expression" {
            let init_sources = analyzer.eval_expr(arg_nodes[0]);
            let init_type = analyzer.infer_expr_type(arg_nodes[0]);
            return Some(eval_closure_with_args(
                analyzer,
                closure,
                &[init_sources, site.receiver_sources.to_vec()],
                &[init_type, item_type],
            ));
        }
    }
    None
}

fn eval_single_arg_combinator(
    analyzer: &mut FunctionAnalyzer<'_>,
    arg: Node<'_>,
    site: &CombinatorSite<'_>,
    item_type: Option<String>,
) -> Option<Vec<NodeId>> {
    let output = if arg.kind() == "closure_expression" {
        eval_closure_with_args(
            analyzer,
            arg,
            &[site.receiver_sources.to_vec()],
            &[item_type],
        )
    } else if matches!(arg.kind(), NODE_IDENTIFIER | "scoped_identifier") {
        eval_combinator_fn_ref(analyzer, arg, site)?
    } else {
        return None;
    };
    Some(project_combinator_output(
        site.method_name,
        site.receiver_sources,
        output,
    ))
}

fn eval_combinator_fn_ref(
    analyzer: &mut FunctionAnalyzer<'_>,
    arg: Node<'_>,
    site: &CombinatorSite<'_>,
) -> Option<Vec<NodeId>> {
    let raw_fn = text(arg, analyzer.file)?;
    let (target, target_index) = {
        let ctx = analyzer.resolve_context();
        resolve_function(&ctx, &raw_fn, 1)
    }?;
    let item_arg = analyzer.add_node(
        FlowNodeKind::Argument,
        arg.start_position().row + 1,
        "combinator argument",
        &format!("arg-{}-comb", site.call_ordinal),
    );
    analyzer.connect_sources(
        site.receiver_sources,
        item_arg,
        arg.start_position().row + 1,
        "combinator argument".into(),
    );
    let resolved = ResolvedCallSite {
        target,
        target_index,
        line: site.line,
        call_ordinal: site.call_ordinal,
    };
    Some(analyzer.record_resolved_call(&resolved, vec![item_arg]))
}

pub(super) fn eval_closure_with_args(
    analyzer: &mut FunctionAnalyzer<'_>,
    closure: Node<'_>,
    arg_sources: &[Vec<NodeId>],
    arg_types: &[Option<String>],
) -> Vec<NodeId> {
    let Some(body) = closure.child_by_field_name("body") else {
        return Vec::new();
    };
    let self_type = analyzer
        .enclosing_impl
        .as_ref()
        .map(|ctx| ctx.short_type.clone());
    analyzer.scopes.push(BTreeMap::new());
    analyzer.binding_types.push(BTreeMap::new());
    analyzer.local_closures.push(BTreeMap::new());
    if let Some(parameters) = closure.child_by_field_name("parameters") {
        let mut cursor = parameters.walk();
        for (index, param) in parameters.named_children(&mut cursor).enumerate() {
            let (pattern, annotated_type) = if param.kind() == "parameter" {
                let Some(pattern) = param.child_by_field_name("pattern") else {
                    continue;
                };
                let ty = param.child_by_field_name("type").and_then(|ty| {
                    extract_simple_type_name(ty, analyzer.file, self_type.as_deref())
                });
                (pattern, ty)
            } else {
                (param, None)
            };
            let sources = arg_sources.get(index).map(Vec::as_slice).unwrap_or(&[]);
            let inferred =
                annotated_type.or_else(|| arg_types.get(index).and_then(|ty| ty.clone()));
            analyzer.bind_pattern(pattern, sources, inferred.as_deref());
        }
    }
    let result = analyzer.eval_expr(body);
    analyzer.scopes.pop();
    analyzer.binding_types.pop();
    analyzer.local_closures.pop();
    result
}

fn is_single_arg_combinator(method_name: &str) -> bool {
    matches!(
        method_name,
        "map"
            | "and_then"
            | "filter"
            | "filter_map"
            | "flat_map"
            | "for_each"
            | "inspect"
            | "find"
            | "find_map"
            | "any"
            | "all"
            | "position"
            | "take_while"
            | "skip_while"
            | "partition"
            | "or_else"
            | "map_err"
            | "tap"
    )
}

fn project_combinator_output(
    method_name: &str,
    receiver_sources: &[NodeId],
    output: Vec<NodeId>,
) -> Vec<NodeId> {
    match method_name {
        "for_each" | "any" | "all" | "position" => Vec::new(),
        "filter" | "inspect" | "take_while" | "skip_while" | "tap" | "map_err" => {
            receiver_sources.to_vec()
        }
        "or_else" => {
            let mut merged = receiver_sources.to_vec();
            merged.extend(output);
            dedup(merged)
        }
        _ => output,
    }
}
