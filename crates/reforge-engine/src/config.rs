use std::collections::BTreeSet;

use anyhow::{Context, Result, bail};
use reforge_schema::ANALYSIS_CODEBASE;
use serde::Deserialize;

use crate::execution::{
    DEFAULT_MIN_DUPLICATE_FILE_LINES, EffectiveConfig, ScopeConfig, ThresholdField,
    ThresholdPreset, ThresholdSettings,
};
use crate::model::Rule;

mod architecture;
pub(crate) mod diff;
mod layered;
mod rules;

pub use architecture::SurfaceRatchets;
pub(crate) use architecture::{
    ArchitectureConfig, CapabilityAstPatternConfig, CapabilityRuleConfig, LayerRuleConfig,
};
pub use diff::{CONFIG_ACTION, ConfigRelaxation, diff_config_relaxations};
pub use layered::{LayeredConfig, LayeredConfigOptions};
pub use rules::{AGENT_GUARD_RULE_PROFILE, DEFAULT_RULE_PROFILE, FULL_RULE_PROFILE};
pub(crate) use rules::{RuleSelection, profile_rules};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Analysis {
    Codebase,
}

impl Analysis {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Codebase => ANALYSIS_CODEBASE,
        }
    }
}

pub(crate) fn owner_selected(analyses: &BTreeSet<Analysis>, kind: Rule) -> bool {
    match crate::manifest::analysis_name(kind) {
        ANALYSIS_CODEBASE => analyses.contains(&Analysis::Codebase),
        _ => false,
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
struct RawAnalysisConfig {
    enabled: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub(super) struct RawRulesConfig {
    pub(super) profile: Option<String>,
    pub(super) enable: Option<Vec<String>>,
    pub(super) disable: Vec<String>,
    pub(super) enforce: Option<Vec<String>>,
}

impl RawRulesConfig {
    pub(super) fn has_explicit_declarations(&self) -> bool {
        self.profile.is_some() || self.enable.is_some() || self.enforce.is_some()
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
struct RawCodebaseConfig {
    preset: Option<ThresholdPreset>,
    max_file_lines: Option<i64>,
    min_duplicate_file_lines: Option<i64>,
    max_function_lines: Option<i64>,
    max_function_complexity: Option<i64>,
    max_nesting_depth: Option<i64>,
    max_type_lines: Option<i64>,
    max_type_members: Option<i64>,
}

impl RawCodebaseConfig {
    fn threshold(&self, field: ThresholdField) -> Option<i64> {
        match field {
            ThresholdField::FileLines => self.max_file_lines,
            ThresholdField::FunctionLines => self.max_function_lines,
            ThresholdField::FunctionComplexity => self.max_function_complexity,
            ThresholdField::NestingDepth => self.max_nesting_depth,
            ThresholdField::TypeLines => self.max_type_lines,
            ThresholdField::TypeMembers => self.max_type_members,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct RawSuppressionConfig {
    rule: String,
    path: String,
    line: Option<i64>,
    reason: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct RawReforgeToml {
    version: Option<i64>,
    #[serde(default)]
    analysis: RawAnalysisConfig,
    #[serde(default)]
    scope: ScopeConfig,
    #[serde(default)]
    rules: RawRulesConfig,
    #[serde(default)]
    codebase: RawCodebaseConfig,
    #[serde(default)]
    architecture: ArchitectureConfig,
    #[serde(default)]
    suppressions: Vec<RawSuppressionConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConfigSuppression {
    pub rule: Rule,
    pub path: String,
    pub line: Option<usize>,
    pub reason: String,
}

/// Validated public configuration for one analyzer request.
#[derive(Debug, Clone)]
pub struct Config {
    pub(crate) preset: Option<ThresholdPreset>,
    pub(crate) min_duplicate_file_lines: Option<usize>,
    explicit_thresholds: [Option<usize>; ThresholdField::ALL.len()],
    pub(crate) suppressions: Vec<ConfigSuppression>,
    pub(crate) architecture: ArchitectureConfig,
    pub(crate) enabled: BTreeSet<Analysis>,
    pub(crate) scope: ScopeConfig,
    pub(crate) rules: RuleSelection,
}

impl Config {
    pub(crate) const DEFAULT_TOML: &'static str = r#"version = 2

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
"#;

    pub fn parse_toml(input: &str) -> Result<Self> {
        Self::parse_toml_inner(input, None)
    }

    pub fn parse_toml_with_default_profile(input: &str, default_profile: &str) -> Result<Self> {
        Self::parse_toml_inner(input, Some(default_profile))
    }

    fn parse_toml_inner(input: &str, default_profile: Option<&str>) -> Result<Self> {
        let value: toml::Value =
            toml::from_str(input).context("failed to parse Reforge engine configuration")?;
        Self::from_toml_value_inner(&value, default_profile).map(|(config, _)| config)
    }

    pub(crate) fn from_toml_value(value: &toml::Value) -> Result<Self> {
        Self::from_toml_value_inner(value, None).map(|(config, _)| config)
    }

    pub(super) fn validate_raw_value(value: &toml::Value) -> Result<bool> {
        Self::from_toml_value_inner(value, None).map(|(_, has_explicit_rules)| has_explicit_rules)
    }

    fn from_toml_value_inner(
        value: &toml::Value,
        default_profile: Option<&str>,
    ) -> Result<(Self, bool)> {
        let mut raw = parse_raw_toml(value)?;
        let has_explicit_rules = raw.rules.has_explicit_declarations();
        if let Some(profile) = default_profile
            && !has_explicit_rules
        {
            raw.rules.profile = Some(profile.to_owned());
        }
        let enabled = rules::parse_enabled(raw.analysis.enabled)?;
        let rules = rules::parse_rule_selection(raw.rules)?;
        crate::pathing::compile_ignore_glob_set(&raw.scope.ignore_paths)?;
        let min_duplicate_file_lines = parse_positive_opt(
            raw.codebase.min_duplicate_file_lines,
            "codebase.min-duplicate-file-lines",
        )?;
        let suppressions = build_suppressions(raw.suppressions)?;
        architecture::validate_architecture_config(&raw.architecture)?;

        let mut explicit_thresholds = [None; ThresholdField::ALL.len()];
        for &field in ThresholdField::ALL {
            if let Some(val) = parse_positive_opt(raw.codebase.threshold(field), field.toml_key())?
            {
                explicit_thresholds[field as usize] = Some(val);
            }
        }

        Ok((
            Self {
                preset: raw.codebase.preset,
                min_duplicate_file_lines,
                explicit_thresholds,
                suppressions,
                architecture: raw.architecture,
                enabled,
                scope: raw.scope,
                rules,
            },
            has_explicit_rules,
        ))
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
        self.rules.profile()
    }

    pub fn disabled_rules(&self) -> BTreeSet<String> {
        self.rules
            .disabled()
            .iter()
            .map(|r| r.rule_id().to_owned())
            .collect()
    }

    pub fn enforced_rules(&self) -> BTreeSet<String> {
        self.rules
            .enforced()
            .iter()
            .map(|r| r.rule_id().to_owned())
            .collect()
    }

    pub fn scope_ignore_paths(&self) -> &[String] {
        &self.scope.ignore_paths
    }

    pub fn surface_ratchets(&self) -> SurfaceRatchets {
        self.architecture.ratchets
    }

    pub(crate) fn explicit_threshold(&self, field: ThresholdField) -> Option<usize> {
        self.explicit_thresholds[field as usize]
    }

    pub(crate) fn effective_min_duplicate_file_lines(&self) -> usize {
        self.min_duplicate_file_lines
            .unwrap_or(DEFAULT_MIN_DUPLICATE_FILE_LINES)
    }

    pub fn effective_thresholds(&self) -> ThresholdSettings {
        let mut settings = self.preset.unwrap_or_default().thresholds();
        for &field in ThresholdField::ALL {
            if let Some(value) = self.explicit_threshold(field) {
                field.set(&mut settings, value);
            }
        }
        settings
    }

    pub(crate) fn effective_config(&self) -> EffectiveConfig {
        EffectiveConfig {
            thresholds: self.effective_thresholds(),
            min_duplicate_file_lines: self.effective_min_duplicate_file_lines(),
            filters: self.scope.clone(),
        }
    }

    /// Populate default `reforge check` rules (the 10 deterministic non-contract `stable` rules
    /// from `agent-guard`, i.e. `agent-guard` minus `architecture_contract`), clearing any active
    /// `rules.profile` while preserving `disabled` and `enforced`.
    pub(crate) fn enable_default_check_rules(&mut self) {
        self.rules.enable_default_check_rules();
    }

    /// Enable `reforge.codebase.architecture_contract` when `[architecture]` contracts are
    /// declared, unless the rule is explicitly disabled or already enforced.
    pub(crate) fn enable_architecture_contract_if_declared(&mut self) {
        if !self.architecture.is_empty() {
            self.rules.enable_architecture_contract();
        }
    }

    /// Replace active rule declarations (`profile`, `enabled`, `enforced`) with an explicit
    /// list of rule IDs or supported wildcards (`reforge.*`, `reforge.codebase.*`).
    /// Explicitly named rules override `rules.disable`; wildcard expansions still respect it.
    pub(crate) fn select_explicit_rules(&mut self, rules: &[String]) -> Result<()> {
        self.rules.select_explicit(rules)
    }

    /// Apply `reforge check` rule-selection policy in one typed engine step.
    pub fn apply_check_rule_selection(
        &mut self,
        explicit_engine_rules: Option<&[String]>,
        has_config: bool,
        has_baseline: bool,
        rules_overridden: bool,
    ) -> Result<()> {
        if let Some(rules) = explicit_engine_rules {
            self.select_explicit_rules(rules)?;
        } else if !has_config && !rules_overridden {
            self.enable_default_check_rules();
        } else if has_config && !has_baseline && !rules_overridden {
            self.enable_architecture_contract_if_declared();
        }
        Ok(())
    }

    /// Return every rule ID that will run after expanding `rules.profile`,
    /// `rules.enable`, `rules.enforce`, wildcards, defaults, and `rules.disable`.
    pub fn effective_enabled_rules(&self) -> BTreeSet<String> {
        crate::manifest::rule_registry()
            .iter()
            .filter(|spec| self.rule_enabled(spec.kind))
            .map(|spec| spec.rule.to_owned())
            .collect()
    }

    pub fn apply_scope_overrides(&mut self, overrides: &ScopeConfig) {
        self.scope.include_hidden |= overrides.include_hidden;
        self.scope.include_generated |= overrides.include_generated;
        self.scope.no_gitignore |= overrides.no_gitignore;
        self.scope.exclude_tests |= overrides.exclude_tests;
        for path in &overrides.ignore_paths {
            if !self.scope.ignore_paths.contains(path) {
                self.scope.ignore_paths.push(path.clone());
            }
        }
    }

    pub(crate) fn is_rule_selected(&self, kind: Rule) -> bool {
        owner_selected(&self.enabled, kind) && self.rule_enabled(kind)
    }

    pub(crate) fn rule_activation(&self, kind: Rule) -> reforge_schema::RuleActivation {
        self.rules
            .activation(kind, crate::manifest::rule_spec(kind).default_enabled)
    }

    pub(crate) fn rule_enabled(&self, kind: Rule) -> bool {
        self.rules
            .is_enabled(kind, crate::manifest::rule_spec(kind).default_enabled)
    }

    pub(crate) fn rule_enforced(&self, kind: Rule) -> bool {
        self.rules.is_enforced(kind)
    }
}

fn parse_raw_toml(value: &toml::Value) -> Result<RawReforgeToml> {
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
    if table
        .get("analysis")
        .and_then(toml::Value::as_table)
        .is_some_and(|analysis| analysis.contains_key("lenses"))
    {
        bail!("`analysis.lenses` was removed; use `analysis.enabled`");
    }
    let raw = value
        .clone()
        .try_into::<RawReforgeToml>()
        .map_err(format_toml_de_error)?;
    let _ = raw.version;
    Ok(raw)
}

fn format_toml_de_error(err: toml::de::Error) -> anyhow::Error {
    let message = err.to_string();
    if let Some(after_unknown) = message.strip_prefix("unknown field `")
        && let Some((field, rest)) = after_unknown.split_once('`')
    {
        let full_key = rest
            .split_once("\nin `")
            .and_then(|(_, tail)| tail.split_once('`'))
            .map(|(prefix, _)| format!("{prefix}.{field}"))
            .unwrap_or_else(|| field.to_owned());
        return anyhow::anyhow!("unknown configuration key `{full_key}`: {message}");
    }
    anyhow::anyhow!("invalid reforge.toml configuration: {message}")
}

fn parse_positive_opt(value: Option<i64>, key: &str) -> Result<Option<usize>> {
    value
        .map(|number| {
            if number <= 0 {
                bail!("{key} must be a positive integer");
            }
            usize::try_from(number).with_context(|| format!("{key} exceeds supported range"))
        })
        .transpose()
}

fn build_suppressions(raw_items: Vec<RawSuppressionConfig>) -> Result<Vec<ConfigSuppression>> {
    raw_items
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            let Some(rule) = Rule::from_rule_id(&item.rule) else {
                bail!(
                    "unknown suppression rule `{}` at suppressions[{index}].rule",
                    item.rule
                );
            };
            if item.path.trim().is_empty() {
                bail!("suppressions[{index}].path must be a non-empty string");
            }
            if item.reason.trim().is_empty() {
                bail!("suppressions[{index}].reason must be a non-empty string");
            }
            let line = parse_positive_opt(item.line, &format!("suppressions[{index}].line"))?;
            Ok(ConfigSuppression {
                rule,
                path: item.path,
                line,
                reason: item.reason,
            })
        })
        .collect()
}
