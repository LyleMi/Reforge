use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::Path;

use crate::model::{
    DetectedEvidence, DetectedMeasurement, FlowEdgeKind, FlowResolution, MetricId, RelatedLocation,
    Rule,
};
use crate::scan::config::DataFlowConfig;

use super::is_test_path;
use super::model::{CallTransition, FlowDetection, FlowGraph, NodeId, WitnessInput};

mod fan_out;
use fan_out::{fan_out_detection, fan_out_observation};

pub(super) struct ObserveResult {
    pub detections: Vec<DetectedEvidence>,
    pub truncated_paths: usize,
    pub evaluated_sources: usize,
}

#[derive(Debug, Clone)]
struct SearchState {
    node: NodeId,
    stack: Vec<u32>,
    function_hops: usize,
    module_hops: usize,
    transformations: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct MemoKey {
    node: NodeId,
    stack: Vec<u32>,
    function_hops: usize,
    module_hops: usize,
}

#[derive(Debug, Clone)]
struct ObservedPath {
    source: NodeId,
    sink: NodeId,
    edges: Vec<usize>,
    function_hops: usize,
    module_hops: usize,
    transformations: usize,
}

struct SourcePaths {
    paths: Vec<ObservedPath>,
    branch_nodes: BTreeSet<NodeId>,
    truncated: usize,
}

pub(super) fn evaluate(root: &Path, graph: &FlowGraph, config: &DataFlowConfig) -> ObserveResult {
    let outgoing = graph.outgoing_edges(true);
    let incoming = incoming_counts(root, graph);
    let call_site_ids = intern_call_sites(graph);
    let sources = graph
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(index, node)| {
            (node.kind == crate::model::FlowNodeKind::Parameter
                && node.name != "self"
                && incoming.get(&index).copied().unwrap_or_default() == 0)
                .then_some(node)
                .filter(|node| !is_test_path(root, Path::new(&node.path)))
                .map(|_| index)
        })
        .collect::<Vec<_>>();
    let total_sources = sources.len();
    let mut detections = Vec::new();
    let mut truncated_paths = 0;
    let mut remaining_budget = config.work_budget;
    let mut evaluated_sources = 0;

    let env = ObserveEnv {
        graph,
        outgoing: &outgoing,
        call_site_ids: &call_site_ids,
        config,
    };

    for (source_idx, source) in sources.into_iter().enumerate() {
        let sources_left = total_sources - source_idx;
        if remaining_budget == 0 {
            truncated_paths += sources_left;
            break;
        }
        let initial_slice = remaining_budget.div_ceil(sources_left);
        let mut source_budget = initial_slice;
        evaluated_sources += 1;
        let result = evaluate_source(&env, source, &mut source_budget);
        let spent = initial_slice - source_budget;
        remaining_budget = remaining_budget.saturating_sub(spent);
        truncated_paths += result.truncated;
        detections.extend(result.detections);
    }
    detections.sort_by(|left, right| left.semantic_anchor.cmp(&right.semantic_anchor));
    ObserveResult {
        detections,
        truncated_paths,
        evaluated_sources,
    }
}

fn intern_call_sites(graph: &FlowGraph) -> Vec<Option<u32>> {
    let mut interner = HashMap::<&str, u32>::new();
    let mut ids = Vec::with_capacity(graph.edges.len());
    for edge in &graph.edges {
        let id = edge.call_site.as_deref().map(|site| {
            let next_id = interner.len() as u32;
            *interner.entry(site).or_insert(next_id)
        });
        ids.push(id);
    }
    ids
}

struct ObserveEnv<'a> {
    graph: &'a FlowGraph,
    outgoing: &'a BTreeMap<NodeId, Vec<usize>>,
    call_site_ids: &'a [Option<u32>],
    config: &'a DataFlowConfig,
}

struct SourceEvaluation {
    detections: Vec<DetectedEvidence>,
    truncated: usize,
}

fn evaluate_source(
    env: &ObserveEnv<'_>,
    source: NodeId,
    source_budget: &mut usize,
) -> SourceEvaluation {
    let mut search = PathSearch {
        graph: env.graph,
        source,
        outgoing: env.outgoing,
        call_site_ids: env.call_site_ids,
        max_steps: env.config.max_path_steps,
        max_paths: env.config.max_paths_per_source,
        max_function_hops: env.config.max_function_hops,
        max_module_hops: env.config.max_module_hops,
        max_sinks: env.config.max_sinks_per_source,
        budget: source_budget,
    };
    let observed = enumerate_paths(&mut search);
    let mut detections = observed
        .paths
        .iter()
        .filter(|path| excessive_relay(path, env.config))
        .max_by(|left, right| relay_key(left, env.graph).cmp(&relay_key(right, env.graph)))
        .map(|path| relay_detection(path, env.graph, env.config, observed.truncated))
        .into_iter()
        .collect::<Vec<_>>();
    if let Some(fan_out) = fan_out_observation(
        &observed,
        env.graph,
        env.config.min_sinks,
        env.config.min_modules,
    ) {
        detections.push(fan_out_detection(
            fan_out,
            env.graph,
            env.config,
            observed.truncated,
        ));
    }
    SourceEvaluation {
        detections,
        truncated: observed.truncated,
    }
}

fn incoming_counts(root: &Path, graph: &FlowGraph) -> BTreeMap<NodeId, usize> {
    let mut incoming = BTreeMap::new();
    for edge in &graph.edges {
        if edge.resolution == FlowResolution::Exact
            && !is_test_path(root, Path::new(&edge.path))
            && !is_test_path(root, Path::new(&graph.nodes[edge.from].path))
        {
            *incoming.entry(edge.to).or_insert(0) += 1;
        }
    }
    incoming
}

struct PathSearch<'a> {
    graph: &'a FlowGraph,
    source: NodeId,
    outgoing: &'a BTreeMap<NodeId, Vec<usize>>,
    call_site_ids: &'a [Option<u32>],
    max_steps: usize,
    max_paths: usize,
    max_function_hops: usize,
    max_module_hops: usize,
    max_sinks: usize,
    budget: &'a mut usize,
}

struct PathAccumulator<'a> {
    queue: VecDeque<(SearchState, Vec<usize>)>,
    visited: HashMap<MemoKey, usize>,
    paths: Vec<ObservedPath>,
    seen_sink_functions: BTreeSet<&'a str>,
    branch_nodes: BTreeSet<NodeId>,
    truncated: usize,
}

fn enumerate_paths(search: &mut PathSearch<'_>) -> SourcePaths {
    let start = SearchState {
        node: search.source,
        stack: Vec::new(),
        function_hops: 0,
        module_hops: 0,
        transformations: 0,
    };
    let mut visited = HashMap::new();
    visited.insert(
        MemoKey {
            node: search.source,
            stack: Vec::new(),
            function_hops: 0,
            module_hops: 0,
        },
        0,
    );
    let mut accumulator = PathAccumulator {
        queue: VecDeque::from([(start, Vec::new())]),
        visited,
        paths: Vec::new(),
        seen_sink_functions: BTreeSet::new(),
        branch_nodes: BTreeSet::new(),
        truncated: 0,
    };
    while let Some((state, path)) = accumulator.queue.pop_front() {
        if !visit_search_state(search, &mut accumulator, state, path) {
            break;
        }
    }
    SourcePaths {
        paths: accumulator.paths,
        branch_nodes: accumulator.branch_nodes,
        truncated: accumulator.truncated,
    }
}

fn visit_search_state<'a>(
    search: &mut PathSearch<'a>,
    accumulator: &mut PathAccumulator<'a>,
    state: SearchState,
    path: Vec<usize>,
) -> bool {
    if *search.budget == 0 {
        accumulator.truncated += 1 + accumulator.queue.len();
        return false;
    }
    *search.budget -= 1;
    let edges = search
        .outgoing
        .get(&state.node)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut feasible_edges = 0usize;
    let transform_cap = search.max_function_hops.saturating_add(1);
    for &edge_index in edges {
        let Some(next_state) = try_advance_state(search, &state, &path, edge_index) else {
            continue;
        };
        feasible_edges += 1;
        if path.len() >= search.max_steps
            || next_state.function_hops > search.max_function_hops
            || next_state.module_hops > search.max_module_hops
        {
            accumulator.truncated += 1;
            continue;
        }
        let capped_transforms = next_state.transformations.min(transform_cap);
        let key = MemoKey {
            node: next_state.node,
            stack: next_state.stack.clone(),
            function_hops: next_state.function_hops,
            module_hops: next_state.module_hops,
        };
        if accumulator
            .visited
            .get(&key)
            .is_some_and(|&best| best <= capped_transforms)
        {
            continue;
        }
        accumulator.visited.insert(key, capped_transforms);
        let mut next_path = path.clone();
        next_path.push(edge_index);
        accumulator.queue.push_back((next_state, next_path));
    }

    if feasible_edges > 1 {
        accumulator.branch_nodes.insert(state.node);
    }
    if feasible_edges == 0 {
        let full = record_terminal(search, &state, path, accumulator);
        accumulator.truncated += usize::from(full) * accumulator.queue.len();
        return !full;
    }
    true
}

fn try_advance_state(
    search: &PathSearch<'_>,
    state: &SearchState,
    path: &[usize],
    edge_index: usize,
) -> Option<SearchState> {
    let edge = &search.graph.edges[edge_index];
    if edge.to == search.source
        || path
            .iter()
            .any(|index| search.graph.edges[*index].to == edge.to)
    {
        return None;
    }
    let mut stack = state.stack.clone();
    match edge.transition {
        CallTransition::None => {}
        CallTransition::Enter => stack.push(search.call_site_ids[edge_index].unwrap_or(u32::MAX)),
        CallTransition::Return => {
            let call_site = search.call_site_ids[edge_index]?;
            (stack.last().copied() == Some(call_site)).then_some(())?;
            stack.pop();
        }
    }
    let added_fn = usize::from(edge.kind == FlowEdgeKind::ArgumentToParameter);
    let added_mod = usize::from(search.graph.is_module_hop(edge_index));
    let added_transform = usize::from(matches!(
        edge.kind,
        FlowEdgeKind::Transformation | FlowEdgeKind::Mutation | FlowEdgeKind::Construction
    ));
    Some(SearchState {
        node: edge.to,
        stack,
        function_hops: state.function_hops + added_fn,
        module_hops: state.module_hops + added_mod,
        transformations: state.transformations + added_transform,
    })
}

fn record_terminal<'a>(
    search: &PathSearch<'a>,
    state: &SearchState,
    edges: Vec<usize>,
    accumulator: &mut PathAccumulator<'a>,
) -> bool {
    if state.node == search.source {
        return false;
    }
    accumulator.paths.push(ObservedPath {
        source: search.source,
        sink: state.node,
        edges,
        function_hops: state.function_hops,
        module_hops: state.module_hops,
        transformations: state.transformations,
    });
    accumulator
        .seen_sink_functions
        .insert(search.graph.nodes[state.node].function.as_str());
    accumulator.paths.len() >= search.max_paths
        || accumulator.seen_sink_functions.len() >= search.max_sinks
}

fn excessive_relay(path: &ObservedPath, config: &DataFlowConfig) -> bool {
    path.function_hops >= config.min_function_hops
        && path.module_hops >= config.min_module_hops
        && relay_ratio_percent(path) >= config.min_relay_percent
}

fn relay_key(path: &ObservedPath, graph: &FlowGraph) -> (usize, usize, usize, String) {
    (
        path.function_hops,
        path.module_hops,
        path.edges.len(),
        graph.nodes[path.sink].id.clone(),
    )
}

fn truncation_limitations(truncated_paths: usize) -> Vec<String> {
    if truncated_paths == 0 {
        Vec::new()
    } else {
        vec![format!(
            "{truncated_paths} additional path(s) from this source were truncated by search limits"
        )]
    }
}

fn relay_detection(
    path: &ObservedPath,
    graph: &FlowGraph,
    config: &DataFlowConfig,
    truncated_paths: usize,
) -> DetectedEvidence {
    let function_hops = path.function_hops;
    let module_hops = path.module_hops;
    let relay_ratio = relay_ratio_percent(path);
    let source = &graph.nodes[path.source];
    let sink = &graph.nodes[path.sink];
    let metrics = vec![
        DetectedMeasurement::threshold(
            MetricId::FlowPathSteps,
            path.edges.len(),
            config.max_path_steps,
            "steps",
        ),
        DetectedMeasurement::threshold(
            MetricId::FlowFunctionHops,
            function_hops,
            config.min_function_hops,
            "functions",
        ),
        DetectedMeasurement::threshold(
            MetricId::FlowModuleHops,
            module_hops,
            config.min_module_hops,
            "modules",
        ),
        DetectedMeasurement::threshold(
            MetricId::FlowRelayRatioPercent,
            relay_ratio,
            config.min_relay_percent,
            "percent",
        ),
    ];
    graph.build_detection(FlowDetection {
        rule: Rule::ExcessiveRelay,
        source: path.source,
        message: format!(
            "value {} is relayed across {function_hops} functions and {module_hops} modules before reaching {}",
            source.name, sink.function
        ),
        metrics,
        related: related_locations(path, graph),
        witness: graph.build_witness(WitnessInput {
            policy: "observe:excessive_relay".into(),
            source: path.source,
            sink: path.sink,
            edges: &path.edges,
            conforming_path: None,
            truncated: truncated_paths > 0,
            limitations: truncation_limitations(truncated_paths),
        }),
    })
}

fn related_locations(path: &ObservedPath, graph: &FlowGraph) -> Vec<RelatedLocation> {
    let mut locations = vec![RelatedLocation {
        path: graph.nodes[path.source].path.clone(),
        line: graph.nodes[path.source].line,
        name: Some(format!("source: {}", graph.nodes[path.source].name)),
        entity_key: Some(graph.nodes[path.source].id.clone()),
    }];
    locations.extend(path.edges.iter().map(|index| {
        let edge = &graph.edges[*index];
        RelatedLocation {
            path: graph.nodes[edge.to].path.clone(),
            line: graph.nodes[edge.to].line,
            name: Some(edge.name.clone()),
            entity_key: Some(graph.nodes[edge.to].id.clone()),
        }
    }));
    locations
}

fn function_hops(path: &ObservedPath, _graph: &FlowGraph) -> usize {
    path.function_hops
}

fn relay_ratio_percent(path: &ObservedPath) -> usize {
    let hops = path.function_hops;
    if hops == 0 {
        return 0;
    }
    hops.saturating_sub(path.transformations.min(hops)) * 100 / hops
}

#[cfg(test)]
mod tests;
