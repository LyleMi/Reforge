use super::*;

pub(super) struct FanOutObservation {
    witness: ObservedPath,
    sink_count: usize,
    module_count: usize,
    branch_count: usize,
    paths: Vec<ObservedPath>,
}

pub(super) fn fan_out_observation(
    observed: &SourcePaths,
    graph: &FlowGraph,
    min_sinks: usize,
    min_modules: usize,
) -> Option<FanOutObservation> {
    let paths = eligible_paths(observed, graph);
    let sink_count = unique_sink_functions(&paths, graph);
    let module_count = unique_sink_modules(&paths, graph);
    if sink_count < min_sinks || module_count < min_modules {
        return None;
    }
    let witness = paths.iter().max_by(|left, right| {
        left.edges
            .len()
            .cmp(&right.edges.len())
            .then_with(|| graph.nodes[right.sink].id.cmp(&graph.nodes[left.sink].id))
    })?;
    Some(FanOutObservation {
        witness: witness.clone(),
        sink_count,
        module_count,
        branch_count: observed.branch_nodes.len(),
        paths,
    })
}

fn eligible_paths(observed: &SourcePaths, graph: &FlowGraph) -> Vec<ObservedPath> {
    observed
        .paths
        .iter()
        .filter(|path| function_hops(path, graph) > 0)
        .cloned()
        .collect()
}

fn unique_sink_functions(paths: &[ObservedPath], graph: &FlowGraph) -> usize {
    paths
        .iter()
        .map(|path| graph.nodes[path.sink].function.as_str())
        .collect::<BTreeSet<_>>()
        .len()
}

fn unique_sink_modules(paths: &[ObservedPath], graph: &FlowGraph) -> usize {
    paths
        .iter()
        .map(|path| graph.nodes[path.sink].module.as_str())
        .collect::<BTreeSet<_>>()
        .len()
}

pub(super) fn fan_out_detection(
    observation: FanOutObservation,
    graph: &FlowGraph,
    config: &DataFlowConfig,
    truncated_paths: usize,
) -> DetectedEvidence {
    let witness_path = &observation.witness;
    let paths = &observation.paths;
    let source = &graph.nodes[witness_path.source];
    let modules = observation.module_count;
    let max_steps = paths
        .iter()
        .map(|path| path.edges.len())
        .max()
        .unwrap_or_default();
    let metrics = fan_out_measurements(&observation, modules, max_steps, config);
    let related = sink_locations(paths, graph);
    graph.build_detection(FlowDetection {
        rule: Rule::FlowFanOut,
        source: witness_path.source,
        message: format!(
            "value {} fans out to {} independent sinks across {modules} modules",
            source.name, observation.sink_count
        ),
        metrics,
        related,
        witness: graph.build_witness(WitnessInput {
            policy: "observe:flow_fan_out".into(),
            source: witness_path.source,
            sink: witness_path.sink,
            edges: &witness_path.edges,
            conforming_path: None,
            truncated: truncated_paths > 0,
            limitations: truncation_limitations(truncated_paths),
        }),
    })
}

fn fan_out_measurements(
    observation: &FanOutObservation,
    modules: usize,
    max_steps: usize,
    config: &DataFlowConfig,
) -> Vec<DetectedMeasurement> {
    vec![
        DetectedMeasurement::threshold(
            MetricId::FlowSinkCount,
            observation.sink_count,
            config.min_sinks,
            "sinks",
        ),
        DetectedMeasurement::measurement(
            MetricId::FlowBranchCount,
            observation.branch_count,
            "branches",
        ),
        DetectedMeasurement::threshold(
            MetricId::FlowModuleCount,
            modules,
            config.min_modules,
            "modules",
        ),
        DetectedMeasurement::threshold(
            MetricId::FlowMaxPathSteps,
            max_steps,
            config.max_path_steps,
            "steps",
        ),
    ]
}

fn sink_locations(paths: &[ObservedPath], graph: &FlowGraph) -> Vec<RelatedLocation> {
    let mut related = paths
        .iter()
        .map(|path| {
            let sink = &graph.nodes[path.sink];
            RelatedLocation {
                path: sink.path.clone(),
                line: sink.line,
                name: Some(format!("sink: {}", sink.name)),
                entity_key: Some(sink.id.clone()),
            }
        })
        .collect::<Vec<_>>();
    related.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.line.cmp(&right.line))
    });
    related.dedup();
    related
}
