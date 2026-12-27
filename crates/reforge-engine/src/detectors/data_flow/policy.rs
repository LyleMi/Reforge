use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use globset::{Glob, GlobSet, GlobSetBuilder};

use crate::model::{
    DetectedEvidence, DetectedMeasurement, FlowLocation, MetricId, RelatedLocation, Rule,
};
use crate::scan::config::DataFlowBoundaryConfig;

use super::compose::{ExactPath, PathQuery, shortest_bypass_path, shortest_conforming_path};
use super::model::{FlowGraph, NodeId, WitnessInput};

pub(super) struct PolicyResult {
    pub detections: Vec<DetectedEvidence>,
    pub truncated_paths: usize,
    pub protected_sources: usize,
}

struct EffectiveBoundary<'a> {
    config: &'a DataFlowBoundaryConfig,
    protected: PathSet,
    adapters: PathSet,
    exempt: PathSet,
    sinks: Vec<usize>,
}

struct BoundarySearchResult {
    bypasses: Vec<ExactPath>,
    conforming_path: Option<ExactPath>,
    truncated_paths: usize,
}

pub(super) fn evaluate_policies(
    root: &Path,
    graph: &FlowGraph,
    policies: &[DataFlowBoundaryConfig],
    max_hops: usize,
    work_budget: usize,
) -> Result<PolicyResult> {
    let policies = policies
        .iter()
        .map(|config| EffectiveBoundary::new(root, graph, config))
        .collect::<Result<Vec<_>>>()?;
    let mut detections = Vec::new();
    let mut truncated_paths = 0;
    let mut protected_sources = 0;
    let mut remaining_budget = work_budget;

    for policy in policies {
        let (mut policy_detections, truncated, sources) =
            evaluate_boundary(&policy, graph, max_hops, &mut remaining_budget);
        detections.append(&mut policy_detections);
        truncated_paths += truncated;
        protected_sources += sources;
    }
    detections.sort_by(|left, right| left.semantic_anchor.cmp(&right.semantic_anchor));
    Ok(PolicyResult {
        detections,
        truncated_paths,
        protected_sources,
    })
}

struct BoundarySearchContext<'a> {
    policy: &'a EffectiveBoundary<'a>,
    graph: &'a FlowGraph,
    outgoing: &'a BTreeMap<NodeId, Vec<usize>>,
    max_hops: usize,
}

struct BypassReportContext<'a> {
    graph: &'a FlowGraph,
    policy: &'a DataFlowBoundaryConfig,
    conforming_path: Option<Vec<RelatedLocation>>,
    bypass_count: usize,
}

struct PathMetricValues {
    module_hops: usize,
    call_edges: usize,
    path_steps: usize,
    unresolved_edges: usize,
    has_conforming_path: bool,
    bypass_count: usize,
}

fn evaluate_boundary(
    policy: &EffectiveBoundary<'_>,
    graph: &FlowGraph,
    max_hops: usize,
    remaining_budget: &mut usize,
) -> (Vec<DetectedEvidence>, usize, usize) {
    let sources = policy_sources(policy, graph);
    let source_count = sources.len();
    let sinks = policy_sinks(policy, graph);
    let outgoing = graph.outgoing_edges(false);
    let ctx = BoundarySearchContext {
        policy,
        graph,
        outgoing: &outgoing,
        max_hops,
    };
    let mut search = search_boundary_paths(&ctx, &sources, &sinks, remaining_budget);
    search.bypasses.sort_by(|left, right| {
        graph.nodes[left.source]
            .id
            .cmp(&graph.nodes[right.source].id)
            .then_with(|| graph.nodes[left.sink].id.cmp(&graph.nodes[right.sink].id))
            .then_with(|| left.edges.len().cmp(&right.edges.len()))
    });
    search
        .bypasses
        .dedup_by(|left, right| left.source == right.source && left.sink == right.sink);
    (
        detections_for_bypasses(&ctx, &search.bypasses, search.conforming_path.as_ref()),
        search.truncated_paths,
        source_count,
    )
}

fn policy_sources(policy: &EffectiveBoundary<'_>, graph: &FlowGraph) -> Vec<usize> {
    graph
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(index, node)| {
            (policy.protected.matches(&node.path)
                && !policy.exempt.matches(&node.path)
                && node.language == policy.config.language
                && node.kind == crate::model::FlowNodeKind::Parameter)
                .then_some(index)
        })
        .collect()
}

fn policy_sinks(policy: &EffectiveBoundary<'_>, graph: &FlowGraph) -> Vec<usize> {
    let mut sinks = policy.sinks.clone();
    sinks.retain(|sink| !policy.exempt.matches(&graph.nodes[*sink].path));
    sinks.sort_unstable();
    sinks.dedup();
    sinks
}

fn search_boundary_paths(
    ctx: &BoundarySearchContext<'_>,
    sources: &[usize],
    sinks: &[usize],
    remaining_budget: &mut usize,
) -> BoundarySearchResult {
    let (bypasses, mut truncated_paths) = find_bypass_paths(ctx, sources, sinks, remaining_budget);
    let conforming_path = if !bypasses.is_empty() && *remaining_budget > 0 {
        let (conforming, truncated) = find_conforming_path(ctx, sources, sinks, remaining_budget);
        truncated_paths += truncated;
        conforming
    } else {
        None
    };
    BoundarySearchResult {
        bypasses,
        conforming_path,
        truncated_paths,
    }
}

fn find_bypass_paths(
    ctx: &BoundarySearchContext<'_>,
    sources: &[usize],
    sinks: &[usize],
    remaining_budget: &mut usize,
) -> (Vec<ExactPath>, usize) {
    let is_adapter = |node: NodeId| ctx.policy.adapters.matches(&ctx.graph.nodes[node].path);
    let mut bypasses = Vec::new();
    let mut truncated_paths = 0;
    for (source_pos, &source) in sources.iter().enumerate() {
        for (sink_pos, &sink) in sinks.iter().enumerate() {
            if *remaining_budget == 0 {
                let remaining_sinks = sinks.len() - sink_pos;
                let remaining_sources = sources.len() - source_pos - 1;
                truncated_paths += remaining_sinks + remaining_sources * sinks.len();
                return (bypasses, truncated_paths);
            }
            let query = PathQuery {
                graph: ctx.graph,
                outgoing: ctx.outgoing,
                source,
                sink,
                max_hops: ctx.max_hops,
            };
            let (path, truncated) = shortest_bypass_path(&query, remaining_budget, is_adapter);
            truncated_paths += truncated;
            if let Some(path) = path {
                bypasses.push(path);
            }
        }
    }
    (bypasses, truncated_paths)
}

fn find_conforming_path(
    ctx: &BoundarySearchContext<'_>,
    sources: &[usize],
    sinks: &[usize],
    remaining_budget: &mut usize,
) -> (Option<ExactPath>, usize) {
    let is_adapter = |node: NodeId| ctx.policy.adapters.matches(&ctx.graph.nodes[node].path);
    let mut best: Option<ExactPath> = None;
    let mut truncated_paths = 0;
    for &source in sources {
        for &sink in sinks {
            if *remaining_budget == 0 {
                return (best, truncated_paths + 1);
            }
            let query = PathQuery {
                graph: ctx.graph,
                outgoing: ctx.outgoing,
                source,
                sink,
                max_hops: ctx.max_hops,
            };
            let (path, truncated) = shortest_conforming_path(&query, remaining_budget, is_adapter);
            truncated_paths += truncated;
            if let Some(path) = path
                && best
                    .as_ref()
                    .is_none_or(|current| path.edges.len() < current.edges.len())
            {
                best = Some(path);
            }
        }
    }
    (best, truncated_paths)
}

fn detections_for_bypasses(
    ctx: &BoundarySearchContext<'_>,
    bypasses: &[ExactPath],
    conforming: Option<&ExactPath>,
) -> Vec<DetectedEvidence> {
    let report = BypassReportContext {
        graph: ctx.graph,
        policy: ctx.policy.config,
        conforming_path: conforming.map(|path| related_locations(path, ctx.graph)),
        bypass_count: bypasses.len(),
    };
    bypasses
        .iter()
        .map(|path| {
            let unresolved = ctx
                .graph
                .unresolved_edges_for_source(path.source, ctx.outgoing);
            detection_for_path(path, &report, unresolved)
        })
        .collect()
}

impl EffectiveBoundary<'_> {
    fn new<'a>(
        root: &Path,
        graph: &FlowGraph,
        config: &'a DataFlowBoundaryConfig,
    ) -> Result<EffectiveBoundary<'a>> {
        let mut sinks = Vec::new();
        for sink in &config.sinks {
            let matches = graph
                .functions
                .iter()
                .filter(|function| function.public)
                .filter(|function| function.symbol == sink.symbol)
                .filter(|function| {
                    let location = &graph.nodes[function.return_node];
                    location.language == config.language
                        && path_matches(root, &location.path, &sink.path)
                })
                .collect::<Vec<_>>();
            if matches.len() != 1 {
                anyhow::bail!(
                    "dataflow policy {:?} sink {}#{} matched {} public source symbols; expected exactly one",
                    config.name,
                    sink.path,
                    sink.symbol,
                    matches.len()
                );
            }
            sinks.extend(matches[0].parameter_nodes.iter().copied());
        }
        Ok(EffectiveBoundary {
            config,
            protected: PathSet::new(root, &config.protected_paths)?,
            adapters: PathSet::new(root, &config.adapter_paths)?,
            exempt: PathSet::new(root, &config.exempt_paths)?,
            sinks,
        })
    }
}

fn path_matches(root: &Path, actual: &str, configured: &str) -> bool {
    let root = normalize(&root.to_string_lossy());
    strip_root_relative(&root, actual) == normalize(configured).trim_start_matches('/')
}

fn strip_root_relative(root: &str, path: &str) -> String {
    let normalized = normalize(path);
    normalized
        .strip_prefix(root)
        .unwrap_or(&normalized)
        .trim_start_matches('/')
        .to_string()
}

struct PathSet {
    root: String,
    patterns: GlobSet,
    empty: bool,
}

impl PathSet {
    fn new(root: &Path, patterns: &[String]) -> Result<Self> {
        let mut builder = GlobSetBuilder::new();
        for pattern in patterns {
            let normalized = normalize(pattern);
            builder.add(
                Glob::new(&normalized).with_context(|| format!("invalid path glob {pattern:?}"))?,
            );
            if !normalized
                .chars()
                .any(|ch| matches!(ch, '*' | '?' | '[' | '{'))
            {
                builder.add(Glob::new(&format!(
                    "{}/**",
                    normalized.trim_end_matches('/')
                ))?);
            }
        }
        Ok(Self {
            root: normalize(&root.to_string_lossy()),
            patterns: builder.build()?,
            empty: patterns.is_empty(),
        })
    }

    fn matches(&self, path: &str) -> bool {
        !self.empty
            && self
                .patterns
                .is_match(strip_root_relative(&self.root, path))
    }
}

fn detection_for_path(
    path: &ExactPath,
    report: &BypassReportContext<'_>,
    unresolved_edges: usize,
) -> DetectedEvidence {
    let source = &report.graph.nodes[path.source];
    let sink = &report.graph.nodes[path.sink];
    let witness = report.graph.build_witness(WitnessInput {
        policy: report.policy.name.clone(),
        source: path.source,
        sink: path.sink,
        edges: &path.edges,
        conforming_path: report.conforming_path.clone(),
        truncated: false,
        limitations: Vec::new(),
    });
    let metrics = path_measurements(&PathMetricValues {
        module_hops: witness.module_hops,
        call_edges: witness.call_edges,
        path_steps: path.edges.len(),
        unresolved_edges,
        has_conforming_path: witness.conforming_path.is_some(),
        bypass_count: report.bypass_count,
    });
    report.graph.build_detection(super::model::FlowDetection {
        rule: Rule::AdapterFlowBypass,
        source: path.source,
        message: format!(
            "value {} reaches {} without crossing adapter policy {:?}",
            source.name, sink.function, report.policy.name
        ),
        metrics,
        related: related_locations(path, report.graph),
        witness,
    })
}

fn path_measurements(values: &PathMetricValues) -> Vec<DetectedMeasurement> {
    vec![
        DetectedMeasurement::measurement(
            MetricId::FlowModuleHops,
            values.module_hops,
            "module transitions",
        ),
        DetectedMeasurement::measurement(MetricId::FlowCallEdges, values.call_edges, "call edges"),
        DetectedMeasurement::measurement(MetricId::FlowPathSteps, values.path_steps, "steps"),
        DetectedMeasurement::measurement(
            MetricId::FlowUnresolvedEdges,
            values.unresolved_edges,
            "edges",
        ),
        DetectedMeasurement::measurement(
            MetricId::FlowPolicyConformingPaths,
            usize::from(values.has_conforming_path),
            "paths",
        ),
        DetectedMeasurement::measurement(
            MetricId::FlowPolicyBypassPaths,
            values.bypass_count,
            "paths",
        ),
    ]
}

fn related_locations(path: &ExactPath, graph: &FlowGraph) -> Vec<RelatedLocation> {
    let mut locations = vec![location(&graph.nodes[path.source], "source")];
    for edge_index in &path.edges {
        let edge = &graph.edges[*edge_index];
        locations.push(location(&graph.nodes[edge.to], &edge.name));
    }
    locations
}

fn location(node: &FlowLocation, step: &str) -> RelatedLocation {
    RelatedLocation {
        path: node.path.clone(),
        line: node.line,
        name: Some(format!("{step}: {}", node.name)),
        entity_key: Some(node.id.clone()),
    }
}

fn normalize(path: &str) -> String {
    crate::pathing::normalize_path_text(path)
        .trim_start_matches("./")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_sets_match_display_paths_without_windows_verbatim_prefixes() -> Result<()> {
        let paths = PathSet::new(
            Path::new(r"\\?\C:\project"),
            &["src/application".to_string()],
        )?;

        assert!(paths.matches("C:/project/src/application/mod.rs"));
        assert!(!paths.matches("C:/project/src/transport.rs"));
        Ok(())
    }
}
