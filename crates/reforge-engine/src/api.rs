use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use reforge_schema::Report;
use serde::{Deserialize, Serialize};

use crate::config::owner_selected;
pub use crate::config::{
    AGENT_GUARD_RULE_PROFILE, Analysis, CONFIG_ACTION, Config, ConfigRelaxation,
    DEFAULT_RULE_PROFILE, FULL_RULE_PROFILE, LayeredConfig, LayeredConfigOptions, SurfaceRatchets,
    diff_config_relaxations,
};
pub use crate::execution::{ScopeConfig as ScopeOverrides, ThresholdSettings};
pub use crate::index::is_test_path;
pub use crate::model::{RuleLanguageCapability, RuleMaturity};

use crate::model::{MetricId, Rule};

pub const ARCHITECTURE_CONTRACT_RULE: &str = Rule::ArchitectureContract.rule_id();
pub const ANTI_GAMING_RULE: &str = Rule::AntiGaming.rule_id();
pub const LONG_FUNCTION_RULE: &str = Rule::LongFunction.rule_id();
pub const COMPLEX_FUNCTION_RULE: &str = Rule::ComplexFunction.rule_id();
pub const DEPENDENCY_CYCLE_RULE: &str = Rule::DependencyCycle.rule_id();

pub const SPAN_METRIC_NAMES: &[&str] =
    &[MetricId::FunctionLoc.as_str(), MetricId::TypeLoc.as_str()];

pub fn analysis_for_rule(rule: &str) -> Option<&'static str> {
    Rule::from_rule_id(rule).map(crate::manifest::analysis_name)
}

pub const SHARED_REUSE_RULES: &[&str] = &[Rule::DuplicateFile.rule_id()];

pub const EXTRA_CROSS_FILE_RULES: &[&str] = &[Rule::DependencyCycle.rule_id()];

pub const SYMBOL_BODY_RULES: &[&str] = &[
    Rule::ComplexFunction.rule_id(),
    Rule::DeepNesting.rule_id(),
    Rule::AntiGaming.rule_id(),
    Rule::LargeType.rule_id(),
    Rule::ArchitectureContract.rule_id(),
];

pub const FILE_GROWTH_RULES: &[&str] = &[Rule::LargeFile.rule_id()];

impl Config {
    pub fn scope_excluded_relative_paths(&self, paths: &[String]) -> Result<BTreeSet<String>> {
        let mut excluded = crate::scan::ignored_relative_paths(&self.scope.ignore_paths, paths)?;
        for path in paths {
            if crate::scan::has_excluded_relative_segment(path, &self.scope) {
                excluded.insert(path.clone());
            }
        }
        Ok(excluded)
    }
}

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

pub use crate::pathing::{
    dir_of_path, normalize_control_path, normalize_lookup_path, resolve_scan_root,
    strip_root_prefix, strip_verbatim_prefix,
};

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
    let scan_plan = crate::scan::ExecutionPlan {
        codebase: options.config.enabled.contains(&Analysis::Codebase),
        collect_raw_metrics: options.metrics_output.is_some(),
        selected_rules: std::array::from_fn(|index| {
            options
                .config
                .is_rule_selected(crate::model::Rule::ALL[index])
        }),
    };
    let run = crate::scan::run_with_plan_and_overrides(
        &root,
        &options.config,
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
            rule: entry.rule.to_owned(),
            analysis: entry.analysis.to_owned(),
            family: entry.family.qualified(entry.analysis),
            subjects: entry
                .allowed_subjects
                .iter()
                .map(|subject| subject.as_str().to_owned())
                .collect(),
            observation: RuleObservation {
                source: entry.observation_source.source_name().to_owned(),
                unit: entry.observation_source.unit().to_owned(),
            },
            description: entry.description.to_owned(),
            guidance: entry.family.guidance().to_owned(),
            maturity: entry.maturity,
            semantic_version: entry.semantic_version.to_owned(),
            validation_basis: entry.validation_basis.to_owned(),
            default_enabled: entry.default_enabled,
            enforceable: entry.maturity == RuleMaturity::Stable,
            languages: entry.language_capabilities(),
            measurements: entry.measurements.iter().map(ToString::to_string).collect(),
        })
        .collect::<Vec<_>>();
    entries.sort_by(|left, right| left.rule.cmp(&right.rule));
    entries
}

#[cfg(test)]
#[path = "api/tests.rs"]
mod tests;
