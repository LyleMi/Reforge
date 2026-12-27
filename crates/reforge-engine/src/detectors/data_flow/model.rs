use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::evidence_analysis::DetectedEvidenceInput;
use crate::model::{
    DetectedEvidence, DetectedMeasurement, DetectedSubject, FlowEdgeKind, FlowLocation,
    FlowProgram, FlowProgramEdge, FlowResolution, FlowUnresolvedRecord, FlowWitness,
    FlowWitnessStep, RelatedLocation, Rule,
};

pub(super) type NodeId = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CallTransition {
    None,
    Enter,
    Return,
}

#[derive(Debug, Clone)]
pub(super) struct FlowEdge {
    pub from: NodeId,
    pub to: NodeId,
    pub kind: FlowEdgeKind,
    pub resolution: FlowResolution,
    pub path: String,
    pub line: usize,
    pub name: String,
    pub call_site: Option<String>,
    pub transition: CallTransition,
}

#[derive(Debug, Clone)]
pub(super) struct FunctionRecord {
    pub symbol: String,
    pub public: bool,
    pub default_export: bool,
    pub owner: Option<usize>,
    pub crate_key: String,
    pub module: String,
    pub start_byte: usize,
    pub end_byte: usize,
    pub parameter_nodes: Vec<NodeId>,
    pub parameter_groups: Vec<Vec<NodeId>>,
    pub parameter_groups_exact: Vec<bool>,
    pub min_arity: usize,
    pub variadic: bool,
    pub return_node: NodeId,
}

#[derive(Debug, Clone)]
pub(super) struct ExternalCallSite {
    pub language: String,
    pub target: String,
    pub raw_target: String,
    pub argument_nodes: Vec<NodeId>,
    pub caller_path: String,
    pub stable_path: String,
    pub caller_module: String,
    pub caller_function: String,
    pub line: usize,
    pub call_ordinal: usize,
}

pub(super) struct WitnessInput<'a> {
    pub policy: String,
    pub source: NodeId,
    pub sink: NodeId,
    pub edges: &'a [usize],
    pub conforming_path: Option<Vec<RelatedLocation>>,
    pub truncated: bool,
    pub limitations: Vec<String>,
}

pub(super) struct FlowDetection {
    pub rule: Rule,
    pub source: NodeId,
    pub message: String,
    pub metrics: Vec<DetectedMeasurement>,
    pub related: Vec<RelatedLocation>,
    pub witness: FlowWitness,
}

#[derive(Debug, Default)]
pub(super) struct FlowGraph {
    pub nodes: Vec<FlowLocation>,
    pub edges: Vec<FlowEdge>,
    pub functions: Vec<FunctionRecord>,
    pub functions_by_symbol: BTreeMap<String, Vec<usize>>,
    pub imports: BTreeMap<String, BTreeMap<String, String>>,
    pub external_calls: Vec<ExternalCallSite>,
    pub unresolved_reasons: BTreeMap<String, usize>,
    pub unresolved_by_language: BTreeMap<String, usize>,
    pub unresolved_by_function: BTreeMap<String, usize>,
    pub unresolved_by_module: BTreeMap<(String, String), usize>,
}

impl FlowGraph {
    pub fn unresolved(&mut self, language: &str, reason: impl Into<String>) {
        *self.unresolved_reasons.entry(reason.into()).or_insert(0) += 1;
        *self
            .unresolved_by_language
            .entry(language.to_owned())
            .or_insert(0) += 1;
    }

    pub fn unresolved_in_function(
        &mut self,
        language: &str,
        function: &str,
        reason: impl Into<String>,
    ) {
        self.unresolved(language, reason);
        *self
            .unresolved_by_function
            .entry(function.to_owned())
            .or_insert(0) += 1;
    }

    pub fn unresolved_in_module(
        &mut self,
        language: &str,
        module: &str,
        reason: impl Into<String>,
    ) {
        self.unresolved(language, reason);
        *self
            .unresolved_by_module
            .entry((language.to_owned(), module.to_owned()))
            .or_insert(0) += 1;
    }

    pub fn unresolved_edges_for_source(
        &self,
        source: NodeId,
        outgoing: &BTreeMap<NodeId, Vec<usize>>,
    ) -> usize {
        let mut visited = BTreeSet::from([source]);
        let mut queue = VecDeque::from([source]);
        let mut functions = BTreeSet::new();
        let mut modules = BTreeSet::new();
        while let Some(node_id) = queue.pop_front() {
            let node = &self.nodes[node_id];
            functions.insert(node.function.as_str());
            modules.insert((node.language.as_str(), node.module.as_str()));
            for &edge_index in outgoing.get(&node_id).into_iter().flatten() {
                let next = self.edges[edge_index].to;
                if visited.insert(next) {
                    queue.push_back(next);
                }
            }
        }
        let fn_count: usize = functions
            .into_iter()
            .filter_map(|function| self.unresolved_by_function.get(function).copied())
            .sum();
        let mod_count: usize = modules
            .into_iter()
            .filter_map(|(language, module)| {
                self.unresolved_by_module
                    .get(&(language.to_owned(), module.to_owned()))
                    .copied()
            })
            .sum();
        fn_count + mod_count
    }

    pub fn add_edge(&mut self, edge: FlowEdge) {
        if edge.from != edge.to {
            self.edges.push(edge);
        }
    }

    pub fn connect_sources(
        &mut self,
        sources: &[NodeId],
        target: NodeId,
        kind: FlowEdgeKind,
        site: (&str, usize, &str),
    ) {
        let (path, line, name) = site;
        let resolution = if matches!(
            kind,
            FlowEdgeKind::FieldRead | FlowEdgeKind::FieldWrite | FlowEdgeKind::Mutation
        ) {
            FlowResolution::Modeled
        } else {
            FlowResolution::Exact
        };
        for &source in sources {
            self.add_edge(FlowEdge {
                from: source,
                to: target,
                kind,
                resolution,
                path: path.to_string(),
                line,
                name: name.to_string(),
                call_site: None,
                transition: CallTransition::None,
            });
        }
    }

    pub fn is_module_hop(&self, edge_index: usize) -> bool {
        let edge = &self.edges[edge_index];
        self.nodes[edge.from].module != self.nodes[edge.to].module
    }

    pub fn function_hops(&self, edges: &[usize]) -> usize {
        edges
            .iter()
            .filter(|&&index| self.edges[index].kind == FlowEdgeKind::ArgumentToParameter)
            .count()
    }

    pub fn module_hops(&self, edges: &[usize]) -> usize {
        edges
            .iter()
            .filter(|&&index| self.is_module_hop(index))
            .count()
    }

    pub fn witness_steps(&self, edges: &[usize]) -> Vec<FlowWitnessStep> {
        edges
            .iter()
            .map(|&index| {
                let edge = &self.edges[index];
                FlowWitnessStep {
                    kind: edge.kind,
                    resolution: edge.resolution,
                    from: self.nodes[edge.from].id.clone(),
                    to: self.nodes[edge.to].id.clone(),
                    path: edge.path.clone(),
                    line: edge.line,
                    name: edge.name.clone(),
                }
            })
            .collect()
    }

    pub fn outgoing_edges(&self, exact_only: bool) -> BTreeMap<NodeId, Vec<usize>> {
        let mut outgoing = BTreeMap::<NodeId, Vec<usize>>::new();
        for (index, edge) in self.edges.iter().enumerate() {
            if !exact_only || edge.resolution == FlowResolution::Exact {
                outgoing.entry(edge.from).or_default().push(index);
            }
        }
        outgoing
    }

    pub fn path_resolution(&self, edges: &[usize]) -> FlowResolution {
        let mut resolution = FlowResolution::Exact;
        for &index in edges {
            resolution = match (resolution, self.edges[index].resolution) {
                (FlowResolution::Unsupported, _) | (_, FlowResolution::Unsupported) => {
                    FlowResolution::Unsupported
                }
                (FlowResolution::Unresolved, _) | (_, FlowResolution::Unresolved) => {
                    FlowResolution::Unresolved
                }
                (FlowResolution::Modeled, _) | (_, FlowResolution::Modeled) => {
                    FlowResolution::Modeled
                }
                (FlowResolution::Exact, FlowResolution::Exact) => FlowResolution::Exact,
            };
        }
        resolution
    }

    pub fn build_witness(&self, input: WitnessInput<'_>) -> FlowWitness {
        let function_hops = self.function_hops(input.edges);
        FlowWitness {
            policy: input.policy,
            source: self.nodes[input.source].clone(),
            ordered_steps: self.witness_steps(input.edges),
            sink: self.nodes[input.sink].clone(),
            module_hops: self.module_hops(input.edges),
            function_hops,
            call_edges: function_hops,
            path_steps: input.edges.len(),
            truncated: input.truncated,
            resolution: self.path_resolution(input.edges),
            limitations: input.limitations,
            conforming_path: input.conforming_path,
        }
    }

    pub fn build_detection(&self, item: FlowDetection) -> DetectedEvidence {
        let source = &self.nodes[item.source];
        let mut detection = DetectedEvidence::from(
            DetectedEvidenceInput::new(
                item.rule,
                source.path.clone(),
                Some(source.line),
                item.message,
                item.metrics,
            )
            .with_related_locations(item.related)
            .with_subject(
                DetectedSubject::Symbol {
                    declaration_kind: "function".into(),
                    name: source.function.clone(),
                    signature: None,
                },
                source.language.clone(),
            ),
        );
        detection.flow_witness = Some(item.witness);
        detection.normalize_flow_anchor();
        detection
    }

    pub fn finish(&mut self) {
        self.edges.sort_by(|left, right| {
            self.nodes[left.from]
                .id
                .cmp(&self.nodes[right.from].id)
                .then_with(|| self.nodes[left.to].id.cmp(&self.nodes[right.to].id))
                .then_with(|| left.kind.cmp(&right.kind))
                .then_with(|| left.line.cmp(&right.line))
        });
        self.edges.dedup_by(|left, right| {
            left.from == right.from
                && left.to == right.to
                && left.kind == right.kind
                && left.call_site == right.call_site
        });
    }
}

pub(super) fn program_snapshot(graph: &FlowGraph) -> FlowProgram {
    let (incoming, outgoing) = node_degrees(graph);
    let sources = graph
        .nodes
        .iter()
        .enumerate()
        .filter(|(index, node)| {
            node.kind == crate::model::FlowNodeKind::Parameter && incoming[*index] == 0
        })
        .map(|(_, node)| node.id.clone())
        .collect();
    let sinks = graph
        .nodes
        .iter()
        .enumerate()
        .filter(|(index, _)| outgoing[*index] == 0)
        .map(|(_, node)| node.id.clone())
        .collect();
    let edges = snapshot_edges(graph);
    let mutations = edge_ids(&edges, |kind| {
        matches!(kind, FlowEdgeKind::Mutation | FlowEdgeKind::FieldWrite)
    });
    let transformations = edge_ids(&edges, |kind| {
        matches!(
            kind,
            FlowEdgeKind::Transformation | FlowEdgeKind::Construction
        )
    });
    FlowProgram {
        modules: unique(graph.nodes.iter().map(|node| node.module.clone())),
        functions: unique(
            graph
                .functions
                .iter()
                .map(|function| function.symbol.clone()),
        ),
        nodes: graph.nodes.clone(),
        edges,
        sources,
        sinks,
        mutations,
        transformations,
        unresolved: unresolved_records(graph),
    }
}

fn unique(values: impl Iterator<Item = String>) -> Vec<String> {
    let mut values = values.collect::<Vec<_>>();
    values.sort();
    values.dedup();
    values
}

fn node_degrees(graph: &FlowGraph) -> (Vec<usize>, Vec<usize>) {
    let mut incoming = vec![0usize; graph.nodes.len()];
    let mut outgoing = vec![0usize; graph.nodes.len()];
    for edge in &graph.edges {
        incoming[edge.to] += 1;
        outgoing[edge.from] += 1;
    }
    (incoming, outgoing)
}

fn snapshot_edges(graph: &FlowGraph) -> Vec<FlowProgramEdge> {
    graph
        .edges
        .iter()
        .enumerate()
        .map(|(index, edge)| {
            let from = &graph.nodes[edge.from];
            let to = &graph.nodes[edge.to];
            FlowProgramEdge {
                id: format!("flow-edge:{}:{}:{index}", from.id, to.id),
                kind: edge.kind,
                resolution: edge.resolution,
                language: from.language.clone(),
                from: from.id.clone(),
                to: to.id.clone(),
                path: edge.path.clone(),
                line: edge.line,
                symbol: to.function.clone(),
                module: to.module.clone(),
                detail: edge.name.clone(),
            }
        })
        .collect()
}

fn edge_ids(edges: &[FlowProgramEdge], selected: impl Fn(FlowEdgeKind) -> bool) -> Vec<String> {
    edges
        .iter()
        .filter(|edge| selected(edge.kind))
        .map(|edge| edge.id.clone())
        .collect()
}

fn unresolved_records(graph: &FlowGraph) -> Vec<FlowUnresolvedRecord> {
    graph
        .unresolved_reasons
        .iter()
        .map(|(reason, count)| FlowUnresolvedRecord {
            resolution: if reason.contains("unsupported") {
                FlowResolution::Unsupported
            } else {
                FlowResolution::Unresolved
            },
            reason: reason.clone(),
            count: *count,
        })
        .collect()
}
