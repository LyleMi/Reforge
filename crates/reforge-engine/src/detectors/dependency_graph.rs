use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::evidence_analysis::DetectedEvidenceInput;
use crate::index::{ParsedSourceFile, SourceFile};
use crate::model::{
    DependencyGraphEdge, DependencyGraphNode, DependencyGraphSnapshot, DetectedEvidence,
    DetectedMeasurement, MetricId, PERCENT_SCALE, RelatedLocation, Rule, UNIT_FILES,
};

mod resolution;

use resolution::build_dependency_graph;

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
        let nodes = self
            .nodes
            .values()
            .map(|node| DependencyGraphNode {
                path: node.path.clone(),
                fan_in: fan_in.get(&node.path).copied().unwrap_or(0),
                fan_out: node.edges.len(),
            })
            .collect::<Vec<_>>();

        let edges = self
            .nodes
            .values()
            .flat_map(|node| {
                node.edges.iter().map(|target| DependencyGraphEdge {
                    from: node.path.clone(),
                    to: target.clone(),
                })
            })
            .collect::<Vec<_>>();

        DependencyGraphSnapshot { nodes, edges }
    }
}

#[cfg(test)]
pub(crate) fn scan_dependency_graph_report(
    sources: &[SourceFile],
    root: &Path,
) -> DependencyGraphScan {
    let parsed = sources
        .iter()
        .filter_map(|source| crate::index::parse_source_file_lenient(source.clone()))
        .collect::<Vec<_>>();
    scan_parsed_dependency_graph_report(sources, &parsed, root)
}

pub(crate) fn scan_parsed_dependency_graph_report(
    sources: &[SourceFile],
    parsed: &[ParsedSourceFile],
    root: &Path,
) -> DependencyGraphScan {
    let parsed_by_path: BTreeMap<&str, &ParsedSourceFile> = parsed
        .iter()
        .map(|entry| (entry.file.display_path.as_str(), entry))
        .collect();
    let (graph, unresolved_by_file) = build_dependency_graph(sources, &parsed_by_path, root);
    let unresolved_edges = unresolved_by_file.values().sum();
    let detections = dependency_cycle_detections(&graph);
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
    let mut detections = Vec::new();
    for mut component in strongly_connected_components(graph)
        .into_iter()
        .filter(|component| component.len() > 1)
    {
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
                entity_key: Some(format!(
                    "file:{}",
                    crate::pathing::normalize_control_path(path)
                )),
            })
            .collect::<Vec<_>>();
        detections.push(DetectedEvidence::from(
            DetectedEvidenceInput::group(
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
                        UNIT_FILES,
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
            .with_related_locations(related_locations),
        ));
    }
    detections
}

fn internal_edge_count(graph: &DependencyGraph, paths: &[String]) -> usize {
    let members = paths.iter().map(String::as_str).collect::<BTreeSet<_>>();
    paths
        .iter()
        .filter_map(|path| graph.nodes.get(path))
        .map(|node| {
            node.edges
                .iter()
                .filter(|target| members.contains(target.as_str()))
                .count()
        })
        .sum()
}

fn edge_density_percent(edge_count: usize, node_count: usize) -> usize {
    let possible_edges = node_count.saturating_mul(node_count.saturating_sub(1));
    rounded_percent(edge_count, possible_edges)
}

fn rounded_percent(numerator: usize, denominator: usize) -> usize {
    if denominator == 0 {
        return 0;
    }

    ((numerator * PERCENT_SCALE) + (denominator / 2)) / denominator
}

fn fan_in_counts(graph: &DependencyGraph) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::<String, usize>::new();
    for node in graph.nodes.values() {
        for target in &node.edges {
            *counts.entry(target.clone()).or_default() += 1;
        }
    }
    counts
}

fn strongly_connected_components(graph: &DependencyGraph) -> Vec<Vec<String>> {
    let paths: Vec<&str> = graph.nodes.keys().map(String::as_str).collect();
    let id_by_path: BTreeMap<&str, usize> = paths
        .iter()
        .enumerate()
        .map(|(id, &path)| (path, id))
        .collect();
    let adj: Vec<Vec<usize>> = paths
        .iter()
        .map(|&path| {
            graph.nodes[path]
                .edges
                .iter()
                .filter_map(|target| id_by_path.get(target.as_str()).copied())
                .collect()
        })
        .collect();

    let n = paths.len();
    let mut index = 0usize;
    let mut indices = vec![usize::MAX; n];
    let mut lowlinks = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut tarjan_stack: Vec<usize> = Vec::new();
    let mut call_stack: Vec<(usize, usize)> = Vec::new();
    let mut components: Vec<Vec<String>> = Vec::new();

    for start in 0..n {
        if indices[start] != usize::MAX {
            continue;
        }
        indices[start] = index;
        lowlinks[start] = index;
        index += 1;
        tarjan_stack.push(start);
        on_stack[start] = true;
        call_stack.push((start, 0));

        while let Some((node, edge_pos)) = call_stack.last_mut() {
            let v = *node;
            if *edge_pos < adj[v].len() {
                let w = adj[v][*edge_pos];
                *edge_pos += 1;
                if indices[w] == usize::MAX {
                    indices[w] = index;
                    lowlinks[w] = index;
                    index += 1;
                    tarjan_stack.push(w);
                    on_stack[w] = true;
                    call_stack.push((w, 0));
                } else if on_stack[w] {
                    lowlinks[v] = lowlinks[v].min(indices[w]);
                }
            } else {
                call_stack.pop();
                if let Some(&(parent, _)) = call_stack.last() {
                    lowlinks[parent] = lowlinks[parent].min(lowlinks[v]);
                }
                if lowlinks[v] == indices[v] {
                    let mut component = Vec::new();
                    while let Some(member) = tarjan_stack.pop() {
                        on_stack[member] = false;
                        component.push(paths[member].to_string());
                        if member == v {
                            break;
                        }
                    }
                    components.push(component);
                }
            }
        }
    }
    components
}

#[cfg(test)]
mod tests;
