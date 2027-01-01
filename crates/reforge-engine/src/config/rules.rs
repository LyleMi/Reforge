use std::collections::BTreeSet;

use anyhow::{Result, bail};
use reforge_schema::{ANALYSIS_CODEBASE, RuleActivation};

use crate::model::{Rule, RuleMaturity};

use super::{Analysis, RawRulesConfig};

pub const DEFAULT_RULE_PROFILE: &str = "starter";
pub const AGENT_GUARD_RULE_PROFILE: &str = "agent-guard";
pub const FULL_RULE_PROFILE: &str = "full";

pub(super) const RULE_DECLARATION_KEYS: &[&str] = &["profile", "enable", "enforce"];

const STARTER_PROFILE_RULES: &[Rule] = &[
    Rule::LargeFile,
    Rule::LongFunction,
    Rule::DependencyCycle,
    Rule::DuplicateFile,
];

const AGENT_GUARD_EXTRA_RULES: &[Rule] = &[
    Rule::ComplexFunction,
    Rule::DeepNesting,
    Rule::LargeType,
    Rule::RedefinedName,
    Rule::AntiGaming,
    Rule::ArchitectureContract,
    Rule::ArtificialFragmentation,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuleProfile {
    Starter,
    AgentGuard,
    Full,
}

impl RuleProfile {
    fn parse(name: &str) -> Option<Self> {
        match name {
            DEFAULT_RULE_PROFILE => Some(Self::Starter),
            AGENT_GUARD_RULE_PROFILE => Some(Self::AgentGuard),
            FULL_RULE_PROFILE => Some(Self::Full),
            _ => None,
        }
    }

    fn rules(self) -> Vec<Rule> {
        match self {
            Self::Starter => STARTER_PROFILE_RULES.to_vec(),
            Self::AgentGuard => STARTER_PROFILE_RULES
                .iter()
                .chain(AGENT_GUARD_EXTRA_RULES.iter())
                .copied()
                .collect(),
            Self::Full => Rule::ALL.to_vec(),
        }
    }
}

/// Expand a named `[rules] profile` (`"starter"`, `"agent-guard"`, or `"full"`)
/// into its canonical rule IDs.
pub(crate) fn profile_rules(profile: &str) -> Option<Vec<String>> {
    let parsed = RuleProfile::parse(profile)?;
    let mut rules: Vec<String> = parsed
        .rules()
        .into_iter()
        .map(|rule| rule.rule_id().to_owned())
        .collect();
    if parsed == RuleProfile::Full {
        rules.sort();
    }
    Some(rules)
}

#[derive(Debug, Clone, Default)]
pub(crate) struct RuleSelection {
    profile: Option<String>,
    enabled: BTreeSet<Rule>,
    disabled: BTreeSet<Rule>,
    enforced: BTreeSet<Rule>,
    explicit_only: bool,
}

impl RuleSelection {
    pub(crate) fn profile(&self) -> Option<&str> {
        self.profile.as_deref()
    }

    pub(crate) fn disabled(&self) -> &BTreeSet<Rule> {
        &self.disabled
    }

    pub(crate) fn enforced(&self) -> &BTreeSet<Rule> {
        &self.enforced
    }

    pub(crate) fn activation(&self, kind: Rule, default_enabled: bool) -> RuleActivation {
        if self.disabled.contains(&kind) {
            RuleActivation::Disabled
        } else if self.enforced.contains(&kind) {
            RuleActivation::Enforce
        } else if self.enabled.contains(&kind) {
            RuleActivation::Enable
        } else if !self.explicit_only && default_enabled {
            RuleActivation::Default
        } else {
            RuleActivation::Disabled
        }
    }

    pub(crate) fn is_enabled(&self, kind: Rule, default_enabled: bool) -> bool {
        self.activation(kind, default_enabled).is_active()
    }

    pub(crate) fn is_enforced(&self, kind: Rule) -> bool {
        self.activation(kind, false) == RuleActivation::Enforce
    }

    pub(crate) fn enable_default_check_rules(&mut self) {
        self.profile = None;
        self.enabled = RuleProfile::AgentGuard
            .rules()
            .into_iter()
            .filter(|rule| {
                *rule != Rule::ArchitectureContract
                    && !self.disabled.contains(rule)
                    && !self.enforced.contains(rule)
            })
            .collect();
    }

    pub(crate) fn enable_architecture_contract(&mut self) {
        let contract = Rule::ArchitectureContract;
        if !self.disabled.contains(&contract) && !self.enforced.contains(&contract) {
            self.enabled.insert(contract);
        }
    }

    pub(crate) fn select_explicit(&mut self, rules: &[String]) -> Result<()> {
        let (explicit, mut expanded) = parse_rule_list(rules, "--rule", false)?;
        self.profile = None;
        self.enforced.clear();
        self.explicit_only = true;
        for rule in &explicit {
            self.disabled.remove(rule);
        }
        for rule in &self.disabled {
            expanded.remove(rule);
        }
        self.enabled = expanded;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn insert_enabled(&mut self, kind: Rule) {
        self.enabled.insert(kind);
    }

    #[cfg(test)]
    pub(crate) fn insert_disabled(&mut self, kind: Rule) {
        self.disabled.insert(kind);
    }

    #[cfg(test)]
    pub(crate) fn insert_enforced(&mut self, kind: Rule) {
        self.enforced.insert(kind);
    }
}

pub(crate) fn parse_enabled(values: Option<Vec<String>>) -> Result<BTreeSet<Analysis>> {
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

pub(crate) fn parse_rule_selection(raw: RawRulesConfig) -> Result<RuleSelection> {
    let parsed_profile = raw
        .profile
        .as_deref()
        .map(|profile| {
            RuleProfile::parse(profile).ok_or_else(|| {
                anyhow::anyhow!("rules.profile must be one of agent-guard, starter, full")
            })
        })
        .transpose()?;
    let profile = raw.profile;
    let mut enabled = parsed_profile
        .map(RuleProfile::rules)
        .unwrap_or_default()
        .into_iter()
        .collect::<BTreeSet<_>>();

    let raw_enable = raw.enable.unwrap_or_default();
    let raw_enforce = raw.enforce.unwrap_or_default();
    let (explicit_enable, expanded_enable) = parse_rule_list(&raw_enable, "rules.enable", false)?;
    let (explicit_disable, expanded_disable) =
        parse_rule_list(&raw.disable, "rules.disable", false)?;
    let (explicit_enforce, expanded_enforce) =
        parse_rule_list(&raw_enforce, "rules.enforce", true)?;

    validate_disjoint_rule_sets(&explicit_enable, &explicit_disable, &explicit_enforce)?;

    for &kind in &explicit_enforce {
        let entry = crate::manifest::rule_spec(kind);
        if entry.maturity != RuleMaturity::Stable {
            bail!(
                "rules.enforce only accepts stable rules; `{}` is preview",
                kind.rule_id()
            );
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
    stable_only_wildcards: bool,
) -> Result<(BTreeSet<Rule>, BTreeSet<Rule>)> {
    let mut seen_raw = BTreeSet::new();
    let mut explicit = BTreeSet::new();
    let mut expanded = BTreeSet::new();
    for (index, rule) in values.iter().enumerate() {
        let rule = rule.as_str();
        if !seen_raw.insert(rule) {
            bail!("duplicate rule `{rule}` in {key}");
        }
        if let Some(matched) = expand_rule_wildcard(rule, stable_only_wildcards)? {
            expanded.extend(matched);
            continue;
        }
        if !rule.starts_with("reforge.") || rule.matches('.').count() < 2 {
            bail!("{key}[{index}] must use a complete rule ID");
        }
        let Some(kind) = Rule::from_rule_id(rule) else {
            bail!("unknown rule `{rule}` in {key}");
        };
        explicit.insert(kind);
        expanded.insert(kind);
    }
    Ok((explicit, expanded))
}

fn expand_rule_wildcard(pattern: &str, stable_only: bool) -> Result<Option<Vec<Rule>>> {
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
    let matched = crate::manifest::rule_registry()
        .iter()
        .filter(|spec| filter_analysis.is_none_or(|analysis| spec.analysis == analysis))
        .filter(|spec| !stable_only || spec.maturity == RuleMaturity::Stable)
        .map(|spec| spec.kind)
        .collect::<Vec<_>>();
    Ok(Some(matched))
}

fn validate_disjoint_rule_sets(
    enabled: &BTreeSet<Rule>,
    disabled: &BTreeSet<Rule>,
    enforced: &BTreeSet<Rule>,
) -> Result<()> {
    for (left, left_name, right, right_name) in [
        (enabled, "rules.enable", disabled, "rules.disable"),
        (enforced, "rules.enforce", disabled, "rules.disable"),
        (enabled, "rules.enable", enforced, "rules.enforce"),
    ] {
        if let Some(rule) = left.intersection(right).next() {
            bail!(
                "rule `{}` appears in both {left_name} and {right_name}",
                rule.rule_id()
            );
        }
    }
    Ok(())
}
