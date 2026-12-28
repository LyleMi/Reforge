use crate::detectors::data_flow::DataFlowScan;
use crate::detectors::dependency_graph::DependencyGraphScan;

use super::*;

#[derive(Clone, Copy)]
pub(super) struct StageSelection {
    pub(super) structure: bool,
    pub(super) duplicate_files: bool,
    pub(super) comment_hygiene: bool,
    pub(super) unused: bool,
    pub(super) dep_graph: bool,
    pub(super) drift: bool,
    pub(super) agent_signals: bool,
    pub(super) dataflow: bool,
}

impl StageSelection {
    pub(super) fn from_plan(plan: ExecutionPlan) -> Self {
        Self {
            structure: plan.wants_any(crate::detectors::structure::RULES),
            duplicate_files: plan.wants(Rule::DuplicateFile),
            comment_hygiene: plan.wants(Rule::CommentHygiene),
            unused: plan.wants(Rule::UnusedFunction),
            dep_graph: plan.wants_any(&[Rule::DependencyCycle, Rule::DependencyHub]),
            drift: plan.wants_any(crate::detectors::drift::RULES),
            agent_signals: plan.wants_any(crate::detectors::agent_signals::RULES),
            dataflow: plan.dataflow,
        }
    }

    pub(super) fn count(self) -> usize {
        usize::from(self.structure)
            + usize::from(self.duplicate_files)
            + usize::from(self.comment_hygiene)
            + usize::from(self.unused)
            + usize::from(self.dep_graph)
            + usize::from(self.drift)
            + usize::from(self.agent_signals)
            + usize::from(self.dataflow)
    }
}

struct ParallelStageResults {
    structure: Option<Result<Vec<DetectedEvidence>>>,
    duplicate_files: Option<Vec<DetectedEvidence>>,
    comment_hygiene: Option<Vec<DetectedEvidence>>,
    unused: Option<Vec<DetectedEvidence>>,
    dep_graph: Option<DependencyGraphScan>,
    drift: Option<Vec<DetectedEvidence>>,
    agent_signals: Option<Vec<DetectedEvidence>>,
    dataflow: Option<Result<DataFlowScan>>,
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
    let (root, args, data_flow, architecture, plan) = (
        ctx.root,
        ctx.args,
        ctx.data_flow,
        ctx.architecture,
        ctx.plan,
    );
    let parsed = &ctx.scan.parsed_sources;
    let sources = &ctx.scan.codebase_sources;
    let parse_failures = &ctx.scan.parse_failures;

    std::thread::scope(|scope| {
        let h_structure = stages.structure.then(|| {
            let options = build_structure_options(args);
            scope
                .spawn(move || crate::detectors::structure::scan_parsed_structure(parsed, &options))
        });
        let h_dup = stages.duplicate_files.then(|| {
            let min_lines = args.min_duplicate_file_lines;
            scope.spawn(move || crate::detectors::duplicate_files::scan(sources, min_lines))
        });
        let h_comments = stages
            .comment_hygiene
            .then(|| scope.spawn(move || comment_hygiene_detections(parsed)));
        let h_unused = stages.unused.then(|| {
            let options = UnusedFunctionOptions {
                include_tests: false,
            };
            scope.spawn(move || scan_parsed_unused_functions(parsed, &options))
        });
        let h_dep_graph = stages
            .dep_graph
            .then(|| scope.spawn(move || scan_dependency_graph_report(sources, root)));
        let h_drift = stages.drift.then(|| {
            let options = build_drift_options(args);
            scope.spawn(move || {
                scan_concept_drift_selected(sources, &options, |rule| plan.wants(rule))
            })
        });
        let h_agent = stages.agent_signals.then(|| {
            scope.spawn(move || {
                let facts = crate::detectors::facts::extract_workspace_facts(root, parsed, sources);
                crate::detectors::agent_signals::scan_agent_signals(
                    root,
                    sources,
                    &facts,
                    architecture,
                    |rule| plan.wants(rule),
                )
            })
        });
        let h_dataflow = stages.dataflow.then(|| {
            scope.spawn(move || {
                crate::detectors::data_flow::scan_data_flow_with_ir(
                    root,
                    parsed,
                    parse_failures,
                    data_flow,
                    plan.materialize_flow_ir,
                )
            })
        });

        ParallelStageResults {
            structure: join_stage(h_structure, "structure"),
            duplicate_files: join_stage(h_dup, "duplicate_files"),
            comment_hygiene: join_stage(h_comments, "comment_hygiene"),
            unused: join_stage(h_unused, "unused_functions"),
            dep_graph: join_stage(h_dep_graph, "dependency_graph"),
            drift: join_stage(h_drift, "concept_drift"),
            agent_signals: join_stage(h_agent, "agent_signals"),
            dataflow: join_stage(h_dataflow, "dataflow"),
        }
    })
}

fn merge_parallel_results(scan: &mut WorkspaceIndex, results: ParallelStageResults) -> Result<()> {
    if let Some(detections) = results.structure {
        scan.detections.extend(detections?);
    }
    if let Some(detections) = results.duplicate_files {
        scan.detections.extend(detections);
    }
    if let Some(detections) = results.comment_hygiene {
        scan.detections.extend(detections);
    }
    if let Some(detections) = results.unused {
        scan.detections.extend(detections);
    }
    if let Some(dependency_scan) = results.dep_graph {
        scan.unresolved_dependency_edges = dependency_scan.unresolved_edges;
        scan.unresolved_dependency_edges_by_file = dependency_scan.unresolved_by_file;
        scan.dependency_graph = dependency_scan.snapshot;
        scan.detections.extend(dependency_scan.detections);
    }
    if let Some(detections) = results.drift {
        scan.detections.extend(detections);
    }
    if let Some(detections) = results.agent_signals {
        scan.detections.extend(detections);
    }
    if let Some(flow) = results.dataflow {
        let mut flow = flow?;
        scan.detections.append(&mut flow.detections);
        scan.flow_analysis = flow.summary;
    }
    Ok(())
}
