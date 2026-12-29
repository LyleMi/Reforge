use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use reforge_schema::ANALYSIS_CODEBASE;

pub use crate::config::diff::ConfigRelaxation;
pub use crate::execution::{ChurnMode, ThresholdSettings};
use crate::execution::{
    DEFAULT_CHURN_MAX_COMMIT_LINES, DEFAULT_CHURN_WINDOW_DAYS, EffectiveConfig,
};
use crate::model::{Rule, RuleMaturity};

use super::presets::{ARCHITECTURE_CONTRACT_RULE, profile_rules};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SurfaceRatchets {
    pub forbid_new_cli_flags: bool,
    pub forbid_new_env_vars: bool,
    pub forbid_new_compat_branches: bool,
}

impl SurfaceRatchets {
    pub const fn any_enabled(self) -> bool {
        self.forbid_new_cli_flags || self.forbid_new_env_vars || self.forbid_new_compat_branches
    }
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
pub struct EffectiveRules {
    pub enabled: BTreeSet<String>,
    pub enforced: BTreeSet<String>,
    pub disabled: BTreeSet<String>,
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
    pub(crate) scope: crate::config::ScopeConfig,
    pub(super) rules: RuleSelection,
}

#[derive(Debug, Clone, Default)]
pub(super) struct RuleSelection {
    profile: Option<String>,
    pub(super) enabled: BTreeSet<String>,
    pub(super) disabled: BTreeSet<String>,
    pub(super) enforced: BTreeSet<String>,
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
        Self::from_toml_value_with_default_profile(&value, default_profile)
    }

    pub fn from_toml_value(value: &toml::Value) -> Result<Self> {
        Self::from_toml_value_inner(value, None)
    }

    pub fn from_toml_value_with_default_profile(
        value: &toml::Value,
        default_profile: &str,
    ) -> Result<Self> {
        Self::from_toml_value_inner(value, Some(default_profile))
    }

    fn from_toml_value_inner(value: &toml::Value, default_profile: Option<&str>) -> Result<Self> {
        let mut raw = crate::config::parse_raw_toml(value)?;
        if let Some(profile) = default_profile
            && raw.rules.profile.is_none()
            && raw.rules.enable.is_none()
        {
            raw.rules.profile = Some(profile.to_owned());
        }
        let enabled = parse_enabled(raw.analysis.enabled)?;
        let rules = parse_rule_selection(raw.rules)?;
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

    pub fn is_rule_selection_override_key(key: &str) -> bool {
        matches!(key, "rules.enable" | "rules.profile" | "rules.enforce")
    }

    pub fn is_rules_enable_override_key(key: &str) -> bool {
        key == "rules.enable"
    }

    pub fn is_rules_profile_override_key(key: &str) -> bool {
        key == "rules.profile"
    }

    pub fn toml_declares_profile(value: &toml::Value) -> bool {
        value
            .get("rules")
            .and_then(toml::Value::as_table)
            .is_some_and(|rules| rules.contains_key("profile"))
    }

    pub fn clear_toml_profile(value: &mut toml::Value) {
        if let Some(rules) = value.get_mut("rules").and_then(toml::Value::as_table_mut) {
            rules.remove("profile");
        }
    }

    /// Removes the built-in default `rules.profile` from `defaults` when `configured`
    /// explicitly declares `rules.enable` without `rules.profile`, so explicit rule lists
    /// do not accidentally inherit starter rules.
    pub fn prepare_toml_for_merge(defaults: &mut toml::Value, configured: &toml::Value) {
        let configured_rules = configured.get("rules").and_then(toml::Value::as_table);
        let declares_enable = configured_rules.is_some_and(|rules| rules.contains_key("enable"));
        let declares_profile = configured_rules.is_some_and(|rules| rules.contains_key("profile"));
        if declares_enable && !declares_profile {
            Self::clear_toml_profile(defaults);
        }
    }

    pub fn clear_toml_rule_declarations(value: &mut toml::Value) {
        if let Some(rules) = value.get_mut("rules").and_then(toml::Value::as_table_mut) {
            rules.remove("profile");
            rules.remove("enable");
            rules.remove("enforce");
        }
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
        let mut excluded = super::ignored_relative_paths(&self.scope.ignore_paths, paths)?;
        if self.scope.include_generated && self.scope.include_hidden {
            return Ok(excluded);
        }
        for path in paths {
            let normalized = path.replace('\\', "/");
            let mut segments = normalized.split('/').filter(|seg| !seg.is_empty()).peekable();
            while let Some(seg) = segments.next() {
                let is_dir_segment = segments.peek().is_some();
                if !self.scope.include_hidden && seg.starts_with('.') && seg != "." && seg != ".."
                {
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
        let ratchets = &self.engine.architecture.ratchets;
        SurfaceRatchets {
            forbid_new_cli_flags: ratchets.forbid_new_cli_flags,
            forbid_new_env_vars: ratchets.forbid_new_env_vars,
            forbid_new_compat_branches: ratchets.forbid_new_compat_branches,
        }
    }

    pub fn has_declared_architecture_contracts(&self) -> bool {
        !self.engine.architecture.is_empty()
    }

    pub fn churn_mode(&self) -> Option<ChurnMode> {
        self.engine.churn
    }

    pub fn set_churn_mode(&mut self, mode: ChurnMode) {
        self.engine.churn = Some(mode);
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

    pub fn effective_rules(&self) -> EffectiveRules {
        EffectiveRules {
            enabled: self.effective_enabled_rules(),
            enforced: self.rules.enforced.clone(),
            disabled: self.rules.disabled.clone(),
        }
    }

    pub fn effective_thresholds(&self) -> ThresholdSettings {
        self.engine.effective_thresholds()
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

    pub(crate) fn effective_config(&self, root: PathBuf, reproducible: bool) -> EffectiveConfig {
        EffectiveConfig {
            path: root,
            thresholds: self.engine.effective_thresholds(),
            min_duplicate_file_lines: self.engine.effective_min_duplicate_file_lines(),
            filters: crate::execution::ScanFilterArgs {
                include_hidden: self.scope.include_hidden,
                include_generated: self.scope.include_generated,
                no_gitignore: self.scope.no_gitignore,
                exclude_tests: self.scope.exclude_tests,
                ignore_paths: self.scope.ignore_paths.clone(),
            },
            churn: Some(self.engine.churn.unwrap_or(ChurnMode::Auto)),
            churn_window_days: Some(
                self.engine
                    .churn_window_days
                    .unwrap_or(DEFAULT_CHURN_WINDOW_DAYS),
            ),
            churn_max_commit_lines: Some(
                self.engine
                    .churn_max_commit_lines
                    .unwrap_or(DEFAULT_CHURN_MAX_COMMIT_LINES),
            ),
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
                || default_enabled)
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
    let (explicit_enable, expanded_enable) =
        parse_rule_list(&raw_enable, "rules.enable", &registered, false)?;
    let (explicit_disable, expanded_disable) =
        parse_rule_list(&raw.disable, "rules.disable", &registered, false)?;
    let (explicit_enforce, expanded_enforce) =
        parse_rule_list(&raw.enforce, "rules.enforce", &registered, true)?;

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
    let disabled = expanded_disable;
    let mut enforced = expanded_enforce;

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
