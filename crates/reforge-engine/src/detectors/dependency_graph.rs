use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::evidence_analysis::DetectedEvidenceInput;
use crate::model::{
    DependencyGraphEdge, DependencyGraphNode, DependencyGraphSnapshot, DetectedEvidence,
    DetectedMeasurement, MetricId, RelatedLocation, Rule,
};

use super::similarity::SourceFile;

#[path = "dependency_graph_algorithms.rs"]
mod algorithms;
mod resolution;
mod resolution_csharp;
mod resolution_js_py;
mod resolution_lean;
mod resolution_rust;

use algorithms::*;
use resolution::build_dependency_graph;

const MIN_HUB_FILES: usize = 8;
const MIN_HUB_DEGREE: usize = 6;
const MIN_BUTTERFLY_FAN_OUT: usize = 3;
const MIN_TRANSITIVE_REACH: usize = MIN_HUB_DEGREE * 2;
const MIN_DEPENDENCY_DEPTH: usize = 4;
const HUB_OUTLIER_MULTIPLIER: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
struct GraphNode {
    path: String,
    edges: BTreeSet<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct DependencyGraph {
    nodes: BTreeMap<String, GraphNode>,
}

impl DependencyGraph {
    fn add_node(&mut self, path: String) {
        self.nodes.entry(path.clone()).or_insert(GraphNode {
            path,
            edges: BTreeSet::new(),
        });
    }

    fn add_edge(&mut self, from: String, to: String) {
        if from == to {
            return;
        }

        self.add_node(from.clone());
        self.add_node(to.clone());
        if let Some(node) = self.nodes.get_mut(&from) {
            node.edges.insert(to);
        }
    }

    fn snapshot(&self) -> DependencyGraphSnapshot {
        let fan_in = fan_in_counts(self);
        let mut nodes = self
            .nodes
            .values()
            .map(|node| DependencyGraphNode {
                path: node.path.clone(),
                fan_in: fan_in.get(&node.path).copied().unwrap_or(0),
                fan_out: node.edges.len(),
            })
            .collect::<Vec<_>>();
        nodes.sort_by(|left, right| left.path.cmp(&right.path));

        let mut edges = self
            .nodes
            .values()
            .flat_map(|node| {
                node.edges.iter().map(|target| DependencyGraphEdge {
                    from: node.path.clone(),
                    to: target.clone(),
                })
            })
            .collect::<Vec<_>>();
        edges.sort_by(|left, right| {
            left.from
                .cmp(&right.from)
                .then_with(|| left.to.cmp(&right.to))
        });

        DependencyGraphSnapshot { nodes, edges }
    }
}

#[cfg(test)]
pub(crate) fn scan_dependency_graph(sources: &[SourceFile], root: &Path) -> Vec<DetectedEvidence> {
    scan_dependency_graph_report(sources, root).detections
}

pub(crate) fn scan_dependency_graph_report(
    sources: &[SourceFile],
    root: &Path,
) -> DependencyGraphScan {
    let (graph, unresolved_by_file) = build_dependency_graph(sources, root);
    let unresolved_edges = unresolved_by_file.values().sum();
    let mut detections = dependency_cycle_detections(&graph);
    detections.extend(dependency_hub_detections(&graph));
    DependencyGraphScan {
        snapshot: graph.snapshot(),
        detections,
        unresolved_edges,
        unresolved_by_file,
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct DependencyGraphScan {
    pub snapshot: DependencyGraphSnapshot,
    pub detections: Vec<DetectedEvidence>,
    pub unresolved_edges: usize,
    pub unresolved_by_file: BTreeMap<String, usize>,
}

fn dependency_cycle_detections(graph: &DependencyGraph) -> Vec<DetectedEvidence> {
    strongly_connected_components(graph)
        .into_iter()
        .filter(|component| component.len() > 1)
        .map(|mut component| {
            component.sort();
            let primary_path = component[0].clone();
            let cycle_edges = internal_edge_count(graph, &component);
            let cycle_density = edge_density_percent(cycle_edges, component.len());
            let related_locations = component
                .iter()
                .map(|path| RelatedLocation {
                    path: path.clone(),
                    line: 1,
                    name: Some("cycle member".to_string()),
                    entity_key: None,
                })
                .collect::<Vec<_>>();

            DetectedEvidence::from(
                DetectedEvidenceInput::new(
                    Rule::DependencyCycle,
                    primary_path,
                    Some(1),
                    format!(
                        "dependency cycle spans {} source files with {cycle_edges} internal dependency edges",
                        related_locations.len(),
                    ),
                    vec![
                        DetectedMeasurement::threshold(
                            MetricId::DependencyCycleFiles,
                            related_locations.len(),
                            2,
                            "files",
                        ),
                        DetectedMeasurement::threshold(
                            MetricId::DependencyCycleEdges,
                            cycle_edges,
                            related_locations.len(),
                            "internal edges",
                        ),
                        DetectedMeasurement::measurement(
                            MetricId::DependencyCycleDensityPercent,
                            cycle_density,
                            "percent",
                        ),
                    ],
                )
                .with_related_locations(related_locations)
                .with_group_subject(),
            )
        })
        .collect()
}

fn dependency_hub_detections(graph: &DependencyGraph) -> Vec<DetectedEvidence> {
    if graph.nodes.len() < MIN_HUB_FILES {
        return Vec::new();
    }

    let context = HubContext::new(graph);
    graph
        .nodes
        .values()
        .filter(|node| !is_module_root_node(node))
        .filter_map(|node| dependency_hub_detection(graph, node, &context))
        .collect()
}

fn is_rust_composition_root(path: &str) -> bool {
    matches!(
        Path::new(path).file_name().and_then(|name| name.to_str()),
        Some("mod.rs" | "lib.rs" | "main.rs")
    )
}

fn is_js_py_index_file(path: &str) -> bool {
    matches!(
        Path::new(path).file_name().and_then(|name| name.to_str()),
        Some(
            "__init__.py"
                | "index.js"
                | "index.jsx"
                | "index.mjs"
                | "index.cjs"
                | "index.ts"
                | "index.tsx"
                | "index.mts"
                | "index.cts"
        )
    )
}

fn is_module_root_node(node: &GraphNode) -> bool {
    if is_rust_composition_root(&node.path) {
        return true;
    }
    if let Some(stem) = node
        .path
        .strip_suffix(".rs")
        .or_else(|| node.path.strip_suffix(".lean"))
    {
        let child_prefix = format!("{stem}/");
        return node
            .edges
            .iter()
            .any(|target| target.starts_with(&child_prefix));
    }
    if is_js_py_index_file(&node.path) {
        let dir_prefix = node
            .path
            .rsplit_once('/')
            .map(|(dir, _)| format!("{dir}/"))
            .unwrap_or_default();
        return if dir_prefix.is_empty() {
            !node.edges.is_empty()
        } else {
            node.edges
                .iter()
                .any(|target| target.starts_with(&dir_prefix))
        };
    }
    false
}

struct HubContext {
    fan_in: BTreeMap<String, usize>,
    reverse_edges: BTreeMap<String, BTreeSet<String>>,
    dependency_depths: BTreeMap<String, usize>,
    fan_out_baseline: usize,
    fan_in_baseline: usize,
}

impl HubContext {
    fn new(graph: &DependencyGraph) -> Self {
        let fan_in = fan_in_counts(graph);
        let reverse_edges = reverse_edges(graph);
        let dependency_depths = dependency_depths(graph);
        let fan_out_values = graph
            .nodes
            .values()
            .map(|node| node.edges.len())
            .collect::<Vec<_>>();
        let fan_in_values = graph
            .nodes
            .keys()
            .map(|path| fan_in.get(path).copied().unwrap_or(0))
            .collect::<Vec<_>>();
        let fan_out_baseline = percentile(&fan_out_values, 0.75);
        let fan_in_baseline = percentile(&fan_in_values, 0.75);

        Self {
            fan_in,
            reverse_edges,
            dependency_depths,
            fan_out_baseline,
            fan_in_baseline,
        }
    }
}

fn dependency_hub_detection(
    graph: &DependencyGraph,
    node: &GraphNode,
    context: &HubContext,
) -> Option<DetectedEvidence> {
    let fan_out = node.edges.len();
    let fan_in = context.fan_in.get(&node.path).copied().unwrap_or(0);
    if !is_dependency_hub(fan_in, fan_out, context) {
        return None;
    }

    let transitive_fan_out = reachable_count(graph, &node.path);
    let transitive_fan_in = reverse_reachable_count(&context.reverse_edges, &node.path);
    let dependency_depth = context
        .dependency_depths
        .get(&node.path)
        .copied()
        .unwrap_or(0);

    Some(DetectedEvidence::from(
        DetectedEvidenceInput::new(
            Rule::DependencyHub,
            node.path.clone(),
            Some(1),
            dependency_hub_message(
                fan_in,
                fan_out,
                transitive_fan_in,
                transitive_fan_out,
                dependency_depth,
            ),
            dependency_hub_metrics(
                fan_in,
                fan_out,
                transitive_fan_in,
                transitive_fan_out,
                dependency_depth,
            ),
        )
        .with_file_subject(),
    ))
}

fn is_dependency_hub(fan_in: usize, fan_out: usize, context: &HubContext) -> bool {
    is_hub_degree(fan_out, context.fan_out_baseline)
        || (fan_out >= MIN_BUTTERFLY_FAN_OUT && is_hub_degree(fan_in, context.fan_in_baseline))
}

fn dependency_hub_metrics(
    fan_in: usize,
    fan_out: usize,
    transitive_fan_in: usize,
    transitive_fan_out: usize,
    dependency_depth: usize,
) -> Vec<DetectedMeasurement> {
    let mut metrics = Vec::new();
    push_direct_coupling_metrics(&mut metrics, fan_in, fan_out);
    push_transitive_coupling_metrics(
        &mut metrics,
        fan_in,
        fan_out,
        transitive_fan_in,
        transitive_fan_out,
    );
    if dependency_depth > 1 {
        metrics.push(DetectedMeasurement::threshold(
            MetricId::DependencyDepth,
            dependency_depth,
            MIN_DEPENDENCY_DEPTH,
            "edges",
        ));
    }
    metrics.push(DetectedMeasurement::measurement(
        MetricId::DependencyInstabilityPercent,
        instability_percent(fan_in, fan_out),
        "percent",
    ));
    metrics
}

fn push_direct_coupling_metrics(
    metrics: &mut Vec<DetectedMeasurement>,
    fan_in: usize,
    fan_out: usize,
) {
    if fan_out > 0 {
        metrics.push(DetectedMeasurement::threshold(
            MetricId::DependencyFanOut,
            fan_out,
            MIN_HUB_DEGREE,
            "resolved dependencies",
        ));
    }
    if fan_in > 0 {
        metrics.push(DetectedMeasurement::threshold(
            MetricId::DependencyFanIn,
            fan_in,
            MIN_HUB_DEGREE,
            "resolved dependents",
        ));
    }
}

fn push_transitive_coupling_metrics(
    metrics: &mut Vec<DetectedMeasurement>,
    fan_in: usize,
    fan_out: usize,
    transitive_fan_in: usize,
    transitive_fan_out: usize,
) {
    if transitive_fan_out > fan_out {
        metrics.push(DetectedMeasurement::threshold(
            MetricId::DependencyTransitiveFanOut,
            transitive_fan_out,
            MIN_TRANSITIVE_REACH,
            "reachable dependencies",
        ));
    }
    if transitive_fan_in > fan_in {
        metrics.push(DetectedMeasurement::threshold(
            MetricId::DependencyTransitiveFanIn,
            transitive_fan_in,
            MIN_TRANSITIVE_REACH,
            "reachable dependents",
        ));
    }
}

fn dependency_hub_message(
    fan_in: usize,
    fan_out: usize,
    transitive_fan_in: usize,
    transitive_fan_out: usize,
    dependency_depth: usize,
) -> String {
    format!(
        "dependency hub has fan-in {fan_in}, fan-out {fan_out}, transitive fan-in {transitive_fan_in}, transitive fan-out {transitive_fan_out}, and dependency depth {dependency_depth}"
    )
}

#[cfg(test)]
#[path = "../dependency_graph_tests.rs"]
mod tests;

#[cfg(test)]
mod module_root_tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    fn source(path: &str, contents: &str) -> SourceFile {
        SourceFile {
            path: PathBuf::from(path),
            display_path: path.replace('\\', "/"),
            source: Arc::from(contents),
        }
    }

    #[test]
    fn ignores_python_init_py_and_js_ts_index_module_roots_as_dependency_hubs() {
        let mut py_sources = vec![source(
            "project/pkg/__init__.py",
            "from . import a, b, c, d, e, f\n",
        )];
        for name in ["a", "b", "c", "d", "e", "f", "quiet"] {
            py_sources.push(source(&format!("project/pkg/{name}.py"), "VALUE = 1\n"));
        }
        let py_scan = scan_dependency_graph_report(&py_sources, Path::new("project"));
        assert_eq!(py_scan.snapshot.edges.len(), 6, "{:#?}", py_scan.snapshot);
        assert!(
            py_scan
                .detections
                .iter()
                .all(|d| d.kind != Rule::DependencyHub),
            "Python __init__.py package root must not be flagged as DependencyHub: {:#?}",
            py_scan.detections
        );

        for index_name in ["index.js", "index.ts", "index.tsx"] {
            let mut js_sources = vec![source(
                &format!("project/src/ui/{index_name}"),
                "export * from './a';\nexport * from './b';\nexport * from './c';\nexport * from './d';\nexport * from './e';\nexport * from './f';\n",
            )];
            for name in ["a", "b", "c", "d", "e", "f", "quiet"] {
                js_sources.push(source(
                    &format!("project/src/ui/{name}.ts"),
                    "export const value = 1;\n",
                ));
            }
            let js_scan = scan_dependency_graph_report(&js_sources, Path::new("project"));
            assert_eq!(
                js_scan.snapshot.edges.len(),
                6,
                "{index_name}: {:#?}",
                js_scan.snapshot
            );
            assert!(
                js_scan
                    .detections
                    .iter()
                    .all(|d| d.kind != Rule::DependencyHub),
                "JS/TS {index_name} barrel root must not be flagged as DependencyHub: {:#?}",
                js_scan.detections
            );
        }
    }
}
