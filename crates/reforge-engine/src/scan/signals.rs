use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Result;

use crate::config::ArchitectureConfig;
use crate::detectors::{
    StructureOptions, collect_raw_structure_metrics, scan_parsed_dependency_graph_report,
};
use crate::execution::EffectiveConfig;

use super::progress::ProgressSink;
use super::{ExecutionPlan, WorkspaceIndex};

mod parallel;
use parallel::{StageSelection, run_parallel_stages};

pub(super) struct ScanSignalContext<'a> {
    pub(super) root: &'a Path,
    pub(super) args: &'a EffectiveConfig,
    pub(super) architecture: &'a ArchitectureConfig,
    pub(super) plan: ExecutionPlan,
    pub(super) progress: &'a mut dyn ProgressSink,
    pub(super) scan: &'a mut WorkspaceIndex,
}

impl ScanSignalContext<'_> {
    pub(super) fn run(&mut self) -> Result<()> {
        let stages = StageSelection::from_plan(self.plan);
        let parallel_workers = std::thread::available_parallelism()
            .map(usize::from)
            .unwrap_or(1);

        if stages.count() >= 2 && parallel_workers > 1 {
            run_parallel_stages(self, stages)?;
        } else {
            run_serial_stages(self, stages)?;
        }

        // Run macro-architecture rules after the parallel stage pool so
        // `ctx.scan.dependency_graph` is already populated without duplicate building.
        if self
            .plan
            .wants_any(crate::detectors::macro_architecture::RULES)
        {
            scan_macro_architecture_signals(self);
        }

        if self.plan.collect_raw_metrics {
            merge_structure_raw_metrics(self.scan);
        }

        Ok(())
    }
}

/// Enrich outline metrics in-place with detailed structural metrics when
/// `--metrics-output` is requested without altering function or type counts.
fn merge_structure_raw_metrics(scan: &mut WorkspaceIndex) {
    let structure_metrics = collect_raw_structure_metrics(&scan.parsed_sources);
    let mut file_by_path = BTreeMap::new();
    let mut fns_by_path = BTreeMap::<String, std::collections::VecDeque<_>>::new();
    let mut types_by_path = BTreeMap::<String, std::collections::VecDeque<_>>::new();

    for metric in structure_metrics {
        let fn_queue = fns_by_path.entry(metric.path.clone()).or_default();
        for function in metric.functions {
            fn_queue.push_back((
                function.line,
                function.complexity,
                function.nesting_depth,
                function.parameter_count,
            ));
        }
        let type_queue = types_by_path.entry(metric.path.clone()).or_default();
        for ty in metric.types {
            type_queue.push_back((ty.line, ty.member_count));
        }
        file_by_path.insert(metric.path, (metric.imports, metric.public_items));
    }

    for file_metric in &mut scan.raw_metrics.files {
        if let Some(&(imports, public_items)) = file_by_path.get(&file_metric.path) {
            file_metric.imports = imports;
            file_metric.public_items = public_items;
        }
    }
    for function in &mut scan.raw_metrics.functions {
        if let Some(queue) = fns_by_path.get_mut(&function.path)
            && let Some(pos) = queue.iter().position(|(line, ..)| *line == function.line)
            && let Some((_, complexity, nesting_depth, parameter_count)) = queue.remove(pos)
        {
            function.complexity = complexity;
            function.nesting_depth = nesting_depth;
            function.parameter_count = parameter_count;
        }
    }
    for ty in &mut scan.raw_metrics.types {
        if let Some(queue) = types_by_path.get_mut(&ty.path)
            && let Some(pos) = queue.iter().position(|(line, _)| *line == ty.line)
            && let Some((_, member_count)) = queue.remove(pos)
        {
            ty.member_count = member_count;
        }
    }
}

fn run_serial_stages(ctx: &mut ScanSignalContext<'_>, stages: StageSelection) -> Result<()> {
    if stages.file_hygiene {
        ctx.scan
            .detections
            .extend(crate::detectors::file_hygiene::scan_file_hygiene(
                &ctx.scan.codebase_sources,
                ctx.args.thresholds.max_file_lines,
                |rule| ctx.plan.wants(rule),
            ));
    }
    if stages.structure {
        scan_structural_signals(ctx)?;
    }
    if stages.duplicate_files {
        ctx.scan
            .detections
            .extend(crate::detectors::duplicate_files::scan(
                &ctx.scan.codebase_sources,
                ctx.args.min_duplicate_file_lines,
            ));
    }
    if stages.dep_graph {
        scan_dependency_graph_signals(ctx);
    }
    if stages.agent_signals {
        scan_agent_signals(ctx);
    }
    Ok(())
}

fn scan_dependency_graph_signals(ctx: &mut ScanSignalContext<'_>) {
    ctx.progress.report(&format!(
        "Analyzing dependency graph in {} files",
        ctx.scan.codebase_sources.len()
    ));
    let dependency_scan = scan_parsed_dependency_graph_report(
        &ctx.scan.codebase_sources,
        &ctx.scan.parsed_sources,
        ctx.root,
    );
    ctx.scan.unresolved_dependency_edges = dependency_scan.unresolved_edges;
    ctx.scan.unresolved_dependency_edges_by_file = dependency_scan.unresolved_by_file;
    ctx.scan.dependency_graph = dependency_scan.snapshot;
    ctx.scan.detections.extend(dependency_scan.detections);
}

fn scan_agent_signals(ctx: &mut ScanSignalContext<'_>) {
    ctx.progress.report(&format!(
        "Analyzing semantic and contract signals in {} files",
        ctx.scan.codebase_sources.len()
    ));
    let facts = crate::facts::extract_workspace_facts(
        ctx.root,
        &ctx.scan.parsed_sources,
        &ctx.scan.codebase_sources,
    );
    ctx.scan
        .detections
        .extend(crate::detectors::agent_signals::scan_agent_signals(
            &facts,
            ctx.architecture,
            |rule| ctx.plan.wants(rule),
        ));
}

fn scan_structural_signals(ctx: &mut ScanSignalContext<'_>) -> Result<()> {
    ctx.progress.report(&format!(
        "Analyzing structural signals in {} files",
        ctx.scan.parsed_sources.len()
    ));
    let structure_options = build_structure_options(ctx.args);
    ctx.scan
        .detections
        .extend(crate::detectors::structure::scan_parsed_structure(
            &ctx.scan.parsed_sources,
            &structure_options,
        )?);
    Ok(())
}

fn scan_macro_architecture_signals(ctx: &mut ScanSignalContext<'_>) {
    ctx.progress.report(&format!(
        "Analyzing macro-architecture signals in {} files",
        ctx.scan.parsed_sources.len()
    ));
    ctx.scan.detections.extend(
        crate::detectors::macro_architecture::scan_macro_architecture(
            ctx.root,
            &ctx.scan.parsed_sources,
            &ctx.scan.dependency_graph,
            |rule| ctx.plan.wants(rule),
        ),
    );
}

fn build_structure_options(args: &EffectiveConfig) -> StructureOptions {
    StructureOptions {
        max_function_lines: args.thresholds.max_function_lines,
        max_function_complexity: args.thresholds.max_function_complexity,
        max_nesting_depth: args.thresholds.max_nesting_depth,
        max_type_lines: args.thresholds.max_type_lines,
        max_type_members: args.thresholds.max_type_members,
        include_test_structure: false,
    }
}

#[cfg(test)]
mod dispatch_tests {
    use std::collections::BTreeSet;

    use crate::manifest::rule_registry;
    use crate::model::Rule;

    #[test]
    fn every_codebase_rule_has_exactly_one_detector_dispatch_owner() {
        let mut scheduled = crate::detectors::file_hygiene::RULES.to_vec();
        scheduled.extend_from_slice(crate::detectors::structure::RULES);
        scheduled.extend_from_slice(crate::detectors::agent_signals::RULES);
        scheduled.extend_from_slice(crate::detectors::macro_architecture::RULES);
        scheduled.extend([Rule::DuplicateFile, Rule::DependencyCycle]);
        let unique = scheduled.iter().copied().collect::<BTreeSet<_>>();
        assert_eq!(scheduled.len(), unique.len());
        let registered = rule_registry()
            .iter()
            .filter(|spec| spec.analysis == reforge_schema::ANALYSIS_CODEBASE)
            .map(|spec| spec.kind)
            .collect::<BTreeSet<_>>();
        assert_eq!(unique, registered);
    }
}
