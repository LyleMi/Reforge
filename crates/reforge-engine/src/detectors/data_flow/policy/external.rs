use anyhow::{Context, Result};
use globset::Glob;

use crate::model::{FlowEdgeKind, FlowLocation, FlowNodeKind, FlowResolution};

use super::super::model::{CallTransition, ExternalCallSite, FlowEdge, FlowGraph, NodeId};

pub(super) fn is_external_sink(path: &str) -> bool {
    let path = path.trim();
    path.is_empty() || path == "*" || path == "external" || path.starts_with("external:")
}

pub(super) fn attach_external_sink_nodes(
    graph: &mut FlowGraph,
    language: &str,
    sink_path: &str,
    sink_symbol: &str,
) -> Result<Vec<NodeId>> {
    let symbol_glob = if sink_symbol
        .chars()
        .any(|ch| matches!(ch, '*' | '?' | '[' | '{'))
    {
        Some(
            Glob::new(sink_symbol)
                .with_context(|| format!("invalid external sink symbol pattern {sink_symbol:?}"))?
                .compile_matcher(),
        )
    } else {
        None
    };
    let matching_calls = graph
        .external_calls
        .iter()
        .filter(|call| {
            call.language == language
                && external_call_matches(call, sink_path, sink_symbol, symbol_glob.as_ref())
        })
        .cloned()
        .collect::<Vec<_>>();

    let mut sink_nodes = Vec::with_capacity(matching_calls.len());
    for call in matching_calls {
        let sink_id = format!(
            "flow:{}:{}:{}:external-sink-{}-{}",
            call.language, call.stable_path, call.caller_function, call.target, call.call_ordinal
        );
        let sink_node =
            if let Some(existing) = graph.nodes.iter().position(|node| node.id == sink_id) {
                existing
            } else {
                let id = graph.nodes.len();
                graph.nodes.push(FlowLocation {
                    id: sink_id,
                    kind: FlowNodeKind::Sink,
                    language: call.language.clone(),
                    path: call.caller_path.clone(),
                    line: call.line,
                    function: call.target.clone(),
                    module: call.caller_module.clone(),
                    name: call.target.clone(),
                });
                id
            };
        for &arg_node in &call.argument_nodes {
            graph.add_edge(FlowEdge {
                from: arg_node,
                to: sink_node,
                kind: FlowEdgeKind::SinkBinding,
                resolution: FlowResolution::Exact,
                path: call.caller_path.clone(),
                line: call.line,
                name: format!("call external sink {}", call.target),
                call_site: None,
                transition: CallTransition::None,
            });
        }
        sink_nodes.push(sink_node);
    }
    Ok(sink_nodes)
}

fn external_call_matches(
    call: &ExternalCallSite,
    sink_path: &str,
    sink_symbol: &str,
    symbol_glob: Option<&globset::GlobMatcher>,
) -> bool {
    let trimmed_path = sink_path.trim();
    if let Some(pkg) = trimmed_path.strip_prefix("external:") {
        let pkg = pkg.trim();
        let target = normalize_external_target(&call.target);
        if !pkg.is_empty()
            && target != pkg
            && !target.starts_with(&format!("{pkg}::"))
            && !target.starts_with(&format!("{pkg}."))
            && !target.starts_with(&format!("{pkg}/"))
        {
            return false;
        }
    }
    let candidates = [
        call.target.as_str(),
        normalize_external_target(&call.target),
        call.raw_target.as_str(),
        normalize_external_target(&call.raw_target),
    ];
    if let Some(glob) = symbol_glob {
        candidates.iter().any(|candidate| glob.is_match(candidate))
    } else {
        let expected = normalize_external_target(sink_symbol.trim());
        candidates.contains(&expected)
    }
}

fn normalize_external_target(target: &str) -> &str {
    let target = target.strip_prefix("::").unwrap_or(target);
    target.strip_prefix("node:").unwrap_or(target)
}
