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
                entity_key: None,
            })
            .collect::<Vec<_>>();
        detections.push(DetectedEvidence::from(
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
            .with_related_locations(related_locations)
            .with_group_subject(),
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
    Tarjan::new(graph).components()
}

struct Tarjan<'a> {
    graph: &'a DependencyGraph,
    index: usize,
    stack: Vec<String>,
    indices: BTreeMap<String, usize>,
    lowlinks: BTreeMap<String, usize>,
    on_stack: BTreeSet<String>,
    components: Vec<Vec<String>>,
}

impl<'a> Tarjan<'a> {
    fn new(graph: &'a DependencyGraph) -> Self {
        Self {
            graph,
            index: 0,
            stack: Vec::new(),
            indices: BTreeMap::new(),
            lowlinks: BTreeMap::new(),
            on_stack: BTreeSet::new(),
            components: Vec::new(),
        }
    }

    fn components(mut self) -> Vec<Vec<String>> {
        for path in self.graph.nodes.keys() {
            if !self.indices.contains_key(path) {
                self.connect(path);
            }
        }
        self.components
    }

    fn connect(&mut self, path: &str) {
        self.push_path(path);
        for target in self.edges_for(path) {
            self.visit_edge(path, &target);
        }
        self.emit_component_if_root(path);
    }

    fn push_path(&mut self, path: &str) {
        self.indices.insert(path.to_string(), self.index);
        self.lowlinks.insert(path.to_string(), self.index);
        self.index += 1;
        self.stack.push(path.to_string());
        self.on_stack.insert(path.to_string());
    }

    fn edges_for(&self, path: &str) -> Vec<String> {
        self.graph
            .nodes
            .get(path)
            .map(|node| node.edges.iter().cloned().collect())
            .unwrap_or_default()
    }

    fn visit_edge(&mut self, path: &str, target: &str) {
        if !self.indices.contains_key(target) {
            self.connect(target);
            self.merge_child_lowlink(path, target);
        } else if self.on_stack.contains(target) {
            self.merge_stack_index(path, target);
        }
    }

    fn merge_child_lowlink(&mut self, path: &str, target: &str) {
        let target_lowlink = self.lowlinks[target];
        let path_lowlink = self.lowlinks.get_mut(path).expect("path should be known");
        *path_lowlink = (*path_lowlink).min(target_lowlink);
    }

    fn merge_stack_index(&mut self, path: &str, target: &str) {
        let target_index = self.indices[target];
        let path_lowlink = self.lowlinks.get_mut(path).expect("path should be known");
        *path_lowlink = (*path_lowlink).min(target_index);
    }

    fn emit_component_if_root(&mut self, path: &str) {
        if self.indices[path] == self.lowlinks[path] {
            let component = self.pop_component(path);
            self.components.push(component);
        }
    }

    fn pop_component(&mut self, root: &str) -> Vec<String> {
        let mut component = Vec::new();
        while let Some(member) = self.stack.pop() {
            self.on_stack.remove(&member);
            let is_root = member == root;
            component.push(member);
            if is_root {
                break;
            }
        }
        component
    }
}

#[cfg(test)]
mod tests;
