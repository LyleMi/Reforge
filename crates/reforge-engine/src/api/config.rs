use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use reforge_schema::ANALYSIS_CODEBASE;

pub use crate::config::SurfaceRatchets;
pub use crate::config::diff::ConfigRelaxation;
pub use crate::execution::ThresholdSettings;
use crate::execution::{EffectiveConfig, ScopeConfig, ThresholdField, ThresholdPreset};
use crate::model::{Rule, RuleMaturity};

use super::presets::{ARCHITECTURE_CONTRACT_RULE, profile_rules};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScopeOverrides {
    pub include_hidden: bool,
    pub include_generated: bool,
    pub no_gitignore: bool,
    pub exclude_tests: bool,
    pub ignore_paths: Vec<String>,
}

/// Input options for resolving a layered Reforge configuration (built-in defaults,
/// optional repository `reforge.toml`, and CLI `--set KEY=VALUE` overrides).
#[derive(Debug, Clone, Default)]
pub struct LayeredConfigOptions<'a> {
    /// Default `rules.profile` applied when neither `configured` nor `overrides`
    /// declare `rules.profile`, `rules.enable`, or `rules.enforce`.
    pub default_profile: Option<&'a str>,
    /// Optional parsed repository `reforge.toml`.
    pub configured: Option<&'a toml::Value>,
    /// Human-readable source label for keys coming from `configured` (e.g. `config <path>`).
    pub config_source_label: Option<&'a str>,
    /// CLI `--set KEY=VALUE` overrides applied on top of defaults and `configured`.
    pub overrides: &'a [String],
    /// Clear `rules.{profile,enable,enforce}` from defaults and `configured` before
    /// applying `overrides` (used by `check --rule` and `check` without a config file).
    pub clear_base_rule_declarations: bool,
    /// Materialize preset-derived integer thresholds into `effective_toml` and `sources`.
    pub materialize_preset_thresholds: bool,
}

/// Result of resolving layered Reforge configuration with per-key provenance.
#[derive(Debug, Clone)]
pub struct LayeredConfig {
    pub config: Config,
    pub effective_toml: toml::Value,
    pub sources: BTreeMap<String, String>,
    pub rules_overridden: bool,
}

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

#[derive(Debug, Clone, PartialEq, Eq)]
struct EffectiveRules {
    enabled: BTreeSet<String>,
    enforced: BTreeSet<String>,
    disabled: BTreeSet<String>,
}

const RULE_REMOVAL_ACTION: &str = "Do not remove enabled or enforced rules from reforge.toml to clear findings; pass --allow-config-changes after human review.";
const ENFORCE_REMOVAL_ACTION: &str = "Do not remove or demote enforced rules in reforge.toml to clear findings; pass --allow-config-changes after human review.";

/// Diffs `old` vs `new` (or `None` vs `new` for newly added `reforge.toml`)
/// using typed `Config` semantics.
pub fn diff_config_relaxations(old: Option<&Config>, new: &Config) -> Vec<ConfigRelaxation> {
    let mut out = Vec::new();
    let Some(old) = old else {
        let mut baseline = Config::defaults();
        baseline.enable_default_check_rules();
        let new_rules = new.effective_rules();
        for rule in &new_rules.disabled {
            out.push(ConfigRelaxation {
                kind: "rule_disabled",
                message: format!("disables Reforge rule(s): `{rule}`"),
                action: crate::config::diff::CONFIG_ACTION,
                search_needles: vec![rule.clone(), "disable".into()],
            });
        }
        if new_rules.enabled.is_empty() {
            out.push(ConfigRelaxation {
                kind: "rule_removed",
                message: "enables zero Reforge rules in newly added configuration".into(),
                action: RULE_REMOVAL_ACTION,
                search_needles: vec!["enable".into(), "[rules]".into()],
            });
        } else {
            for rule in baseline.effective_enabled_rules() {
                if !new_rules.enabled.contains(&rule) && !new_rules.disabled.contains(&rule) {
                    out.push(ConfigRelaxation {
                        kind: "rule_removed",
                        message: format!(
                            "omits default check rule `{rule}` in newly added configuration"
                        ),
                        action: RULE_REMOVAL_ACTION,
                        search_needles: vec!["enable".into(), "profile".into(), "[rules]".into()],
                    });
                }
            }
        }
        crate::config::diff::diff_engine_and_scope_relaxations(
            &baseline.engine,
            &new.engine,
            &baseline.scope,
            &new.scope,
            &mut out,
        );
        return out;
    };

    diff_rule_and_analysis_relaxations(old, new, &mut out);
    crate::config::diff::diff_engine_and_scope_relaxations(
        &old.engine,
        &new.engine,
        &old.scope,
        &new.scope,
        &mut out,
    );
    out
}

fn diff_rule_and_analysis_relaxations(old: &Config, new: &Config, out: &mut Vec<ConfigRelaxation>) {
    let old_rules = old.effective_rules();
    let new_rules = new.effective_rules();
    let newly_disabled: BTreeSet<&String> =
        new_rules.disabled.difference(&old_rules.disabled).collect();

    for rule in &newly_disabled {
        out.push(ConfigRelaxation {
            kind: "rule_disabled",
            message: format!("disables Reforge rule(s): `{rule}`"),
            action: crate::config::diff::CONFIG_ACTION,
            search_needles: vec![(*rule).clone(), "disable".into()],
        });
    }
    for rule in &old_rules.enabled {
        if !new_rules.enabled.contains(rule) && !newly_disabled.contains(rule) {
            out.push(ConfigRelaxation {
                kind: "rule_removed",
                message: format!("removes rule declaration `{rule}`"),
                action: RULE_REMOVAL_ACTION,
                search_needles: vec!["enable".into(), "profile".into(), "[rules]".into()],
            });
        }
    }
    for rule in old_rules.enforced.difference(&new_rules.enforced) {
        out.push(ConfigRelaxation {
            kind: "rule_removed",
            message: format!("removes rule declaration `{rule}` from rules.enforce"),
            action: ENFORCE_REMOVAL_ACTION,
            search_needles: vec!["enforce".into(), "[rules]".into()],
        });
    }
    for analysis in old.enabled().difference(new.enabled()) {
        out.push(ConfigRelaxation {
            kind: "scope_narrowed",
            message: format!(
                "removes analysis `{}` from analysis.enabled",
                analysis.as_str()
            ),
            action: crate::config::diff::CONFIG_ACTION,
            search_needles: vec!["enabled".into(), "[analysis]".into()],
        });
    }
}

/// Validated public configuration for one analyzer request.
#[derive(Debug, Clone)]
pub struct Config {
    pub(crate) engine: crate::config::ConfigFile,
    pub(super) enabled: BTreeSet<Analysis>,
    pub(crate) scope: ScopeConfig,
    pub(super) rules: RuleSelection,
}

#[derive(Debug, Clone, Default)]
pub(super) struct RuleSelection {
    profile: Option<String>,
    pub(super) enabled: BTreeSet<String>,
    pub(super) disabled: BTreeSet<String>,
    pub(super) enforced: BTreeSet<String>,
    explicit_only: bool,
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
"#;

    pub fn parse_toml(input: &str) -> Result<Self> {
        let value: toml::Value =
            toml::from_str(input).context("failed to parse Reforge engine configuration")?;
        Self::from_toml_value(&value)
    }

    pub fn parse_toml_with_default_profile(input: &str, default_profile: &str) -> Result<Self> {
        let value: toml::Value =
            toml::from_str(input).context("failed to parse Reforge engine configuration")?;
        Self::from_toml_value_inner(&value, Some(default_profile))
    }

    pub fn from_toml_value(value: &toml::Value) -> Result<Self> {
        Self::from_toml_value_inner(value, None)
    }

    fn from_toml_value_inner(value: &toml::Value, default_profile: Option<&str>) -> Result<Self> {
        let mut raw = crate::config::parse_raw_toml(value)?;
        if let Some(profile) = default_profile
            && raw.rules.profile.is_none()
            && raw.rules.enable.is_none()
            && raw.rules.enforce.is_none()
        {
            raw.rules.profile = Some(profile.to_owned());
        }
        let enabled = parse_enabled(raw.analysis.enabled)?;
        let rules = parse_rule_selection(raw.rules)?;
        crate::scan::IgnorePaths::new(&raw.scope.ignore_paths)?;
        let scope = raw.scope;
        let engine =
            crate::config::build_config_file(raw.codebase, raw.architecture, raw.suppressions)?;
        Ok(Self {
            engine,
            enabled,
            scope,
            rules,
        })
    }

    /// Resolve layered configuration from built-in defaults, an optional repository
    /// `reforge.toml`, and CLI `--set KEY=VALUE` overrides, tracking per-key provenance.
    pub fn resolve_layered(options: LayeredConfigOptions<'_>) -> Result<LayeredConfig> {
        let mut effective: toml::Value = toml::from_str(Self::DEFAULT_TOML)
            .expect("built-in engine configuration must be valid");
        if let Some(profile) = options.default_profile
            && !options.clear_base_rule_declarations
            && let Some(rules) = effective
                .get_mut("rules")
                .and_then(toml::Value::as_table_mut)
        {
            rules.insert("profile".into(), toml::Value::String(profile.to_owned()));
        }

        let mut explicit_profile = false;
        let mut configured_keys = BTreeSet::<String>::new();
        if let Some(configured) = options.configured {
            // Validate the raw repository config before merging so missing `version = 2`
            // or unknown keys fail immediately rather than inheriting defaults.
            Self::from_toml_value(configured)?;
            let configured_rules = configured.get("rules").and_then(toml::Value::as_table);
            let declares_profile =
                configured_rules.is_some_and(|rules| rules.contains_key("profile"));
            let declares_enable =
                configured_rules.is_some_and(|rules| rules.contains_key("enable"));
            let declares_enforce =
                configured_rules.is_some_and(|rules| rules.contains_key("enforce"));
            explicit_profile = declares_profile;
            if (declares_enable || declares_enforce) && !declares_profile {
                remove_toml_rule_key(&mut effective, "profile");
            }
            visit_leaf_paths(configured, "", &mut |key| {
                configured_keys.insert(key.to_owned());
            });
            merge_toml_values(&mut effective, configured.clone());
        }

        if options.clear_base_rule_declarations {
            for key in ["profile", "enable", "enforce"] {
                remove_toml_rule_key(&mut effective, key);
            }
            explicit_profile = false;
        }

        let configured_label = options.config_source_label.unwrap_or("config");
        let mut sources = BTreeMap::new();
        visit_leaf_paths(&effective, "", &mut |key| {
            let source = if configured_keys.contains(key) {
                configured_label
            } else {
                "built-in default"
            };
            sources.insert(key.to_owned(), source.to_owned());
        });

        let mut rules_overridden = false;
        for item in options.overrides {
            let (key, parsed_value) = parse_set_override(item)?;
            match key {
                "rules.profile" => {
                    explicit_profile = true;
                    rules_overridden = true;
                }
                "rules.enable" | "rules.enforce" => {
                    rules_overridden = true;
                    if !explicit_profile {
                        remove_toml_rule_key(&mut effective, "profile");
                        sources.remove("rules.profile");
                    }
                }
                _ => {}
            }
            set_nested_toml_value(&mut effective, key, parsed_value)?;
            sources.insert(key.to_owned(), "cli --set".into());
        }

        let config = Self::from_toml_value(&effective)?;

        if options.materialize_preset_thresholds {
            materialize_preset_thresholds(&mut effective, &mut sources)?;
        }

        Ok(LayeredConfig {
            config,
            effective_toml: effective,
            sources,
            rules_overridden,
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

    pub fn scope_ignore_paths(&self) -> &[String] {
        &self.scope.ignore_paths
    }

    pub fn scope_excluded_relative_paths(&self, paths: &[String]) -> Result<BTreeSet<String>> {
        let mut excluded = super::presets::ignored_relative_paths(&self.scope.ignore_paths, paths)?;
        if self.scope.include_generated && self.scope.include_hidden {
            return Ok(excluded);
        }
        for path in paths {
            let normalized = path.replace('\\', "/");
            let mut segments = normalized
                .split('/')
                .filter(|seg| !seg.is_empty())
                .peekable();
            while let Some(seg) = segments.next() {
                let is_dir_segment = segments.peek().is_some();
                if !self.scope.include_hidden && seg.starts_with('.') && seg != "." && seg != ".." {
                    excluded.insert(path.clone());
                    break;
                }
                if !self.scope.include_generated
                    && is_dir_segment
                    && crate::scan::DEFAULT_EXCLUDED_DIRS.contains(&seg)
                {
                    excluded.insert(path.clone());
                    break;
                }
            }
        }
        Ok(excluded)
    }

    pub fn surface_ratchets(&self) -> SurfaceRatchets {
        self.engine.architecture.ratchets
    }

    pub(super) fn has_declared_architecture_contracts(&self) -> bool {
        !self.engine.architecture.is_empty()
    }

    /// Populate default `reforge check` rules (the 10 deterministic non-contract `stable` rules
    /// from `agent-guard`, i.e. `agent-guard` minus `architecture_contract`), clearing any active
    /// `rules.profile` while preserving `disabled` and `enforced`.
    pub fn enable_default_check_rules(&mut self) {
        self.rules.profile = None;
        self.rules.enabled = profile_rules("agent-guard")
            .expect("agent-guard profile must exist")
            .into_iter()
            .filter(|rule| {
                rule != ARCHITECTURE_CONTRACT_RULE
                    && !self.rules.disabled.contains(rule)
                    && !self.rules.enforced.contains(rule)
            })
            .collect();
    }

    /// Enable `reforge.codebase.architecture_contract` when `[architecture]` contracts are
    /// declared, unless the rule is explicitly disabled or already enforced.
    pub fn enable_architecture_contract_if_declared(&mut self) {
        if !self.has_declared_architecture_contracts() {
            return;
        }
        if !self.rules.disabled.contains(ARCHITECTURE_CONTRACT_RULE)
            && !self.rules.enforced.contains(ARCHITECTURE_CONTRACT_RULE)
        {
            self.rules
                .enabled
                .insert(ARCHITECTURE_CONTRACT_RULE.to_owned());
        }
    }

    /// Replace active rule declarations (`profile`, `enabled`, `enforced`) with an explicit
    /// list of rule IDs or supported wildcards (`reforge.*`, `reforge.codebase.*`).
    /// Explicitly named rules override `rules.disable`; wildcard expansions still respect it.
    pub fn select_explicit_rules(&mut self, rules: &[String]) -> Result<()> {
        let registered = crate::manifest::rule_registry()
            .iter()
            .map(|entry| (entry.rule.as_str(), entry))
            .collect::<BTreeMap<_, _>>();
        let (explicit, mut expanded) = parse_rule_list(rules, "--rule", &registered, false)?;
        self.rules.profile = None;
        self.rules.enforced.clear();
        self.rules.explicit_only = true;
        for rule in &explicit {
            self.rules.disabled.remove(rule);
        }
        for rule in &self.rules.disabled {
            expanded.remove(rule);
        }
        self.rules.enabled = expanded;
        Ok(())
    }

    /// Return every rule ID that will run after expanding `rules.profile`,
    /// `rules.enable`, `rules.enforce`, wildcards, defaults, and `rules.disable`.
    pub fn effective_enabled_rules(&self) -> BTreeSet<String> {
        crate::manifest::rule_registry()
            .iter()
            .filter(|spec| self.rule_enabled(&spec.rule, spec.default_enabled))
            .map(|spec| spec.rule.clone())
            .collect()
    }

    fn effective_rules(&self) -> EffectiveRules {
        EffectiveRules {
            enabled: self.effective_enabled_rules(),
            enforced: self.rules.enforced.clone(),
            disabled: self.rules.disabled.clone(),
        }
    }

    pub fn effective_thresholds(&self) -> ThresholdSettings {
        self.engine.effective_thresholds()
    }

    pub fn apply_scope_overrides(&mut self, overrides: &ScopeOverrides) {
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

    pub(crate) fn effective_config(&self, root: PathBuf, reproducible: bool) -> EffectiveConfig {
        EffectiveConfig {
            path: root,
            thresholds: self.engine.effective_thresholds(),
            min_duplicate_file_lines: self.engine.effective_min_duplicate_file_lines(),
            filters: self.scope.clone(),
            reproducible,
        }
    }

    pub(crate) fn resolved_config(
        &self,
        root: PathBuf,
        reproducible: bool,
    ) -> crate::config::ResolvedConfig {
        crate::config::ResolvedConfig {
            args: self.effective_config(root, reproducible),
            suppressions: self.engine.suppressions.clone(),
            architecture: self.engine.architecture.clone(),
        }
    }

    pub(super) fn rule_enabled(&self, rule: &str, default_enabled: bool) -> bool {
        !self.rules.disabled.contains(rule)
            && (self.rules.enabled.contains(rule)
                || self.rules.enforced.contains(rule)
                || (!self.rules.explicit_only && default_enabled))
    }

    pub(super) fn rule_enforced(&self, rule: &str) -> bool {
        !self.rules.disabled.contains(rule) && self.rules.enforced.contains(rule)
    }
}

pub(super) fn owner_selected(analyses: &BTreeSet<Analysis>, kind: Rule) -> bool {
    match crate::manifest::analysis_name(kind) {
        ANALYSIS_CODEBASE => analyses.contains(&Analysis::Codebase),
        _ => false,
    }
}

fn parse_enabled(values: Option<Vec<String>>) -> Result<BTreeSet<Analysis>> {
    let Some(values) = values else {
        return Ok(BTreeSet::from([Analysis::Codebase]));
    };
    let enabled = values
        .iter()
        .enumerate()
        .map(|(index, value)| match value.as_str() {
            ANALYSIS_CODEBASE => Ok(Analysis::Codebase),
            _ => bail!("analysis.enabled[{index}] must be codebase"),
        })
        .collect::<Result<BTreeSet<_>>>()?;
    if enabled.is_empty() {
        bail!("analysis.enabled must select at least one analysis");
    }
    Ok(enabled)
}

fn parse_rule_selection(raw: crate::config::RawRulesConfig) -> Result<RuleSelection> {
    let registered = crate::manifest::rule_registry()
        .iter()
        .map(|entry| (entry.rule.as_str(), entry))
        .collect::<BTreeMap<_, _>>();
    if let Some(profile) = raw.profile.as_deref()
        && !matches!(profile, "agent-guard" | "starter" | "full")
    {
        bail!("rules.profile must be one of agent-guard, starter, full");
    }
    let profile = raw.profile;
    let mut enabled = profile
        .as_deref()
        .and_then(profile_rules)
        .unwrap_or_default()
        .into_iter()
        .collect::<BTreeSet<_>>();

    let raw_enable = raw.enable.unwrap_or_default();
    let raw_enforce = raw.enforce.unwrap_or_default();
    let (explicit_enable, expanded_enable) =
        parse_rule_list(&raw_enable, "rules.enable", &registered, false)?;
    let (explicit_disable, expanded_disable) =
        parse_rule_list(&raw.disable, "rules.disable", &registered, false)?;
    let (explicit_enforce, expanded_enforce) =
        parse_rule_list(&raw_enforce, "rules.enforce", &registered, true)?;

    validate_disjoint_rule_sets(&explicit_enable, &explicit_disable, &explicit_enforce)?;

    for rule in &explicit_enforce {
        let entry = registered
            .get(rule.as_str())
            .expect("enforced rule was validated against registry");
        if entry.maturity != RuleMaturity::Stable {
            bail!("rules.enforce only accepts stable rules; `{rule}` is preview");
        }
    }

    enabled.extend(expanded_enable);
    let mut disabled = expanded_disable;
    let mut enforced = expanded_enforce;

    // `disable` overrides rules introduced via `profile` or wildcards, while
    // preserving explicitly declared `enable` / `enforce` entries.
    for rule in &disabled {
        if !explicit_enable.contains(rule) {
            enabled.remove(rule);
        }
        if !explicit_enforce.contains(rule) {
            enforced.remove(rule);
        }
    }
    for rule in explicit_enable.iter().chain(explicit_enforce.iter()) {
        disabled.remove(rule);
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
        explicit_only: false,
    })
}

fn parse_rule_list(
    values: &[String],
    key: &str,
    registered: &BTreeMap<&str, &crate::model::RuleSpec>,
    stable_only_wildcards: bool,
) -> Result<(BTreeSet<String>, BTreeSet<String>)> {
    let mut seen_raw = BTreeSet::new();
    let mut explicit = BTreeSet::new();
    let mut expanded = BTreeSet::new();
    for (index, rule) in values.iter().enumerate() {
        let rule = rule.as_str();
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
    Ok((explicit, expanded))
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
        _ => bail!(
            "unsupported rule wildcard `{pattern}`; expected `reforge.*` or `reforge.codebase.*`"
        ),
    };
    let matched = registered
        .values()
        .filter(|spec| filter_analysis.is_none_or(|analysis| spec.analysis == analysis))
        .filter(|spec| !stable_only || spec.maturity == RuleMaturity::Stable)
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

fn remove_toml_rule_key(value: &mut toml::Value, key: &str) {
    if let Some(rules) = value.get_mut("rules").and_then(toml::Value::as_table_mut) {
        rules.remove(key);
    }
}

fn merge_toml_values(target: &mut toml::Value, configured: toml::Value) {
    match (target, configured) {
        (toml::Value::Table(target), toml::Value::Table(configured)) => {
            for (key, value) in configured {
                if let Some(existing) = target.get_mut(&key) {
                    merge_toml_values(existing, value);
                } else {
                    target.insert(key, value);
                }
            }
        }
        (target, configured) => *target = configured,
    }
}

fn parse_set_override(input: &str) -> Result<(&str, toml::Value)> {
    let (key, raw_value) = input.split_once('=').context("--set expects key=value")?;
    let key = key.trim();
    if key.is_empty() {
        bail!("--set key must not be empty");
    }
    let trimmed = raw_value.trim();
    if trimmed.is_empty() {
        bail!("--set value for `{key}` must not be empty");
    }
    let parsed = match toml::from_str::<toml::Value>(&format!("value = {trimmed}")) {
        Ok(document) => document
            .get("value")
            .cloned()
            .with_context(|| format!("invalid TOML value `{trimmed}` for --set `{key}`"))?,
        Err(err) => {
            if is_plain_bare_identifier(trimmed) {
                toml::Value::String(trimmed.to_owned())
            } else {
                bail!("invalid TOML value `{trimmed}` for --set `{key}`: {err}");
            }
        }
    };
    Ok((key, parsed))
}

fn is_plain_bare_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
}

fn set_nested_toml_value(root: &mut toml::Value, key: &str, parsed: toml::Value) -> Result<()> {
    let mut current = root;
    let segments = key.split('.').collect::<Vec<_>>();
    for segment in &segments[..segments.len() - 1] {
        let table = current
            .as_table_mut()
            .with_context(|| format!("cannot set `{key}` because `{segment}` is not a table"))?;
        current = table
            .entry((*segment).to_owned())
            .or_insert_with(|| toml::Value::Table(Default::default()));
    }
    let table = current
        .as_table_mut()
        .with_context(|| format!("cannot set nested key `{key}`"))?;
    table.insert(segments[segments.len() - 1].to_owned(), parsed);
    Ok(())
}

fn toml_value_at<'a>(root: &'a toml::Value, path: &str) -> Option<&'a toml::Value> {
    path.split('.').try_fold(root, |value, key| value.get(key))
}

fn visit_leaf_paths(value: &toml::Value, prefix: &str, visitor: &mut impl FnMut(&str)) {
    if let Some(table) = value.as_table() {
        for (key, child) in table {
            let path = if prefix.is_empty() {
                key.into()
            } else {
                format!("{prefix}.{key}")
            };
            visit_leaf_paths(child, &path, visitor);
        }
    } else {
        visitor(prefix);
    }
}

fn materialize_preset_thresholds(
    value: &mut toml::Value,
    sources: &mut BTreeMap<String, String>,
) -> Result<()> {
    let preset_name = value
        .get(ANALYSIS_CODEBASE)
        .and_then(|section| section.get("preset"))
        .and_then(toml::Value::as_str)
        .unwrap_or("balanced")
        .to_owned();
    let thresholds = preset_name
        .parse::<ThresholdPreset>()
        .unwrap_or_default()
        .thresholds();
    let preset_source = sources
        .get("codebase.preset")
        .map(String::as_str)
        .unwrap_or("built-in default");
    let source = format!("{preset_name} preset ({preset_source})");
    for field in ThresholdField::ALL {
        let key = field.toml_key();
        if toml_value_at(value, key).is_none() {
            set_nested_toml_value(
                value,
                key,
                toml::Value::Integer(field.get(&thresholds) as i64),
            )?;
            sources.insert(key.into(), source.clone());
        }
    }
    Ok(())
}
