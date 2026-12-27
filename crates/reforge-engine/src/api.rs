use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use reforge_schema::{
    ANALYSIS_CODEBASE, ANALYSIS_DATAFLOW, AnalysisCoverage, CoverageLimitation, CoverageStatus,
    Evidence, Issue, LanguageCoverage, Location, Measurement, Producer, Report, RuleExecution,
    Subject, SuppressionSummary, Target,
};

mod presets;
pub use presets::{
    PresetDefaults, has_declared_architecture_contracts, ignored_relative_paths, is_test_path,
    preset_defaults, profile_rules,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Analysis {
    Codebase,
    Dataflow,
}

impl Analysis {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Codebase => ANALYSIS_CODEBASE,
            Self::Dataflow => ANALYSIS_DATAFLOW,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct ScopeConfig {
    include_hidden: bool,
    include_generated: bool,
    no_gitignore: bool,
    exclude_tests: bool,
    ignore_paths: Vec<String>,
}

/// Validated public configuration for one analyzer request.
#[derive(Debug, Clone)]
pub struct Config {
    engine: crate::scan::config::ConfigFile,
    enabled: BTreeSet<Analysis>,
    scope: ScopeConfig,
    rules: RuleSelection,
}

#[derive(Debug, Clone, Default)]
struct RuleSelection {
    profile: Option<String>,
    enabled: BTreeSet<String>,
    disabled: BTreeSet<String>,
    enforced: BTreeSet<String>,
}

impl Config {
    pub const DEFAULT_TOML: &'static str = r#"version = 2

[analysis]
enabled = ["codebase"]

[scope]
include-hidden = false
include-generated = false
no-gitignore = false
exclude-tests = false
ignore-paths = []

[rules]
enable = []
disable = []
enforce = []

[codebase]
preset = "balanced"
min-duplicate-file-lines = 20

[dataflow.search]
max-path-steps = 24
max-function-hops = 8
max-module-hops = 8
max-paths-per-source = 100
max-sinks-per-source = 100
work-budget = 100000

[dataflow.relay]
min-function-hops = 4
min-module-hops = 2
min-relay-percent = 90

[dataflow.fan-out]
min-sinks = 4
min-modules = 3
"#;

    pub fn parse_toml(input: &str) -> Result<Self> {
        let value: toml::Value =
            toml::from_str(input).context("failed to parse Reforge engine configuration")?;
        let table = value
            .as_table()
            .context("reforge.toml root must be a table")?;
        let version = table
            .get("version")
            .and_then(toml::Value::as_integer)
            .context("reforge.toml must declare `version = 2`")?;
        if version != 2 {
            bail!("unsupported reforge.toml version {version}; expected version 2");
        }
        validate_public_keys(&value)?;
        validate_public_values(&value)?;
        if value_at(&value, "analysis.lenses").is_some() {
            bail!("`analysis.lenses` was removed; use `analysis.enabled`");
        }
        let enabled = parse_enabled(value_at(&value, "analysis.enabled"))?;
        let scope = parse_scope(&value)?;
        validate_suppressions(&value)?;
        let rules = parse_rule_selection(&value)?;
        Ok(Self {
            engine: crate::scan::config::parse_config_value(&value)?,
            enabled,
            scope,
            rules,
        })
    }

    pub fn defaults() -> Self {
        Self::parse_toml(Self::DEFAULT_TOML).expect("built-in engine configuration must be valid")
    }

    pub fn enabled(&self) -> &BTreeSet<Analysis> {
        &self.enabled
    }

    pub fn set_enabled(&mut self, enabled: BTreeSet<Analysis>) -> Result<()> {
        if enabled.is_empty() {
            bail!("configuration must enable at least one analysis");
        }
        self.enabled = enabled;
        Ok(())
    }

    pub fn rule_profile(&self) -> Option<&str> {
        self.rules.profile.as_deref()
    }

    pub fn disabled_rules(&self) -> &BTreeSet<String> {
        &self.rules.disabled
    }

    pub fn enforced_rules(&self) -> &BTreeSet<String> {
        &self.rules.enforced
    }

    /// Return every rule ID that will run after expanding `rules.profile`,
    /// `rules.enable`, `rules.enforce`, wildcards, defaults, and `rules.disable`.
    pub fn effective_enabled_rules(&self) -> BTreeSet<String> {
        crate::detectors::manifest::rule_registry()
            .iter()
            .filter(|spec| self.rule_enabled(&spec.rule, spec.default_enabled))
            .map(|spec| spec.rule.clone())
            .collect()
    }

    pub fn apply_scope_overrides(
        &mut self,
        include_hidden: bool,
        include_generated: bool,
        no_gitignore: bool,
        exclude_tests: bool,
        ignore_paths: &[String],
    ) {
        self.scope.include_hidden |= include_hidden;
        self.scope.include_generated |= include_generated;
        self.scope.no_gitignore |= no_gitignore;
        self.scope.exclude_tests |= exclude_tests;
        for path in ignore_paths {
            if !self.scope.ignore_paths.contains(path) {
                self.scope.ignore_paths.push(path.clone());
            }
        }
    }

    fn rule_enabled(&self, rule: &str, default_enabled: bool) -> bool {
        !self.rules.disabled.contains(rule)
            && (self.rules.enabled.contains(rule)
                || self.rules.enforced.contains(rule)
                || default_enabled)
    }

    fn rule_enforced(&self, rule: &str) -> bool {
        !self.rules.disabled.contains(rule) && self.rules.enforced.contains(rule)
    }
}

struct ParsedRuleList {
    explicit: BTreeSet<String>,
    expanded: BTreeSet<String>,
}

fn parse_rule_selection(value: &toml::Value) -> Result<RuleSelection> {
    let registered = crate::detectors::manifest::rule_registry()
        .iter()
        .map(|entry| (entry.rule.as_str(), entry))
        .collect::<BTreeMap<_, _>>();
    let profile = value_at(value, "rules.profile")
        .and_then(toml::Value::as_str)
        .map(str::to_owned);
    let mut enabled = profile
        .as_deref()
        .and_then(profile_rules)
        .unwrap_or_default()
        .into_iter()
        .collect::<BTreeSet<_>>();

    let parsed_enable = parse_rule_list(value, "rules.enable", &registered, false)?;
    let parsed_disable = parse_rule_list(value, "rules.disable", &registered, false)?;
    let parsed_enforce = parse_rule_list(value, "rules.enforce", &registered, true)?;

    validate_disjoint_rule_sets(
        &parsed_enable.explicit,
        &parsed_disable.explicit,
        &parsed_enforce.explicit,
    )?;

    for rule in &parsed_enforce.explicit {
        let entry = registered
            .get(rule.as_str())
            .expect("enforced rule was validated against registry");
        if entry.maturity != crate::model::RuleMaturity::Stable {
            bail!("rules.enforce only accepts stable rules; `{rule}` is preview");
        }
    }

    enabled.extend(parsed_enable.expanded);
    let disabled = parsed_disable.expanded;
    let mut enforced = parsed_enforce.expanded;

    // `disable` overrides rules introduced via `profile` or wildcards.
    for rule in &disabled {
        enabled.remove(rule);
        enforced.remove(rule);
    }
    // `enforce` promotes rules introduced via `profile` or enable wildcards.
    for rule in &enforced {
        enabled.remove(rule);
    }

    Ok(RuleSelection {
        profile,
        enabled,
        disabled,
        enforced,
    })
}

fn parse_rule_list(
    value: &toml::Value,
    key: &str,
    registered: &BTreeMap<&str, &crate::model::RuleSpec>,
    stable_only_wildcards: bool,
) -> Result<ParsedRuleList> {
    let Some(values) = value_at(value, key) else {
        return Ok(ParsedRuleList {
            explicit: BTreeSet::new(),
            expanded: BTreeSet::new(),
        });
    };
    let values = values
        .as_array()
        .with_context(|| format!("{key} must be an array"))?;
    let mut seen_raw = BTreeSet::new();
    let mut explicit = BTreeSet::new();
    let mut expanded = BTreeSet::new();
    for (index, value) in values.iter().enumerate() {
        let rule = value
            .as_str()
            .with_context(|| format!("{key}[{index}] must be a string"))?;
        if !seen_raw.insert(rule) {
            bail!("duplicate rule `{rule}` in {key}");
        }
        if let Some(matched) = expand_rule_wildcard(rule, registered, stable_only_wildcards)? {
            expanded.extend(matched);
            continue;
        }
        if !rule.starts_with("reforge.") || rule.matches('.').count() < 2 {
            bail!("{key}[{index}] must use a complete rule ID");
        }
        if !registered.contains_key(rule) {
            bail!("unknown rule `{rule}` in {key}");
        }
        explicit.insert(rule.to_owned());
        expanded.insert(rule.to_owned());
    }
    Ok(ParsedRuleList { explicit, expanded })
}

fn expand_rule_wildcard(
    pattern: &str,
    registered: &BTreeMap<&str, &crate::model::RuleSpec>,
    stable_only: bool,
) -> Result<Option<Vec<String>>> {
    if !pattern.contains('*') {
        return Ok(None);
    }
    let filter_analysis: Option<&str> = match pattern {
        "reforge.*" => None,
        "reforge.codebase.*" => Some(ANALYSIS_CODEBASE),
        "reforge.dataflow.*" => Some(ANALYSIS_DATAFLOW),
        _ => bail!(
            "unsupported rule wildcard `{pattern}`; expected `reforge.*`, `reforge.codebase.*`, or `reforge.dataflow.*`"
        ),
    };
    let matched = registered
        .values()
        .filter(|spec| filter_analysis.is_none_or(|analysis| spec.analysis == analysis))
        .filter(|spec| !stable_only || spec.maturity == crate::model::RuleMaturity::Stable)
        .map(|spec| spec.rule.clone())
        .collect::<Vec<_>>();
    Ok(Some(matched))
}

fn validate_disjoint_rule_sets(
    enabled: &BTreeSet<String>,
    disabled: &BTreeSet<String>,
    enforced: &BTreeSet<String>,
) -> Result<()> {
    for (left, left_name, right, right_name) in [
        (enabled, "rules.enable", disabled, "rules.disable"),
        (enforced, "rules.enforce", disabled, "rules.disable"),
        (enabled, "rules.enable", enforced, "rules.enforce"),
    ] {
        if let Some(rule) = left.intersection(right).next() {
            bail!("rule `{rule}` appears in both {left_name} and {right_name}");
        }
    }
    Ok(())
}

fn validate_public_values(value: &toml::Value) -> Result<()> {
    validate_enum(value, "rules.profile", &["agent-guard", "starter", "full"])?;
    validate_enum(value, "codebase.preset", &["strict", "balanced", "relaxed"])?;
    validate_enum(value, "codebase.churn", &["auto", "on", "off"])?;
    for key in [
        "codebase.max-file-lines",
        "codebase.max-dir-files",
        "codebase.min-similar-functions",
        "codebase.min-function-tokens",
        "codebase.max-function-lines",
        "codebase.max-function-complexity",
        "codebase.max-nesting-depth",
        "codebase.max-function-parameters",
        "codebase.max-type-lines",
        "codebase.max-type-members",
        "codebase.max-imports",
        "codebase.max-public-items",
        "codebase.max-functions-per-file",
        "codebase.max-functions-per-100-lines",
        "codebase.min-module-functions",
        "codebase.min-repeated-literal-occurrences",
        "codebase.min-data-clump-occurrences",
        "codebase.churn-window-days",
        "codebase.churn-max-commit-lines",
        "dataflow.search.max-function-hops",
        "dataflow.search.max-path-steps",
        "dataflow.search.max-module-hops",
        "dataflow.search.max-paths-per-source",
        "dataflow.search.max-sinks-per-source",
        "dataflow.search.work-budget",
        "dataflow.relay.min-function-hops",
        "dataflow.relay.min-module-hops",
        "dataflow.fan-out.min-sinks",
        "dataflow.fan-out.min-modules",
    ] {
        if let Some(candidate) = value_at(value, key)
            && candidate.as_integer().is_none_or(|number| number <= 0)
        {
            bail!("{key} must be a positive integer");
        }
    }
    validate_percentage(value, "codebase.max-small-function-ratio")?;
    validate_percentage(value, "codebase.min-clustered-function-percent")?;
    validate_percentage(value, "dataflow.relay.min-relay-percent")?;
    if let Some(candidate) = value_at(value, "codebase.function-similarity")
        && candidate
            .as_float()
            .or_else(|| candidate.as_integer().map(|number| number as f64))
            .is_none_or(|number| !(0.0..=1.0).contains(&number))
    {
        bail!("codebase.function-similarity must be between 0 and 1");
    }
    Ok(())
}

fn validate_enum(value: &toml::Value, key: &str, allowed: &[&str]) -> Result<()> {
    if let Some(candidate) = value_at(value, key)
        && candidate
            .as_str()
            .is_none_or(|candidate| !allowed.contains(&candidate))
    {
        bail!("{key} must be one of {}", allowed.join(", "));
    }
    Ok(())
}

fn validate_percentage(value: &toml::Value, key: &str) -> Result<()> {
    if let Some(candidate) = value_at(value, key)
        && candidate
            .as_integer()
            .is_none_or(|number| !(0..=100).contains(&number))
    {
        bail!("{key} must be an integer between 0 and 100");
    }
    Ok(())
}

fn value_at<'a>(root: &'a toml::Value, path: &str) -> Option<&'a toml::Value> {
    path.split('.').try_fold(root, |value, key| value.get(key))
}

pub mod comments;
mod config;
pub mod map;
use config::{parse_enabled, parse_scope, validate_public_keys, validate_suppressions};

use crate::execution::EffectiveConfig;
use crate::model::{DetectedEvidence, IssueFamily, Rule, RunResult};
use crate::scan::NoopProgress;

mod report;
use report::build_report;

fn owner_selected(analyses: &BTreeSet<Analysis>, kind: Rule) -> bool {
    match crate::detectors::manifest::analysis_name(kind) {
        ANALYSIS_CODEBASE => analyses.contains(&Analysis::Codebase),
        ANALYSIS_DATAFLOW => analyses.contains(&Analysis::Dataflow),
        _ => false,
    }
}

#[derive(Debug, Clone)]
pub struct AnalyzeOptions {
    pub root: PathBuf,
    pub config: Config,
    pub reproducible: bool,
    pub metrics_output: Option<PathBuf>,
    pub flow_ir_output: Option<PathBuf>,
    pub diagnostics_output: Option<PathBuf>,
}

impl Config {
    pub(crate) fn effective_config(&self, root: PathBuf, reproducible: bool) -> EffectiveConfig {
        let mut args = EffectiveConfig::defaults_for_path(root);
        args.reproducible = reproducible;
        args.filters.include_hidden = self.scope.include_hidden;
        args.filters.include_generated = self.scope.include_generated;
        args.filters.no_gitignore = self.scope.no_gitignore;
        args.filters.exclude_tests = self.scope.exclude_tests;
        args.filters.ignore_paths = self.scope.ignore_paths.clone();
        args
    }
}

pub fn analyze(options: &AnalyzeOptions) -> Result<Report> {
    let root = crate::pathing::strip_verbatim_prefix(
        &options
            .root
            .canonicalize()
            .with_context(|| format!("failed to resolve analysis root {}", options.root.display()))?,
    );
    let args = options
        .config
        .effective_config(root.clone(), options.reproducible);
    let mut progress = NoopProgress;
    let scan_plan = crate::scan::ExecutionPlan {
        codebase: options.config.enabled.contains(&Analysis::Codebase),
        dataflow: options.config.enabled.contains(&Analysis::Dataflow),
        materialize_flow_ir: options.flow_ir_output.is_some(),
        collect_raw_metrics: options.metrics_output.is_some(),
        parse_all_codebase: false,
        selected_rules: std::array::from_fn(|index| {
            let spec = crate::detectors::manifest::rule_registry()
                .iter()
                .find(|spec| spec.kind == crate::model::Rule::ALL[index])
                .expect("every executable rule has a specification");
            options
                .config
                .rule_enabled(&spec.rule, spec.default_enabled)
        }),
    };
    let run = crate::scan::run_with_plan_and_config(
        &args,
        &mut progress,
        scan_plan,
        &options.config.engine,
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
    if let Some(path) = &options.flow_ir_output {
        let program = run
            .flow_analysis
            .program
            .as_ref()
            .context("--flow-ir-output requires the dataflow analysis")?;
        write_debug_output(path, program)?;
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

pub fn rules(analyses: &BTreeSet<Analysis>) -> Vec<serde_json::Value> {
    let mut entries = crate::detectors::manifest::rule_registry()
        .iter()
        .filter(|entry| owner_selected(analyses, entry.kind))
        .map(|entry| {
            serde_json::json!({
                "rule": entry.rule,
                "analysis": entry.analysis,
                "family": entry.family.qualified(&entry.analysis),
                "subjects": entry.allowed_subjects.iter().map(|subject| subject.as_str()).collect::<Vec<_>>(),
                "observation": {
                    "source": entry.observation_source.source_name(),
                    "unit": entry.observation_source.unit(),
                },
                "description": entry.description,
                "guidance": entry.family.guidance(),
                "maturity": entry.maturity,
                "semantic_version": entry.semantic_version,
                "validation_basis": entry.validation_basis,
                "default_enabled": entry.default_enabled,
                "enforceable": entry.maturity == crate::model::RuleMaturity::Stable,
                "languages": entry.language_capabilities,
                "measurements": entry.measurements.iter().map(|metric| metric.to_string()).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();
    entries.sort_by(|left, right| left["rule"].as_str().cmp(&right["rule"].as_str()));
    entries
}

struct RuleDefinition {
    rule: &'static str,
    family: String,
    issue_family: IssueFamily,
}

fn rule_definition(kind: Rule) -> RuleDefinition {
    let metadata = crate::detectors::manifest::rule_registry()
        .iter()
        .find(|entry| entry.kind == kind)
        .expect("every executable rule must have metadata");
    RuleDefinition {
        rule: kind.rule_id(),
        family: metadata.family.qualified(&metadata.analysis),
        issue_family: metadata.family,
    }
}

#[cfg(test)]
#[path = "api/tests.rs"]
mod tests;
