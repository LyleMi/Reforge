use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use reforge_schema::Report;
use serde::{Deserialize, Serialize};

use crate::model::ValidationBasis;
pub use crate::model::{RuleLanguageCapability, RuleMaturity};
use crate::scan::NoopProgress;

mod config;
use config::owner_selected;
pub use config::{
    Analysis, Config, ConfigRelaxation, LayeredConfig, LayeredConfigOptions, ScopeOverrides,
    SurfaceRatchets, ThresholdSettings, diff_config_relaxations,
};

mod presets;
pub use presets::{
    ANTI_GAMING_RULE, ARCHITECTURE_CONTRACT_RULE, COMPLEX_FUNCTION_RULE, DEPENDENCY_CYCLE_RULE,
    EXTRA_CROSS_FILE_RULES, FILE_GROWTH_RULES, LONG_FUNCTION_RULE, SHARED_REUSE_RULES,
    SYMBOL_BODY_RULES, is_test_path, profile_rules,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleObservation {
    pub source: String,
    pub unit: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleMetadata {
    pub rule: String,
    pub analysis: String,
    pub family: String,
    pub subjects: Vec<String>,
    pub observation: RuleObservation,
    pub description: String,
    pub guidance: String,
    pub maturity: RuleMaturity,
    pub semantic_version: String,
    pub validation_basis: String,
    pub default_enabled: bool,
    pub enforceable: bool,
    pub languages: BTreeMap<String, RuleLanguageCapability>,
    pub measurements: Vec<String>,
}

/// Strip Windows `\\?\` / `\\?\UNC\` verbatim path prefixes while preserving normal paths.
pub fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    crate::pathing::strip_verbatim_prefix(path)
}

/// Lexically normalize `.` and `..` path components for deterministic lookup keys
/// without touching the filesystem.
pub fn normalize_lookup_path(path: &Path) -> PathBuf {
    crate::pathing::normalize_lookup_path(path)
}

/// Canonicalize a scan root path and strip any Windows verbatim prefix.
pub fn resolve_scan_root(path: &Path) -> Result<PathBuf> {
    crate::pathing::resolve_scan_root(path)
}

/// Strip `root` from `path` lexically while enforcing path boundaries, Windows
/// case-insensitivity, verbatim-prefix normalization, and rejecting `..` escapes.
pub fn strip_root_prefix(path: &Path, root: &Path) -> Option<PathBuf> {
    crate::pathing::strip_root_prefix(path, root)
}

/// Decode raw source bytes using the engine's canonical UTF-8 / UTF-8-BOM / UTF-16-LE / UTF-16-BE decoder.
pub fn decode_source_bytes(bytes: &[u8]) -> Option<String> {
    crate::scan::decode_source_bytes(bytes).ok()
}

pub mod syntax;

mod report;
use report::build_report;

#[derive(Debug, Clone)]
pub struct AnalyzeOptions {
    pub root: PathBuf,
    pub config: Config,
    pub reproducible: bool,
    pub metrics_output: Option<PathBuf>,
    pub diagnostics_output: Option<PathBuf>,
}

pub fn analyze(options: &AnalyzeOptions) -> Result<Report> {
    analyze_with_overrides(options, &BTreeMap::new())
}

pub fn analyze_with_overrides(
    options: &AnalyzeOptions,
    source_overrides: &BTreeMap<PathBuf, Option<Vec<u8>>>,
) -> Result<Report> {
    let root = crate::pathing::resolve_scan_root(&options.root)?;
    let resolved = options
        .config
        .resolved_config(root.clone(), options.reproducible);
    let mut progress = NoopProgress;
    let scan_plan = crate::scan::ExecutionPlan {
        codebase: options.config.enabled.contains(&Analysis::Codebase),
        collect_raw_metrics: options.metrics_output.is_some(),
        selected_rules: std::array::from_fn(|index| {
            let spec = crate::manifest::rule_spec(crate::model::Rule::ALL[index]);
            options
                .config
                .rule_enabled(&spec.rule, spec.default_enabled)
        }),
    };
    let run = crate::scan::run_with_plan_and_overrides(
        &resolved,
        &mut progress,
        scan_plan,
        source_overrides,
        Some(&options.root),
    )?;
    if let Some(path) = &options.diagnostics_output {
        write_debug_output(
            path,
            &serde_json::json!({
                "schema_version": 1,
                "source_files_discovered": run.stats.source_files_discovered,
                "source_files_analyzed": run.stats.source_files_analyzed,
                "source_failures": run.source_failures,
                "parse_failures": run.parse_failures,
            }),
        )?;
    }
    if let Some(path) = &options.metrics_output {
        write_debug_output(path, &run.raw_metrics)?;
    }
    Ok(build_report(run, &root, &options.config))
}

fn write_debug_output(path: &Path, value: &impl serde::Serialize) -> Result<()> {
    if let Some(parent) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let file = std::fs::File::create(path)
        .with_context(|| format!("failed to create debug output {}", path.display()))?;
    serde_json::to_writer_pretty(file, value)?;
    Ok(())
}

pub fn rules(analyses: &BTreeSet<Analysis>) -> Vec<RuleMetadata> {
    let mut entries = crate::manifest::rule_registry()
        .iter()
        .filter(|entry| owner_selected(analyses, entry.kind))
        .map(|entry| RuleMetadata {
            rule: entry.rule.clone(),
            analysis: entry.analysis.clone(),
            family: entry.family.qualified(&entry.analysis),
            subjects: entry
                .allowed_subjects
                .iter()
                .map(|subject| subject.as_str().to_owned())
                .collect(),
            observation: RuleObservation {
                source: entry.observation_source.source_name().to_owned(),
                unit: entry.observation_source.unit().to_owned(),
            },
            description: entry.description.clone(),
            guidance: entry.family.guidance().to_owned(),
            maturity: entry.maturity,
            semantic_version: entry.semantic_version.clone(),
            validation_basis: validation_basis_label(entry.validation_basis).to_owned(),
            default_enabled: entry.default_enabled,
            enforceable: entry.maturity == RuleMaturity::Stable,
            languages: entry.language_capabilities.clone(),
            measurements: entry.measurements.iter().map(ToString::to_string).collect(),
        })
        .collect::<Vec<_>>();
    entries.sort_by(|left, right| left.rule.cmp(&right.rule));
    entries
}

fn validation_basis_label(basis: ValidationBasis) -> &'static str {
    match basis {
        ValidationBasis::Fixture => "fixture",
        ValidationBasis::Automated => "automated",
        ValidationBasis::Maintainer => "maintainer",
    }
}

#[cfg(test)]
#[path = "api/tests.rs"]
mod tests;
