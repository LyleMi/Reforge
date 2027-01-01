use anyhow::Result;

use crate::detectors::dependency_graph::DependencyGraphScan;
use crate::detectors::structure::StructureScanOutput;
use crate::model::{DetectedEvidence, Rule};

use super::super::ExecutionPlan;
use super::{
    ScanSignalContext, execute_agent_signals_stage, execute_dep_graph_stage,
    execute_duplicate_files_stage, execute_file_hygiene_stage, execute_structure_stage,
};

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

pub(super) struct StageOutputs {
    pub(super) file_hygiene: Option<Vec<DetectedEvidence>>,
    pub(super) structure: Option<Result<StructureScanOutput>>,
    pub(super) duplicate_files: Option<Vec<DetectedEvidence>>,
    pub(super) dep_graph: Option<DependencyGraphScan>,
    pub(super) agent_signals: Option<Vec<DetectedEvidence>>,
}

pub(super) fn run_parallel_stages(
    ctx: &mut ScanSignalContext<'_>,
    stages: StageSelection,
) -> StageOutputs {
    ctx.progress.report(&format!(
        "Analyzing selected signals across {} files",
        ctx.scan.codebase_sources.len()
    ));
    let inputs = ctx.stage_inputs();

    std::thread::scope(|scope| {
        let h_file_hygiene = stages
            .file_hygiene
            .then(|| scope.spawn(move || execute_file_hygiene_stage(inputs)));
        let h_structure = stages
            .structure
            .then(|| scope.spawn(move || execute_structure_stage(inputs)));
        let h_dup = stages
            .duplicate_files
            .then(|| scope.spawn(move || execute_duplicate_files_stage(inputs)));
        let h_dep_graph = stages
            .dep_graph
            .then(|| scope.spawn(move || execute_dep_graph_stage(inputs)));
        let h_agent = stages
            .agent_signals
            .then(|| scope.spawn(move || execute_agent_signals_stage(inputs)));

        StageOutputs {
            file_hygiene: join_stage(h_file_hygiene, "file_hygiene"),
            structure: join_stage(h_structure, "structure"),
            duplicate_files: join_stage(h_dup, "duplicate_files"),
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
