use std::collections::BTreeSet;

use reforge_engine::api::{self, Analysis};

use crate::configuration::{default_config, merge_config, profile_rules_for};

use super::{str_at, string_set};

pub(super) struct EffectiveRules {
    pub(super) enabled: BTreeSet<String>,
    pub(super) enforced: BTreeSet<String>,
    pub(super) disabled: BTreeSet<String>,
}

fn all_registered_rules() -> Vec<(String, bool, bool)> {
    let analyses = BTreeSet::from([Analysis::Codebase, Analysis::Dataflow]);
    api::rules(&analyses)
        .into_iter()
        .filter_map(|entry| {
            let id = entry["rule"].as_str()?.to_string();
            let default_enabled = entry["default_enabled"].as_bool().unwrap_or(false);
            let enforceable = entry["enforceable"].as_bool().unwrap_or(false);
            Some((id, default_enabled, enforceable))
        })
        .collect()
}

pub(super) fn expand_rule_patterns(patterns: &BTreeSet<String>) -> BTreeSet<String> {
    let registered = all_registered_rules();
    let mut expanded = BTreeSet::new();
    for pattern in patterns {
        if let Some(prefix) = pattern.strip_suffix(".*") {
            let dot_prefix = format!("{prefix}.");
            for (rule, _, _) in &registered {
                if rule.starts_with(&dot_prefix) {
                    expanded.insert(rule.clone());
                }
            }
        } else {
            expanded.insert(pattern.clone());
        }
    }
    expanded
}

pub(super) fn effective_rules(raw: &toml::Value) -> EffectiveRules {
    let registered = all_registered_rules();
    let mut merged: toml::Value =
        toml::from_str(default_config()).expect("built-in configuration must be valid");
    merge_config(&mut merged, raw.clone());

    let disabled = expand_rule_patterns(&string_set(&merged, "rules.disable"));
    let mut enforced = BTreeSet::new();
    for pattern in string_set(&merged, "rules.enforce") {
        if let Some(prefix) = pattern.strip_suffix(".*") {
            let dot_prefix = format!("{prefix}.");
            for (rule, _, enforceable) in &registered {
                if *enforceable && rule.starts_with(&dot_prefix) {
                    enforced.insert(rule.clone());
                }
            }
        } else {
            enforced.insert(pattern);
        }
    }

    let mut enabled = BTreeSet::new();
    if let Some(profile) = str_at(raw, "rules.profile")
        && let Some(profile_list) = profile_rules_for(profile)
    {
        enabled.extend(profile_list);
        enabled.extend(expand_rule_patterns(&string_set(raw, "rules.enable")));
    } else {
        enabled.extend(expand_rule_patterns(&string_set(&merged, "rules.enable")));
    }
    for (rule, default_enabled, _) in &registered {
        if *default_enabled {
            enabled.insert(rule.clone());
        }
    }
    enabled.extend(enforced.iter().cloned());
    for rule in &disabled {
        enabled.remove(rule);
        enforced.remove(rule);
    }

    EffectiveRules {
        enabled,
        enforced,
        disabled,
    }
}
