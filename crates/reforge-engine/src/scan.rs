use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Result;

use crate::config::{ConfigSuppression, ResolvedConfig};
use crate::index::{ParsedSourceFile, SourceFile};
use crate::manifest::{analysis_name, rule_registry};
use crate::model::{
    DependencyGraphSnapshot, DetectedEvidence, ParseFailure, RawMetrics, Rule, RunResult, RunStats,
    RunSummary, SourceFailure, SuppressionSummary,
};

mod anchors;
mod churn;
mod coverage;
mod detection_control;
mod file_analysis;
mod ignore_paths;
mod ignore_policy;
mod plan;
mod progress;
mod signals;
mod walk;

use churn::collect_churn_metrics;
use coverage::coverage;
use detection_control::apply_detection_controls;
pub(crate) use ignore_paths::IgnorePaths;
use plan::collect_source_scan_plan;
pub(crate) use progress::{NoopProgress, ProgressSink};
use signals::ScanSignalContext;
use walk::scan_sources;

pub(crate) const DEFAULT_EXCLUDED_DIRS: &[&str] = &[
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
}

#[derive(Debug, Default)]
struct WorkspacePlan {
    ignore_policy_digest: String,
    source_files: Vec<PathBuf>,
    source_failures: Vec<SourceFailure>,
    directory_source_files: BTreeMap<PathBuf, usize>,
    directories_scanned: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExecutionPlan {
    pub codebase: bool,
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
        self.codebase
            && (self.parse_all_codebase
                || rule_registry()
                    .iter()
                    .any(|spec| spec.requires_ast && self.wants(spec.kind)))
    }

    pub(super) fn should_parse_path(self, path: &Path) -> bool {
        file_analysis::is_parseable_source(path) && self.needs_codebase_ast()
    }
}

pub(crate) fn run_with_plan_and_overrides(
    effective: &ResolvedConfig,
    progress: &mut dyn ProgressSink,
    plan: ExecutionPlan,
    source_overrides: &BTreeMap<PathBuf, Option<String>>,
) -> Result<RunResult> {
    let root = crate::pathing::resolve_scan_root(&effective.args.path)?;
    let normalized_overrides = normalize_source_overrides(source_overrides);
    run_with_effective(progress, plan, root, effective, &normalized_overrides)
}

fn normalize_source_overrides(
    raw: &BTreeMap<PathBuf, Option<String>>,
) -> BTreeMap<PathBuf, Option<String>> {
    raw.iter()
        .map(|(path, content)| {
            let clean = crate::pathing::normalize_lookup_path(
                &crate::pathing::strip_verbatim_prefix(path),
            );
            (clean, content.clone())
        })
        .collect()
}

fn run_with_effective(
    progress: &mut dyn ProgressSink,
    plan: ExecutionPlan,
    root: PathBuf,
    effective: &ResolvedConfig,
    source_overrides: &BTreeMap<PathBuf, Option<String>>,
) -> Result<RunResult> {
    let started_at = Instant::now();
    let source_revision = crate::pathing::git_revision(&root);
    let (mut scan, churn_summary) =
        collect_scan_observations(&root, effective, plan, progress, source_overrides)?;
    scan.detections.retain(|detection| {
        analysis_name(detection.kind) != reforge_schema::ANALYSIS_CODEBASE
            || plan.wants(detection.kind)
    });
    anchors::assign_stable_anchors(
        &mut scan.detections,
        &scan.raw_metrics,
        &scan.codebase_sources,
        &scan.parsed_sources,
    );
    let suppression_summary =
        apply_post_score_detection_controls(&mut scan, &root, &effective.suppressions)?;
    let manifest = rule_registry();
    let mut rule_execution = coverage(&scan, manifest, !effective.architecture.is_empty());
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

    let summary = RunSummary {
        scanned_files: scan.stats.source_files_analyzed,
        detected_evidence_count: scan.detections.len(),
        duration_ms: if effective.args.reproducible {
            0
        } else {
            started_at.elapsed().as_millis()
        },
        churn: churn_summary,
    };

    finish_progress(progress, &summary);

    Ok(RunResult {
        ignore_policy_digest: scan.ignore_policy_digest.clone(),
        source_revision,
        summary,
        stats: scan.stats,
        raw_metrics: scan.raw_metrics,
        suppression_summary,
        parse_failures: scan.parse_failures,
        source_failures: scan.source_failures,
        rule_execution,
        detected_evidence: scan.detections,
    })
}

fn collect_scan_observations(
    root: &Path,
    effective: &ResolvedConfig,
    plan: ExecutionPlan,
    progress: &mut dyn ProgressSink,
    source_overrides: &BTreeMap<PathBuf, Option<String>>,
) -> Result<(WorkspaceIndex, crate::model::ChurnSummary)> {
    let args = &effective.args;
    let architecture = &effective.architecture;
    let mut scan = WorkspaceIndex::default();
    let source_plan = collect_source_scan_plan(root, args, source_overrides)?;
    let total_source_files = progress
        .wants_detailed_progress()
        .then_some(source_plan.source_files.len());
    progress::report_scan_start(progress, root, total_source_files);
    scan_sources(
        root,
        source_plan,
        plan,
        total_source_files,
        progress,
        source_overrides,
        &mut scan,
    )?;
    ScanSignalContext {
        root,
        args,
        architecture,
        plan,
        progress,
        scan: &mut scan,
    }
    .run()?;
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
    Ok((scan, churn))
}

fn finish_progress(progress: &mut dyn ProgressSink, summary: &RunSummary) {
    progress.report(&format!(
        "Finished scan: {} files, {} detections",
        summary.scanned_files, summary.detected_evidence_count
    ));
    progress.finish();
}

fn apply_post_score_detection_controls(
    scan: &mut WorkspaceIndex,
    root: &Path,
    suppressions: &[ConfigSuppression],
) -> Result<SuppressionSummary> {
    let telemetry = apply_detection_controls(
        &mut scan.detections,
        &scan.codebase_sources,
        &scan.parsed_sources,
        root,
        suppressions,
    )?;
    Ok(telemetry.suppression_summary)
}
