use std::collections::{BTreeMap, VecDeque};
use std::path::Path;

use anyhow::Result;

use crate::config::ArchitectureConfig;
use crate::detectors::dependency_graph::DependencyGraphScan;
use crate::detectors::structure::{RawStructureFileMetric, StructureScanOutput};
use crate::detectors::{
    StructureOptions, collect_raw_structure_metrics, scan_parsed_dependency_graph_report,
};
use crate::execution::EffectiveConfig;
use crate::index::{ParsedSourceFile, SourceFile};
use crate::model::DetectedEvidence;

use super::progress::ProgressSink;
use super::{ExecutionPlan, WorkspaceIndex};

mod parallel;
use parallel::{StageOutputs, StageSelection, run_parallel_stages};

pub(super) struct ScanSignalContext<'a> {
    pub(super) root: &'a Path,
    pub(super) args: &'a EffectiveConfig,
    pub(super) architecture: &'a ArchitectureConfig,
    pub(super) plan: ExecutionPlan,
    pub(super) progress: &'a mut dyn ProgressSink,
    pub(super) scan: &'a mut WorkspaceIndex,
}

#[derive(Clone, Copy)]
pub(super) struct StageInputs<'a> {
    pub(super) root: &'a Path,
    pub(super) args: &'a EffectiveConfig,
    pub(super) architecture: &'a ArchitectureConfig,
    pub(super) plan: ExecutionPlan,
    pub(super) parsed_sources: &'a [ParsedSourceFile],
    pub(super) codebase_sources: &'a [SourceFile],
}

impl ScanSignalContext<'_> {
    pub(super) fn stage_inputs(&self) -> StageInputs<'_> {
        StageInputs {
            root: self.root,
            args: self.args,
            architecture: self.architecture,
            plan: self.plan,
            parsed_sources: &self.scan.parsed_sources,
            codebase_sources: &self.scan.codebase_sources,
        }
    }

    pub(super) fn run(&mut self) -> Result<()> {
        let stages = StageSelection::from_plan(self.plan);
        let workers = std::thread::available_parallelism()
            .map(usize::from)
            .unwrap_or(1);
        let outputs = if stages.count() >= 2 && workers > 1 {
            run_parallel_stages(self, stages)
        } else {
            run_serial_stages(self, stages)
        };
        let collected_structure_metrics = merge_stage_outputs(self.scan, outputs)?;

        if self
            .plan
            .wants_any(crate::detectors::macro_architecture::RULES)
        {
            self.progress.report(&format!(
                "Analyzing macro-architecture signals in {} files",
                self.scan.parsed_sources.len()
            ));
            self.scan.detections.extend(
                crate::detectors::macro_architecture::scan_macro_architecture(
                    self.root,
                    &self.scan.parsed_sources,
                    &self.scan.dependency_graph,
                    |rule| self.plan.wants(rule),
                ),
            );
        }

        if self.plan.collect_raw_metrics {
            let metrics = collected_structure_metrics
                .unwrap_or_else(|| collect_raw_structure_metrics(&self.scan.parsed_sources));
            merge_structure_raw_metrics(self.scan, metrics);
        }
        Ok(())
    }
}

fn merge_structure_raw_metrics(
    scan: &mut WorkspaceIndex,
    structure_metrics: Vec<RawStructureFileMetric>,
) {
    let mut file_by_path = BTreeMap::new();
    let mut fns_by_path = BTreeMap::<String, VecDeque<_>>::new();
    let mut types_by_path = BTreeMap::<String, VecDeque<_>>::new();

    for metric in structure_metrics {
        fns_by_path
            .entry(metric.path.clone())
            .or_default()
            .extend(metric.functions);
        types_by_path
            .entry(metric.path.clone())
            .or_default()
            .extend(metric.types);
        file_by_path.insert(metric.path, (metric.imports, metric.public_items));
    }

    for f in &mut scan.raw_metrics.files {
        if let Some(&(imports, public_items)) = file_by_path.get(&f.path) {
            f.imports = imports;
            f.public_items = public_items;
        }
    }
    for f in &mut scan.raw_metrics.functions {
        if let Some(q) = fns_by_path.get_mut(&f.path)
            && let Some(pos) = q.iter().position(|i| i.line == f.line && i.name == f.name)
            && let Some(item) = q.remove(pos)
        {
            f.complexity = item.complexity;
            f.nesting_depth = item.nesting_depth;
            f.parameter_count = item.parameter_count;
            f.is_test = item.is_test;
        }
    }
    for ty in &mut scan.raw_metrics.types {
        if let Some(q) = types_by_path.get_mut(&ty.path)
            && let Some(pos) = q
                .iter()
                .position(|i| i.line == ty.line && i.name == ty.name)
            && let Some(item) = q.remove(pos)
        {
            ty.member_count = item.member_count;
            ty.is_test = item.is_test;
        }
    }
}

fn run_serial_stages(ctx: &mut ScanSignalContext<'_>, stages: StageSelection) -> StageOutputs {
    let inputs = StageInputs {
        root: ctx.root,
        args: ctx.args,
        architecture: ctx.architecture,
        plan: ctx.plan,
        parsed_sources: &ctx.scan.parsed_sources,
        codebase_sources: &ctx.scan.codebase_sources,
    };
    let progress = &mut *ctx.progress;
    StageOutputs {
        file_hygiene: stages
            .file_hygiene
            .then(|| execute_file_hygiene_stage(inputs)),
        structure: stages.structure.then(|| {
            progress.report(&format!(
                "Analyzing structural signals in {} files",
                inputs.parsed_sources.len()
            ));
            execute_structure_stage(inputs)
        }),
        duplicate_files: stages
            .duplicate_files
            .then(|| execute_duplicate_files_stage(inputs)),
        dep_graph: stages.dep_graph.then(|| {
            progress.report(&format!(
                "Analyzing dependency graph in {} files",
                inputs.codebase_sources.len()
            ));
            execute_dep_graph_stage(inputs)
        }),
        agent_signals: stages.agent_signals.then(|| {
            progress.report(&format!(
                "Analyzing semantic and contract signals in {} files",
                inputs.codebase_sources.len()
            ));
            execute_agent_signals_stage(inputs)
        }),
    }
}

pub(super) fn execute_file_hygiene_stage(inputs: StageInputs<'_>) -> Vec<DetectedEvidence> {
    crate::detectors::file_hygiene::scan_file_hygiene(
        inputs.codebase_sources,
        inputs.args.thresholds.max_file_lines,
        |rule| inputs.plan.wants(rule),
    )
}

pub(super) fn execute_structure_stage(inputs: StageInputs<'_>) -> Result<StructureScanOutput> {
    let t = &inputs.args.thresholds;
    let options = StructureOptions {
        max_function_lines: t.max_function_lines,
        max_function_complexity: t.max_function_complexity,
        max_nesting_depth: t.max_nesting_depth,
        max_type_lines: t.max_type_lines,
        max_type_members: t.max_type_members,
        include_test_structure: false,
    };
    crate::detectors::structure::scan_parsed_structure_with_metrics(
        inputs.parsed_sources,
        &options,
        inputs.plan.collect_raw_metrics,
        |rule| inputs.plan.wants(rule),
    )
}

pub(super) fn execute_duplicate_files_stage(inputs: StageInputs<'_>) -> Vec<DetectedEvidence> {
    crate::detectors::duplicate_files::scan(
        inputs.codebase_sources,
        inputs.args.min_duplicate_file_lines,
    )
}

pub(super) fn execute_dep_graph_stage(inputs: StageInputs<'_>) -> DependencyGraphScan {
    scan_parsed_dependency_graph_report(inputs.codebase_sources, inputs.parsed_sources, inputs.root)
}

pub(super) fn execute_agent_signals_stage(inputs: StageInputs<'_>) -> Vec<DetectedEvidence> {
    let fact_plan = crate::facts::FactExtractionPlan {
        architecture: inputs.plan.wants(crate::model::Rule::ArchitectureContract)
            && !inputs.architecture.is_empty(),
        gaming: inputs.plan.wants(crate::model::Rule::AntiGaming),
    };
    let facts = crate::facts::extract_workspace_facts(
        inputs.root,
        inputs.parsed_sources,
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
) -> Result<Option<Vec<RawStructureFileMetric>>> {
    if let Some(d) = results.file_hygiene {
        scan.detections.extend(d);
    }
    let mut structure_metrics = None;
    if let Some(output) = results.structure {
        let output = output?;
        scan.detections.extend(output.detections);
        structure_metrics = output.raw_metrics;
    }
    if let Some(d) = results.duplicate_files {
        scan.detections.extend(d);
    }
    if let Some(dep) = results.dep_graph {
        scan.unresolved_dependency_edges = dep.unresolved_edges;
        scan.unresolved_dependency_edges_by_file = dep.unresolved_by_file;
        scan.dependency_graph = dep.snapshot;
        scan.detections.extend(dep.detections);
    }
    if let Some(d) = results.agent_signals {
        scan.detections.extend(d);
    }
    Ok(structure_metrics)
}

#[cfg(test)]
mod dispatch_tests {
    use std::collections::BTreeSet;

    use super::{RawStructureFileMetric, WorkspaceIndex, merge_structure_raw_metrics};
    use crate::detectors::structure::{RawStructureFunctionMetric, RawStructureTypeMetric};
    use crate::manifest::rule_registry;
    use crate::model::{FunctionRawMetric, RawMetrics, Rule, TypeRawMetric};

    #[test]
    fn every_codebase_rule_has_one_dispatch_owner_and_same_line_metrics_merge_by_name() {
        let mut scheduled = crate::detectors::file_hygiene::RULES.to_vec();
        scheduled.extend_from_slice(crate::detectors::structure::RULES);
        scheduled.extend_from_slice(crate::detectors::agent_signals::RULES);
        scheduled.extend_from_slice(crate::detectors::macro_architecture::RULES);
        scheduled.extend([Rule::DuplicateFile, Rule::DependencyCycle]);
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
                functions: ["alpha", "beta"]
                    .into_iter()
                    .map(|n| FunctionRawMetric {
                        path: "src/lib.rs".into(),
                        name: n.into(),
                        line: 10,
                        loc: 1,
                        complexity: 0,
                        nesting_depth: 0,
                        parameter_count: 0,
                        is_test: false,
                    })
                    .collect(),
                types: ["First", "Second"]
                    .into_iter()
                    .map(|n| TypeRawMetric {
                        path: "src/lib.rs".into(),
                        name: n.into(),
                        line: 3,
                        loc: 1,
                        member_count: 0,
                        is_test: false,
                    })
                    .collect(),
                ..Default::default()
            },
            ..Default::default()
        };
        merge_structure_raw_metrics(
            &mut scan,
            vec![RawStructureFileMetric {
                path: "src/lib.rs".into(),
                imports: 1,
                public_items: 2,
                is_test: false,
                functions: vec![
                    RawStructureFunctionMetric {
                        path: "src/lib.rs".into(),
                        name: "beta".into(),
                        line: 10,
                        loc: 1,
                        complexity: 4,
                        nesting_depth: 2,
                        parameter_count: 3,
                        is_test: true,
                    },
                    RawStructureFunctionMetric {
                        path: "src/lib.rs".into(),
                        name: "alpha".into(),
                        line: 10,
                        loc: 1,
                        complexity: 1,
                        nesting_depth: 0,
                        parameter_count: 1,
                        is_test: false,
                    },
                ],
                types: vec![
                    RawStructureTypeMetric {
                        path: "src/lib.rs".into(),
                        name: "Second".into(),
                        line: 3,
                        loc: 1,
                        member_count: 5,
                        is_test: true,
                    },
                    RawStructureTypeMetric {
                        path: "src/lib.rs".into(),
                        name: "First".into(),
                        line: 3,
                        loc: 1,
                        member_count: 2,
                        is_test: false,
                    },
                ],
            }],
        );
        assert_eq!(
            (
                scan.raw_metrics.functions[0].complexity,
                scan.raw_metrics.functions[1].is_test,
                scan.raw_metrics.types[0].member_count,
                scan.raw_metrics.types[1].is_test,
            ),
            (1, true, 2, true)
        );
    }
}
