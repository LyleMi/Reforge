use std::collections::BTreeMap;
use std::path::Path;

use crate::config::ArchitectureConfig;
use crate::detectors::dependency_graph::DependencyGraphScan;
use crate::detectors::scan_parsed_dependency_graph_report;
use crate::detectors::structure::{
    RawStructureFileMetric, StructureMetricsMode, StructureScanOutput,
};
use crate::execution::EffectiveConfig;
use crate::index::{ParsedSourceFile, SourceFile};
use crate::model::{DetectedEvidence, Rule};

use super::{ExecutionPlan, WorkspaceIndex};

pub(super) struct ScanSignalContext<'a> {
    pub(super) root: &'a Path,
    pub(super) args: &'a EffectiveConfig,
    pub(super) architecture: &'a ArchitectureConfig,
    pub(super) plan: ExecutionPlan,
    pub(super) scan: &'a mut WorkspaceIndex,
}

#[derive(Clone, Copy)]
struct StageInputs<'a> {
    root: &'a Path,
    args: &'a EffectiveConfig,
    architecture: &'a ArchitectureConfig,
    plan: ExecutionPlan,
    parsed_sources: &'a [ParsedSourceFile],
    partial_parsed_sources: &'a [ParsedSourceFile],
    codebase_sources: &'a [SourceFile],
}

#[derive(Clone, Copy)]
struct StageSelection {
    file_checks: bool,
    structure: bool,
    dep_graph: bool,
    agent_signals: bool,
}

impl StageSelection {
    fn from_plan(plan: ExecutionPlan) -> Self {
        Self {
            file_checks: plan.wants_any(crate::detectors::file_hygiene::RULES)
                || plan.wants_any(crate::detectors::duplicate_files::RULES),
            structure: plan.wants_any(crate::detectors::structure::RULES)
                || plan.collect_raw_metrics,
            dep_graph: plan.wants_any(crate::detectors::dependency_graph::RULES)
                || plan.wants_any(crate::detectors::macro_architecture::RULES),
            agent_signals: plan.wants_any(crate::detectors::agent_signals::RULES),
        }
    }

    fn count(self) -> usize {
        usize::from(self.file_checks)
            + usize::from(self.structure)
            + usize::from(self.dep_graph)
            + usize::from(self.agent_signals)
    }
}

struct StageOutputs {
    file_checks: Option<Vec<DetectedEvidence>>,
    structure: Option<StructureScanOutput>,
    dep_graph: Option<DependencyGraphScan>,
    agent_signals: Option<Vec<DetectedEvidence>>,
}

impl ScanSignalContext<'_> {
    fn stage_inputs(&self) -> StageInputs<'_> {
        StageInputs {
            root: self.root,
            args: self.args,
            architecture: self.architecture,
            plan: self.plan,
            parsed_sources: &self.scan.parsed_sources,
            partial_parsed_sources: &self.scan.partial_parsed_sources,
            codebase_sources: &self.scan.codebase_sources,
        }
    }

    pub(super) fn run(&mut self) {
        let stages = StageSelection::from_plan(self.plan);
        let workers = std::thread::available_parallelism()
            .map(usize::from)
            .unwrap_or(1);
        let outputs = if stages.count() >= 2 && workers > 1 {
            run_parallel_stages(self.stage_inputs(), stages)
        } else {
            run_serial_stages(self.stage_inputs(), stages)
        };
        let collected_structure_metrics = merge_stage_outputs(self.scan, outputs);

        if self
            .plan
            .wants_any(crate::detectors::macro_architecture::RULES)
        {
            self.scan.detections.extend(
                crate::detectors::macro_architecture::scan_macro_architecture(
                    self.root,
                    &self.scan.parsed_sources,
                    &self.scan.dependency_graph,
                    |rule| self.plan.wants(rule),
                ),
            );
        }

        if let Some(metrics) = collected_structure_metrics {
            apply_structure_raw_metrics(self.scan, metrics, self.plan.collect_raw_metrics);
        }
    }
}

fn apply_structure_raw_metrics(
    scan: &mut WorkspaceIndex,
    structure_metrics: Vec<RawStructureFileMetric>,
    apply_file_counts: bool,
) {
    let mut file_counts = apply_file_counts.then(BTreeMap::new);
    let mut functions = Vec::new();
    let mut types = Vec::new();
    for metric in structure_metrics {
        if let Some(counts) = &mut file_counts {
            counts.insert(metric.path, (metric.imports, metric.public_items));
        }
        functions.extend(metric.functions);
        types.extend(metric.types);
    }
    if let Some(counts) = file_counts {
        for file in &mut scan.raw_metrics.files {
            if let Some(&(imports, public_items)) = counts.get(&file.path) {
                file.imports = imports;
                file.public_items = public_items;
            }
        }
    }
    scan.raw_metrics.functions = functions;
    scan.raw_metrics.types = types;
}

fn run_serial_stages(inputs: StageInputs<'_>, stages: StageSelection) -> StageOutputs {
    StageOutputs {
        file_checks: stages
            .file_checks
            .then(|| execute_file_checks_stage(inputs)),
        structure: stages.structure.then(|| execute_structure_stage(inputs)),
        dep_graph: stages.dep_graph.then(|| execute_dep_graph_stage(inputs)),
        agent_signals: stages
            .agent_signals
            .then(|| execute_agent_signals_stage(inputs)),
    }
}

fn run_parallel_stages(inputs: StageInputs<'_>, stages: StageSelection) -> StageOutputs {
    std::thread::scope(|scope| {
        let h_file_checks = stages
            .file_checks
            .then(|| scope.spawn(move || execute_file_checks_stage(inputs)));
        let h_structure = stages
            .structure
            .then(|| scope.spawn(move || execute_structure_stage(inputs)));
        let h_dep_graph = stages
            .dep_graph
            .then(|| scope.spawn(move || execute_dep_graph_stage(inputs)));
        let h_agent = stages
            .agent_signals
            .then(|| scope.spawn(move || execute_agent_signals_stage(inputs)));

        StageOutputs {
            file_checks: join_stage(h_file_checks, "file_checks"),
            structure: join_stage(h_structure, "structure"),
            dep_graph: join_stage(h_dep_graph, "dependency_graph"),
            agent_signals: join_stage(h_agent, "agent_signals"),
        }
    })
}

fn join_stage<T>(handle: Option<std::thread::ScopedJoinHandle<'_, T>>, name: &str) -> Option<T> {
    handle.map(|h| {
        h.join()
            .unwrap_or_else(|_| panic!("{name} detector worker panicked"))
    })
}

fn execute_file_checks_stage(inputs: StageInputs<'_>) -> Vec<DetectedEvidence> {
    let mut detections = crate::detectors::file_hygiene::scan_file_hygiene(
        inputs.codebase_sources,
        inputs.args.thresholds.max_file_lines,
        |rule| inputs.plan.wants(rule),
    );
    if inputs
        .plan
        .wants_any(crate::detectors::duplicate_files::RULES)
    {
        detections.extend(crate::detectors::duplicate_files::scan(
            inputs.codebase_sources,
            inputs.args.min_duplicate_file_lines,
        ));
    }
    detections
}

fn execute_structure_stage(inputs: StageInputs<'_>) -> StructureScanOutput {
    let metrics_mode = if inputs.plan.collect_raw_metrics {
        StructureMetricsMode::Full
    } else {
        StructureMetricsMode::Outline {
            include_types: inputs.plan.codebase,
        }
    };
    crate::detectors::structure::scan_parsed_structure_with_metrics(
        inputs.parsed_sources,
        &inputs.args.thresholds,
        metrics_mode,
        |rule| inputs.plan.wants(rule),
    )
}

fn execute_dep_graph_stage(inputs: StageInputs<'_>) -> DependencyGraphScan {
    scan_parsed_dependency_graph_report(
        inputs.codebase_sources,
        inputs.parsed_sources,
        inputs.partial_parsed_sources,
        inputs.root,
    )
}

fn execute_agent_signals_stage(inputs: StageInputs<'_>) -> Vec<DetectedEvidence> {
    let fact_plan = crate::facts::FactExtractionPlan {
        architecture: inputs.plan.wants(Rule::ArchitectureContract)
            && !inputs.architecture.is_empty(),
        gaming: inputs.plan.wants(Rule::AntiGaming),
    };
    let facts = crate::facts::extract_workspace_facts(
        inputs.root,
        inputs.parsed_sources,
        inputs.partial_parsed_sources,
        inputs.codebase_sources,
        fact_plan,
    );
    crate::detectors::agent_signals::scan_agent_signals(&facts, inputs.architecture, |rule| {
        inputs.plan.wants(rule)
    })
}

fn merge_stage_outputs(
    scan: &mut WorkspaceIndex,
    results: StageOutputs,
) -> Option<Vec<RawStructureFileMetric>> {
    if let Some(d) = results.file_checks {
        scan.detections.extend(d);
    }
    let mut structure_metrics = None;
    if let Some(output) = results.structure {
        scan.detections.extend(output.detections);
        structure_metrics = output.raw_metrics;
    }
    if let Some(dep) = results.dep_graph {
        scan.unresolved_dependency_edges = dep.unresolved_edges;
        scan.dependency_graph = dep.snapshot;
        scan.detections.extend(dep.detections);
    }
    if let Some(d) = results.agent_signals {
        scan.detections.extend(d);
    }
    structure_metrics
}

#[cfg(test)]
mod dispatch_tests {
    use std::collections::BTreeSet;

    use super::{RawStructureFileMetric, WorkspaceIndex, apply_structure_raw_metrics};
    use crate::manifest::rule_registry;
    use crate::model::{FileRawMetric, FunctionRawMetric, RawMetrics, TypeRawMetric};

    #[test]
    fn every_codebase_rule_has_one_dispatch_owner_and_raw_metrics_preserve_same_line_symbols() {
        let mut scheduled = crate::detectors::file_hygiene::RULES.to_vec();
        scheduled.extend_from_slice(crate::detectors::duplicate_files::RULES);
        scheduled.extend_from_slice(crate::detectors::structure::RULES);
        scheduled.extend_from_slice(crate::detectors::dependency_graph::RULES);
        scheduled.extend_from_slice(crate::detectors::agent_signals::RULES);
        scheduled.extend_from_slice(crate::detectors::macro_architecture::RULES);
        let unique: BTreeSet<_> = scheduled.iter().copied().collect();
        assert_eq!(scheduled.len(), unique.len());
        let registered: BTreeSet<_> = rule_registry()
            .iter()
            .filter(|s| s.analysis == reforge_schema::ANALYSIS_CODEBASE)
            .map(|s| s.kind)
            .collect();
        assert_eq!(unique, registered);

        let mut scan = WorkspaceIndex {
            raw_metrics: RawMetrics {
                files: vec![FileRawMetric {
                    path: "src/lib.rs".into(),
                    loc: 20,
                    imports: 0,
                    public_items: 0,
                    is_test: false,
                }],
                ..Default::default()
            },
            ..Default::default()
        };
        apply_structure_raw_metrics(
            &mut scan,
            vec![RawStructureFileMetric {
                path: "src/lib.rs".into(),
                imports: 1,
                public_items: 2,
                functions: vec![
                    FunctionRawMetric {
                        path: "src/lib.rs".into(),
                        name: "alpha".into(),
                        line: 10,
                        loc: 1,
                        complexity: 1,
                        nesting_depth: 0,
                        parameter_count: 1,
                        is_test: false,
                    },
                    FunctionRawMetric {
                        path: "src/lib.rs".into(),
                        name: "beta".into(),
                        line: 10,
                        loc: 1,
                        complexity: 4,
                        nesting_depth: 2,
                        parameter_count: 3,
                        is_test: true,
                    },
                ],
                types: vec![
                    TypeRawMetric {
                        path: "src/lib.rs".into(),
                        name: "First".into(),
                        line: 3,
                        loc: 1,
                        member_count: 2,
                        is_test: false,
                    },
                    TypeRawMetric {
                        path: "src/lib.rs".into(),
                        name: "Second".into(),
                        line: 3,
                        loc: 1,
                        member_count: 5,
                        is_test: true,
                    },
                ],
            }],
            true,
        );
        assert_eq!(
            (
                scan.raw_metrics.files[0].imports,
                scan.raw_metrics.files[0].public_items,
                scan.raw_metrics.functions[0].complexity,
                scan.raw_metrics.functions[1].is_test,
                scan.raw_metrics.types[0].member_count,
                scan.raw_metrics.types[1].is_test,
            ),
            (1, 2, 1, true, 2, true)
        );
    }
}
