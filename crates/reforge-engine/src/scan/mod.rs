use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Result;

use crate::detectors::dependency_graph::scan_dependency_graph_report;
use crate::detectors::drift::{ConceptDriftOptions, scan_concept_drift_selected};
use crate::detectors::manifest::rule_registry;
use crate::detectors::similarity::{
    SimilarFunctionOptions, SimilarityComparisonStats,
    scan_parsed_similar_functions_report_with_progress,
};
use crate::detectors::structure::{
    StructureOptions, collect_raw_structure_metrics, is_supported_structure_source,
};
use crate::detectors::unused_functions::{UnusedFunctionOptions, scan_parsed_unused_functions};
use crate::execution::EffectiveConfig;
use crate::index::{ParsedSourceFile, SourceFile};
use crate::model::{
    DependencyGraphSnapshot, DetectedEvidence, FlowAnalysisSummary, ParseFailure, RawMetrics, Rule,
    RunResult, RunStats, RunSummary, SourceFailure, SuppressionSummary,
};
use crate::pathing::display_path;

mod anchors;
mod churn;
pub(crate) mod config;
mod coverage;
mod detection_control;
mod ignore_paths;
mod ignore_policy;
pub(crate) mod paths;
mod plan;
mod progress;
mod signals;
mod thresholds;
mod walk;

use churn::collect_churn_metrics;
use config::{ConfigFile, ConfigSuppression, effective_scan_config_with};
use coverage::{CoverageProjectionInput, coverage};
use detection_control::apply_detection_controls;
pub(crate) use ignore_paths::IgnorePaths;
use plan::{
    collect_source_scan_plan, collect_source_scan_plan_with, is_supported_source,
    should_scan_source_file_in_root,
};
pub(crate) use progress::{NoopProgress, ProgressSink};
use signals::ScanSignalContext;
use walk::{
    ScanSimilarityProgress, WorkspaceScanOptions, report_scan_start, resolve_scan_root,
    scan_sources,
};

const DEFAULT_EXCLUDED_DIRS: &[&str] = &[
    "node_modules",
    "dist",
    "build",
    "out",
    "target",
    "coverage",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".vite",
    ".lake",
    "Library",
    "Temp",
    "Logs",
    "UserSettings",
    "obj",
];

/// Codebase rules that require Tree-sitter AST parsing (either for detector logic,
/// AST comment nodes, or function/type coverage observations).
const CODEBASE_AST_RULES: &[Rule] = &[
    Rule::LongFunction,
    Rule::ComplexFunction,
    Rule::DeepNesting,
    Rule::ManyParameters,
    Rule::LargeType,
    Rule::LargePublicSurface,
    Rule::ImportHeavyFile,
    Rule::FunctionProliferation,
    Rule::LowModuleCohesion,
    Rule::RedefinedName,
    Rule::RepeatedLiteral,
    Rule::RepeatedErrorPattern,
    Rule::TestDuplication,
    Rule::HappyPathOnlyTests,
    Rule::FileNamingDrift,
    Rule::DirectoryDrift,
    Rule::DataClump,
    Rule::SimilarFunctions,
    Rule::UnusedFunction,
    Rule::CommentHygiene,
    Rule::DebtMarker,
    Rule::ParallelImplementation,
    Rule::ShadowedAbstraction,
    Rule::DuplicateTypeShape,
    Rule::VocabularyDrift,
    Rule::SplitResourceOwnership,
    Rule::IgnoredBoundaryInput,
    Rule::DeviantEntryGuard,
    Rule::AntiGaming,
    Rule::ArchitectureContract,
];

#[derive(Debug, Default)]
struct WorkspaceIndex {
    ignore_policy_digest: String,
    detections: Vec<DetectedEvidence>,
    parsed_sources: Vec<ParsedSourceFile>,
    codebase_sources: Vec<SourceFile>,
    raw_metrics: RawMetrics,
    dependency_graph: DependencyGraphSnapshot,
    stats: RunStats,
    parse_failures: Vec<ParseFailure>,
    source_failures: Vec<SourceFailure>,
    unresolved_dependency_edges: usize,
    unresolved_dependency_edges_by_file: BTreeMap<String, usize>,
    flow_analysis: FlowAnalysisSummary,
    similarity_comparisons: SimilarityComparisonStats,
    emitted_by_kind: BTreeMap<Rule, usize>,
}

#[derive(Debug, Default)]
struct WorkspacePlan {
    ignore_policy_digest: String,
    source_files: Vec<PathBuf>,
    directory_source_files: BTreeMap<PathBuf, usize>,
    directories_scanned: usize,
}

pub(crate) fn comment_source_paths(root: &Path, args: &EffectiveConfig) -> Result<Vec<PathBuf>> {
    if root.is_file() {
        let base = root.parent().unwrap_or(root);
        let ignores = IgnorePaths::new(&args.filters.ignore_paths)?;
        return Ok(
            if should_scan_source_file_in_root(root, args)
                && !ignores.matches(root, base)
                && (args.filters.include_hidden
                    || !root
                        .file_name()
                        .is_some_and(|name| name.to_string_lossy().starts_with('.')))
            {
                vec![root.to_path_buf()]
            } else {
                vec![]
            },
        );
    }
    let mut paths = collect_source_scan_plan_with(
        root,
        args,
        |path| is_supported_source(path) || crate::lang::comments::supported(path),
        false,
    )?
    .source_files;
    paths.sort();
    Ok(paths)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExecutionPlan {
    pub codebase: bool,
    pub dataflow: bool,
    pub materialize_flow_ir: bool,
    pub collect_raw_metrics: bool,
    pub parse_all_codebase: bool,
    pub selected_rules: [bool; Rule::ALL.len()],
}

impl ExecutionPlan {
    pub(super) fn wants(self, rule: Rule) -> bool {
        self.codebase && self.selected_rules[rule as usize]
    }

    pub(super) fn wants_any(self, rules: &[Rule]) -> bool {
        rules.iter().any(|rule| self.wants(*rule))
    }

    pub(super) fn needs_codebase_ast(self) -> bool {
        self.codebase && (self.parse_all_codebase || self.wants_any(CODEBASE_AST_RULES))
    }

    pub(super) fn should_parse_path(self, path: &Path) -> bool {
        if !is_supported_structure_source(path) {
            return false;
        }
        if self.needs_codebase_ast() {
            return true;
        }
        self.dataflow
            && matches!(
                crate::lang::language_name_for_path(path),
                Some("rust" | "javascript" | "typescript" | "tsx" | "python")
            )
    }
}

pub(crate) struct MapSnapshot {
    pub(crate) parsed_sources: Vec<ParsedSourceFile>,
    pub(crate) codebase_sources: Vec<SourceFile>,
    pub(crate) dependency_graph: DependencyGraphSnapshot,
    pub(crate) dependency_cycles: Vec<Vec<String>>,
    pub(crate) file_locs: Vec<(String, usize)>,
    pub(crate) stats: RunStats,
    pub(crate) parse_failures: Vec<ParseFailure>,
    pub(crate) source_failures: Vec<SourceFailure>,
}

pub(crate) fn collect_map_snapshot(args: &EffectiveConfig) -> Result<MapSnapshot> {
    let root = resolve_scan_root(args)?;
    let mut scan = WorkspaceIndex::default();
    let mut progress = NoopProgress;
    let source_plan = collect_source_scan_plan_with(&root, args, is_supported_source, false)?;
    let plan = ExecutionPlan {
        codebase: true,
        dataflow: false,
        materialize_flow_ir: false,
        collect_raw_metrics: false,
        parse_all_codebase: true,
        selected_rules: [false; Rule::ALL.len()],
    };
    scan_sources(
        source_plan,
        args,
        WorkspaceScanOptions {
            execution: plan,
            total_source_files: None,
        },
        &mut progress,
        &mut scan,
    )?;
    let dependency_scan = scan_dependency_graph_report(&scan.codebase_sources, &root);
    scan.dependency_graph = dependency_scan.snapshot;
    scan.detections.extend(dependency_scan.detections);
    paths::relativize_scan_paths(&root, &mut scan);

    let dependency_cycles = scan
        .detections
        .iter()
        .filter(|det| det.kind == Rule::DependencyCycle)
        .map(|det| {
            det.related_locations
                .iter()
                .map(|loc| loc.path.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let mut file_locs = scan
        .raw_metrics
        .files
        .iter()
        .filter(|metric| !metric.is_test)
        .map(|metric| (metric.path.clone(), metric.loc))
        .collect::<Vec<_>>();
    file_locs.sort_by(|left, right| right.1.cmp(&left.1).then(left.0.cmp(&right.0)));

    Ok(MapSnapshot {
        parsed_sources: scan.parsed_sources,
        codebase_sources: scan.codebase_sources,
        dependency_graph: scan.dependency_graph,
        dependency_cycles,
        file_locs,
        stats: scan.stats,
        parse_failures: scan.parse_failures,
        source_failures: scan.source_failures,
    })
}

pub(crate) fn run_with_plan_and_config(
    args: &EffectiveConfig,
    progress: &mut dyn ProgressSink,
    plan: ExecutionPlan,
    config: &ConfigFile,
) -> Result<RunResult> {
    let root = resolve_scan_root(args)?;
    let effective = effective_scan_config_with(args, Some(config))?;
    run_with_effective(args, progress, plan, root, effective)
}

fn run_with_effective(
    args: &EffectiveConfig,
    progress: &mut dyn ProgressSink,
    plan: ExecutionPlan,
    root: PathBuf,
    effective: config::ResolvedConfig,
) -> Result<RunResult> {
    let started_at = Instant::now();
    let source_revision = crate::provenance::git_revision(&root);
    let (mut scan, churn_summary) = collect_scan_observations(&root, &effective, plan, progress)?;
    scan.detections.retain(|detection| {
        crate::detectors::manifest::analysis_name(detection.kind)
            != reforge_schema::ANALYSIS_CODEBASE
            || plan.wants(detection.kind)
    });
    anchors::assign_stable_anchors(
        &mut scan.detections,
        &scan.raw_metrics,
        &scan.codebase_sources,
        &scan.parsed_sources,
    );
    scan.emitted_by_kind = counts_by_kind(&scan.detections);
    let post_score_controls =
        apply_post_score_detection_controls(&mut scan, &root, &effective.suppressions)?;
    let manifest = rule_registry();
    let mut rule_execution =
        project_scan_coverage(&scan, manifest, !effective.architecture.is_empty());
    for spec in manifest
        .iter()
        .filter(|spec| spec.analysis == reforge_schema::ANALYSIS_CODEBASE && !plan.wants(spec.kind))
    {
        if let Some(receipt) = rule_execution.get_mut(&spec.kind) {
            receipt.status = reforge_schema::CoverageStatus::NotApplicable;
            receipt.observations.clear();
            receipt.limitations.clear();
        }
    }

    let summary = build_run_summary(RunSummaryInput {
        scan: &scan,
        controls: &post_score_controls,
        churn: churn_summary,
        duration_ms: if args.reproducible {
            0
        } else {
            started_at.elapsed().as_millis()
        },
    });

    finish_progress(progress, &summary);

    Ok(RunResult {
        ignore_policy_digest: scan.ignore_policy_digest.clone(),
        source_revision,
        summary,
        stats: scan.stats,
        raw_metrics: scan.raw_metrics,
        suppression_summary: post_score_controls.suppression_summary,
        flow_analysis: scan.flow_analysis,
        parse_failures: scan.parse_failures,
        source_failures: scan.source_failures,
        rule_execution,
        detected_evidence: scan.detections,
    })
}

fn project_scan_coverage(
    scan: &WorkspaceIndex,
    manifest: &[crate::model::RuleSpec],
    architecture_configured: bool,
) -> BTreeMap<Rule, reforge_schema::RuleExecution> {
    coverage(CoverageProjectionInput {
        manifest,
        stats: &scan.stats,
        source_files: &scan.codebase_sources,
        parsed_sources: &scan.parsed_sources,
        functions: &scan.raw_metrics.functions,
        types: &scan.raw_metrics.types,
        dependency_nodes: &scan.dependency_graph.nodes,
        parse_failures: &scan.parse_failures,
        source_failures: &scan.source_failures,
        unresolved_dependency_edges: scan.unresolved_dependency_edges,
        flow_analysis: &scan.flow_analysis,
        similarity_comparisons: &scan.similarity_comparisons,
        architecture_configured,
    })
}

fn collect_scan_observations(
    root: &Path,
    effective: &config::ResolvedConfig,
    plan: ExecutionPlan,
    progress: &mut dyn ProgressSink,
) -> Result<(WorkspaceIndex, crate::model::ChurnSummary)> {
    let args = &effective.args;
    let data_flow = &effective.data_flow;
    let architecture = &effective.architecture;
    let mut scan = WorkspaceIndex::default();
    let source_plan = collect_source_scan_plan(root, args)?;
    let total_source_files = progress
        .wants_detailed_progress()
        .then_some(source_plan.source_files.len());
    report_scan_start(progress, root, total_source_files);
    scan_sources(
        source_plan,
        args,
        WorkspaceScanOptions {
            execution: plan,
            total_source_files,
        },
        progress,
        &mut scan,
    )?;
    ScanSignalContext {
        root,
        args,
        data_flow,
        architecture,
        plan,
        progress,
        scan: &mut scan,
    }
    .run()?;
    if plan.collect_raw_metrics {
        merge_structure_raw_metrics(&mut scan.raw_metrics, &scan.parsed_sources);
    }
    let churn = if plan.codebase && plan.collect_raw_metrics {
        collect_churn_metrics(root, args, &mut scan.raw_metrics)?
    } else {
        crate::model::ChurnSummary {
            mode: crate::execution::ChurnMode::Off,
            enabled: false,
            status: "disabled".into(),
            reason: Some(if !plan.codebase {
                "Codebase analysis was not selected".into()
            } else {
                "churn collection skipped when metrics output is not requested".into()
            }),
            window_days: 0,
            max_commit_lines: 0,
        }
    };
    paths::relativize_scan_paths(root, &mut scan);
    Ok((scan, churn))
}

struct RunSummaryInput<'a> {
    scan: &'a WorkspaceIndex,
    controls: &'a PostScoreControls,
    churn: crate::model::ChurnSummary,
    duration_ms: u128,
}

fn build_run_summary(input: RunSummaryInput<'_>) -> RunSummary {
    RunSummary {
        scanned_files: input.scan.stats.source_files_analyzed,
        detected_evidence_count: input.scan.detections.len(),
        similar_function_group_count: input.controls.similar_function_group_count,
        duration_ms: input.duration_ms,
        churn: input.churn,
    }
}

fn finish_progress(progress: &mut dyn ProgressSink, summary: &RunSummary) {
    progress.report(&format!(
        "Finished scan: {} files, {} detections",
        summary.scanned_files, summary.detected_evidence_count
    ));
    progress.finish();
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PostScoreControls {
    similar_function_group_count: usize,
    suppression_summary: SuppressionSummary,
}

fn apply_post_score_detection_controls(
    scan: &mut WorkspaceIndex,
    root: &Path,
    suppressions: &[ConfigSuppression],
) -> Result<PostScoreControls> {
    let telemetry = apply_detection_controls(
        &mut scan.detections,
        &scan.codebase_sources,
        root,
        suppressions,
    )?;
    let similar_function_group_count = scan
        .detections
        .iter()
        .filter(|detection| detection.kind == Rule::SimilarFunctions)
        .count();
    Ok(PostScoreControls {
        similar_function_group_count,
        suppression_summary: telemetry.suppression_summary,
    })
}

fn counts_by_kind(detections: &[DetectedEvidence]) -> BTreeMap<Rule, usize> {
    let mut counts = BTreeMap::new();
    for detection in detections {
        *counts.entry(detection.kind).or_insert(0) += 1;
    }
    counts
}

/// Enrich outline metrics in-place with detailed structural metrics when
/// `--metrics-output` is requested without altering function or type counts.
fn merge_structure_raw_metrics(raw_metrics: &mut RawMetrics, parsed_sources: &[ParsedSourceFile]) {
    let structure_metrics = collect_raw_structure_metrics(parsed_sources);
    let mut file_by_path = BTreeMap::new();
    let mut fn_by_key = BTreeMap::new();
    let mut type_by_key = BTreeMap::new();

    for metric in structure_metrics {
        for function in metric.functions {
            fn_by_key.insert(
                (function.path.clone(), function.line, function.name.clone()),
                (
                    function.complexity,
                    function.nesting_depth,
                    function.parameter_count,
                ),
            );
        }
        for ty in metric.types {
            type_by_key.insert((ty.path.clone(), ty.line, ty.name.clone()), ty.member_count);
        }
        file_by_path.insert(metric.path, (metric.imports, metric.public_items));
    }

    for file_metric in &mut raw_metrics.files {
        if let Some(&(imports, public_items)) = file_by_path.get(&file_metric.path) {
            file_metric.imports = imports;
            file_metric.public_items = public_items;
        }
    }
    for function in &mut raw_metrics.functions {
        if let Some(&(complexity, nesting_depth, parameter_count)) =
            fn_by_key.get(&(function.path.clone(), function.line, function.name.clone()))
        {
            function.complexity = complexity;
            function.nesting_depth = nesting_depth;
            function.parameter_count = parameter_count;
        }
    }
    for ty in &mut raw_metrics.types {
        if let Some(&member_count) = type_by_key.get(&(ty.path.clone(), ty.line, ty.name.clone())) {
            ty.member_count = member_count;
        }
    }
}
