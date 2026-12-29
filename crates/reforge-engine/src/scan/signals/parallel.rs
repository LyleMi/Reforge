use anyhow::Result;

use crate::detectors::{
    dependency_graph::DependencyGraphScan, scan_parsed_dependency_graph_report,
};
use crate::model::{DetectedEvidence, Rule};

use super::super::{ExecutionPlan, WorkspaceIndex};
use super::{ScanSignalContext, build_structure_options};

#[derive(Clone, Copy)]
pub(super) struct StageSelection {
    pub(super) file_hygiene: bool,
    pub(super) structure: bool,
    pub(super) duplicate_files: bool,
    pub(super) dep_graph: bool,
    pub(super) agent_signals: bool,
}

impl StageSelection {
    pub(super) fn from_plan(plan: ExecutionPlan) -> Self {
        Self {
            file_hygiene: plan.wants_any(crate::detectors::file_hygiene::RULES),
            structure: plan.wants_any(crate::detectors::structure::RULES),
            duplicate_files: plan.wants(Rule::DuplicateFile),
            dep_graph: plan.wants_any(&[Rule::DependencyCycle, Rule::ArtificialFragmentation]),
            agent_signals: plan.wants_any(crate::detectors::agent_signals::RULES),
        }
    }

    pub(super) fn count(self) -> usize {
        usize::from(self.file_hygiene)
            + usize::from(self.structure)
            + usize::from(self.duplicate_files)
            + usize::from(self.dep_graph)
            + usize::from(self.agent_signals)
    }
}

struct ParallelStageResults {
    file_hygiene: Option<Vec<DetectedEvidence>>,
    structure: Option<Result<Vec<DetectedEvidence>>>,
    duplicate_files: Option<Vec<DetectedEvidence>>,
    dep_graph: Option<DependencyGraphScan>,
    agent_signals: Option<Vec<DetectedEvidence>>,
}

pub(super) fn run_parallel_stages(
    ctx: &mut ScanSignalContext<'_>,
    stages: StageSelection,
) -> Result<()> {
    ctx.progress.report(&format!(
        "Analyzing selected signals across {} files",
        ctx.scan.codebase_sources.len()
    ));
    let results = execute_scoped_stages(ctx, stages);
    merge_parallel_results(ctx.scan, results)
}

fn join_stage<T>(handle: Option<std::thread::ScopedJoinHandle<'_, T>>, name: &str) -> Option<T> {
    handle.map(|h| {
        h.join()
            .unwrap_or_else(|_| panic!("{name} detector worker panicked"))
    })
}

fn execute_scoped_stages(
    ctx: &ScanSignalContext<'_>,
    stages: StageSelection,
) -> ParallelStageResults {
    let (root, args, architecture, plan) = (ctx.root, ctx.args, ctx.architecture, ctx.plan);
    let parsed = &ctx.scan.parsed_sources;
    let sources = &ctx.scan.codebase_sources;

    std::thread::scope(|scope| {
        let h_file_hygiene = stages.file_hygiene.then(|| {
            let max_file_lines = args.thresholds.max_file_lines;
            scope.spawn(move || {
                crate::detectors::file_hygiene::scan_file_hygiene(sources, max_file_lines, |rule| {
                    plan.wants(rule)
                })
            })
        });
        let h_structure = stages.structure.then(|| {
            let options = build_structure_options(args);
            scope
                .spawn(move || crate::detectors::structure::scan_parsed_structure(parsed, &options))
        });
        let h_dup = stages.duplicate_files.then(|| {
            let min_lines = args.min_duplicate_file_lines;
            scope.spawn(move || crate::detectors::duplicate_files::scan(sources, min_lines))
        });
        let h_dep_graph = stages.dep_graph.then(|| {
            scope.spawn(move || scan_parsed_dependency_graph_report(sources, parsed, root))
        });
        let h_agent = stages.agent_signals.then(|| {
            scope.spawn(move || {
                let facts = crate::facts::extract_workspace_facts(root, parsed, sources);
                crate::detectors::agent_signals::scan_agent_signals(&facts, architecture, |rule| {
                    plan.wants(rule)
                })
            })
        });
        ParallelStageResults {
            file_hygiene: join_stage(h_file_hygiene, "file_hygiene"),
            structure: join_stage(h_structure, "structure"),
            duplicate_files: join_stage(h_dup, "duplicate_files"),
            dep_graph: join_stage(h_dep_graph, "dependency_graph"),
            agent_signals: join_stage(h_agent, "agent_signals"),
        }
    })
}

fn merge_parallel_results(scan: &mut WorkspaceIndex, results: ParallelStageResults) -> Result<()> {
    if let Some(detections) = results.file_hygiene {
        scan.detections.extend(detections);
    }
    if let Some(detections) = results.structure {
        scan.detections.extend(detections?);
    }
    if let Some(detections) = results.duplicate_files {
        scan.detections.extend(detections);
    }
    if let Some(dependency_scan) = results.dep_graph {
        scan.unresolved_dependency_edges = dependency_scan.unresolved_edges;
        scan.unresolved_dependency_edges_by_file = dependency_scan.unresolved_by_file;
        scan.dependency_graph = dependency_scan.snapshot;
        scan.detections.extend(dependency_scan.detections);
    }
    if let Some(detections) = results.agent_signals {
        scan.detections.extend(detections);
    }
    Ok(())
}
