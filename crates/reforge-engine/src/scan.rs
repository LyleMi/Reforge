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
mod coverage;
mod detection_control;
mod file_analysis;
mod ignore_paths;
mod ignore_policy;
mod plan;
mod progress;
mod signals;
mod walk;

use coverage::coverage;
use detection_control::apply_detection_controls;
pub(crate) use ignore_paths::IgnorePaths;
use plan::collect_source_scan_plan;
pub(crate) use progress::{NoopProgress, ProgressSink};
use signals::ScanSignalContext;
pub(crate) use walk::decode_source_bytes;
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
            && rule_registry()
                .iter()
                .any(|spec| spec.requires_ast && self.wants(spec.kind))
    }

    pub(super) fn should_parse_path(self, path: &Path) -> bool {
        file_analysis::is_parseable_source(path) && self.needs_codebase_ast()
    }
}

#[derive(Debug, Default)]
pub(super) struct SourceOverrides {
    entries: BTreeMap<String, (PathBuf, Option<Vec<u8>>)>,
}

impl SourceOverrides {
    pub(super) fn new(
        raw: &BTreeMap<PathBuf, Option<Vec<u8>>>,
        root: &Path,
        raw_root: Option<&Path>,
    ) -> Self {
        let norm_root = crate::pathing::normalize_lookup_path(root);
        let norm_raw_root = raw_root.and_then(normalize_raw_root_for_overrides);
        let mut entries = BTreeMap::new();
        for (path, content) in raw {
            let clean = normalize_override_path(path, &norm_root, norm_raw_root.as_deref());
            entries.insert(override_lookup_key(&clean), (clean, content.clone()));
        }
        Self { entries }
    }

    pub(super) fn get(&self, path: &Path) -> Option<&Option<Vec<u8>>> {
        let clean = crate::pathing::normalize_lookup_path(path);
        self.entries
            .get(&override_lookup_key(&clean))
            .map(|(_, content)| content)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&PathBuf, &Option<Vec<u8>>)> {
        self.entries.values().map(|(path, content)| (path, content))
    }
}

pub(super) fn override_lookup_key(path: &Path) -> String {
    let text = crate::pathing::display_path(path);
    if cfg!(windows) {
        text.to_ascii_lowercase()
    } else {
        text
    }
}

fn normalize_raw_root_for_overrides(raw_root: &Path) -> Option<PathBuf> {
    let stripped = crate::pathing::strip_verbatim_prefix(raw_root);
    if crate::pathing::is_normalized_absolute(&crate::pathing::display_path(&stripped)) {
        Some(crate::pathing::normalize_lookup_path(&stripped))
    } else {
        std::env::current_dir().ok().map(|cwd| {
            let cwd_stripped = crate::pathing::strip_verbatim_prefix(&cwd);
            crate::pathing::normalize_lookup_path(&cwd_stripped.join(&stripped))
        })
    }
}

fn normalize_override_path(path: &Path, norm_root: &Path, norm_raw_root: Option<&Path>) -> PathBuf {
    let stripped = crate::pathing::strip_verbatim_prefix(path);
    if let Some(rel) = crate::pathing::strip_root_prefix(&stripped, norm_root) {
        return crate::pathing::normalize_lookup_path(&norm_root.join(rel));
    }
    if let Some(raw_root) = norm_raw_root
        && let Some(rel) = crate::pathing::strip_root_prefix(&stripped, raw_root)
    {
        return crate::pathing::normalize_lookup_path(&norm_root.join(rel));
    }
    if crate::pathing::is_normalized_absolute(&crate::pathing::display_path(&stripped)) {
        crate::pathing::normalize_lookup_path(&stripped)
    } else {
        crate::pathing::normalize_lookup_path(&norm_root.join(stripped))
    }
}

pub(crate) fn run_with_plan_and_overrides(
    effective: &ResolvedConfig,
    progress: &mut dyn ProgressSink,
    plan: ExecutionPlan,
    source_overrides: &BTreeMap<PathBuf, Option<Vec<u8>>>,
    raw_root: Option<&Path>,
) -> Result<RunResult> {
    let root = crate::pathing::resolve_scan_root(&effective.args.path)?;
    let normalized_overrides = SourceOverrides::new(source_overrides, &root, raw_root);
    run_with_effective(progress, plan, root, effective, &normalized_overrides)
}

fn run_with_effective(
    progress: &mut dyn ProgressSink,
    plan: ExecutionPlan,
    root: PathBuf,
    effective: &ResolvedConfig,
    source_overrides: &SourceOverrides,
) -> Result<RunResult> {
    let started_at = Instant::now();
    let source_revision = crate::pathing::git_revision(&root);
    let mut scan = collect_scan_observations(&root, effective, plan, progress, source_overrides)?;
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
    source_overrides: &SourceOverrides,
) -> Result<WorkspaceIndex> {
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
    Ok(scan)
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
