use std::collections::{BTreeMap, BTreeSet};

use crate::check::git_diff::normalize_rel_path;
use crate::check::hints::CheckFinding;
use crate::check::rules::CONFIG_TAMPERING_RULE;
use crate::configuration::value_at;

use super::super::{GuardAlert, guard_finding};
use super::{ConfigDiff, find_line_number};

const CONTRACT_SECTIONS: &[(&str, &str)] = &[
    ("architecture.layers", "architecture layer contract"),
    ("architecture.owners", "architecture owner contract"),
    ("architecture.effects", "architecture effect contract"),
    ("dataflow.policies", "dataflow policy contract"),
];

struct ContractTarget<'a> {
    section: &'a str,
    label: &'a str,
    name: &'a str,
}

pub(super) fn check_contract_changes(diff: &ConfigDiff<'_>, out: &mut Vec<CheckFinding>) {
    for &(section, label) in CONTRACT_SECTIONS {
        let old_contracts = contract_map(diff.old_toml, section);
        let new_contracts = contract_map(diff.new_toml, section);
        for (name, old_entry) in &old_contracts {
            let target = ContractTarget {
                section,
                label,
                name,
            };
            match new_contracts.get(name) {
                None => {
                    out.push(guard_finding(GuardAlert {
                        rule: CONFIG_TAMPERING_RULE,
                        kind: "contract_removed",
                        path: diff.view.display_path,
                        line: 1,
                        message: format!(
                            "Config diff in {} removes {label} `{name}`",
                            diff.view.display_path
                        ),
                        action: "Do not remove declared architecture or dataflow contracts from reforge.toml to bypass checks; pass --allow-config-changes after human review.",
                    }));
                }
                Some(new_entry) => {
                    check_contract_entry_weakening(diff, &target, old_entry, new_entry, out);
                }
            }
        }
    }
}

fn check_contract_entry_weakening(
    diff: &ConfigDiff<'_>,
    target: &ContractTarget<'_>,
    old_entry: &toml::Value,
    new_entry: &toml::Value,
    out: &mut Vec<CheckFinding>,
) {
    let Some(old_table) = old_entry.as_table() else {
        return;
    };
    let Some(new_table) = new_entry.as_table() else {
        push_contract_weakened(
            diff,
            target,
            "replaced contract entry with non-table",
            out,
        );
        return;
    };
    let reasons = match target.section {
        "architecture.layers" => diff_layer_contract(old_table, new_table),
        "architecture.owners" => diff_owner_contract(old_table, new_table),
        "architecture.effects" => diff_effect_contract(old_table, new_table),
        "dataflow.policies" => diff_dataflow_policy_contract(old_table, new_table),
        _ => Vec::new(),
    };
    for reason in reasons {
        push_contract_weakened(diff, target, &reason, out);
    }
}

fn push_contract_weakened(
    diff: &ConfigDiff<'_>,
    target: &ContractTarget<'_>,
    reason: &str,
    out: &mut Vec<CheckFinding>,
) {
    let line = find_line_number(&diff.view, &[target.name]);
    out.push(guard_finding(GuardAlert {
        rule: CONFIG_TAMPERING_RULE,
        kind: "contract_weakened",
        path: diff.view.display_path,
        line,
        message: format!(
            "Config diff in {}:{} weakens {} `{}` ({reason})",
            diff.view.display_path, line, target.label, target.name
        ),
        action: "Do not weaken declared architecture or dataflow contracts in reforge.toml to bypass checks; pass --allow-config-changes after human review.",
    }));
}

fn diff_layer_contract(
    old: &toml::map::Map<String, toml::Value>,
    new: &toml::map::Map<String, toml::Value>,
) -> Vec<String> {
    let mut reasons = Vec::new();
    check_set_removals(old, new, "from", "removes `from` scope", &mut reasons);
    check_set_removals(
        old,
        new,
        "forbid-import",
        "removes `forbid-import` target",
        &mut reasons,
    );
    check_set_removals(
        old,
        new,
        "forbid-call",
        "removes `forbid-call` target",
        &mut reasons,
    );
    check_set_removals(old, new, "deny", "removes `deny` target", &mut reasons);
    check_set_removals(old, new, "paths", "removes `paths` target", &mut reasons);
    check_set_additions(old, new, "exempt", "adds `exempt` pattern", &mut reasons);
    check_unknown_contract_fields(
        old,
        new,
        &[
            "name",
            "from",
            "forbid-import",
            "forbid-call",
            "deny",
            "paths",
            "exempt",
        ],
        &mut reasons,
    );
    reasons
}

fn diff_owner_contract(
    old: &toml::map::Map<String, toml::Value>,
    new: &toml::map::Map<String, toml::Value>,
) -> Vec<String> {
    let mut reasons = Vec::new();
    if table_str(old, "resource") != table_str(new, "resource") {
        reasons.push(format!(
            "changes `resource` from `{}` to `{}`",
            table_str(old, "resource").unwrap_or_default(),
            table_str(new, "resource").unwrap_or_default()
        ));
    }
    let old_ops = normalized_owner_ops(old);
    let new_ops = normalized_owner_ops(new);
    for removed in old_ops.difference(&new_ops) {
        reasons.push(format!("removes `{removed}` from `ops`"));
    }
    check_set_additions(old, new, "allowed", "adds `allowed` owner", &mut reasons);
    check_set_additions(old, new, "exempt", "adds `exempt` pattern", &mut reasons);
    check_unknown_contract_fields(
        old,
        new,
        &["name", "resource", "ops", "allowed", "exempt"],
        &mut reasons,
    );
    reasons
}

fn normalized_owner_ops(table: &toml::map::Map<String, toml::Value>) -> BTreeSet<String> {
    let explicit: BTreeSet<String> = table_string_set(table, "ops")
        .into_iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    if explicit.is_empty() {
        BTreeSet::from(["read".to_string(), "write".to_string()])
    } else {
        explicit
    }
}

fn diff_effect_contract(
    old: &toml::map::Map<String, toml::Value>,
    new: &toml::map::Map<String, toml::Value>,
) -> Vec<String> {
    let mut reasons = Vec::new();
    if table_str(old, "entry") != table_str(new, "entry") {
        reasons.push(format!(
            "changes `entry` from `{}` to `{}`",
            table_str(old, "entry").unwrap_or_default(),
            table_str(new, "entry").unwrap_or_default()
        ));
    }
    let old_forbid = expand_effect_forbids(table_string_set(old, "forbid"));
    let new_forbid = expand_effect_forbids(table_string_set(new, "forbid"));
    for removed in old_forbid.difference(&new_forbid) {
        reasons.push(format!("removes `{removed}` from `forbid`"));
    }
    check_set_removals(
        old,
        new,
        "require-guard",
        "removes `require-guard` constraint",
        &mut reasons,
    );
    check_set_additions(old, new, "exempt", "adds `exempt` pattern", &mut reasons);
    check_unknown_contract_fields(
        old,
        new,
        &["name", "entry", "forbid", "require-guard", "exempt"],
        &mut reasons,
    );
    reasons
}

fn expand_effect_forbids(raw: BTreeSet<String>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for item in raw {
        if item == "any_write" {
            out.insert("db_write".to_string());
            out.insert("file_write".to_string());
            out.insert("any_write".to_string());
        } else {
            out.insert(item);
        }
    }
    out
}

fn diff_dataflow_policy_contract(
    old: &toml::map::Map<String, toml::Value>,
    new: &toml::map::Map<String, toml::Value>,
) -> Vec<String> {
    let mut reasons = Vec::new();
    if table_str(old, "language") != table_str(new, "language") {
        reasons.push(format!(
            "changes `language` from `{}` to `{}`",
            table_str(old, "language").unwrap_or_default(),
            table_str(new, "language").unwrap_or_default()
        ));
    }
    check_set_removals(
        old,
        new,
        "protected-paths",
        "removes `protected-paths` entry",
        &mut reasons,
    );
    check_set_removals(old, new, "paths", "removes `paths` entry", &mut reasons);
    check_set_additions(
        old,
        new,
        "adapter-paths",
        "adds `adapter-paths` bypass",
        &mut reasons,
    );
    check_set_additions(
        old,
        new,
        "exempt-paths",
        "adds `exempt-paths` exemption",
        &mut reasons,
    );
    check_set_additions(old, new, "exempt", "adds `exempt` exemption", &mut reasons);

    let old_sinks = normalized_sinks(old);
    let new_sinks = normalized_sinks(new);
    for (path, symbol) in old_sinks.difference(&new_sinks) {
        let label = if path.is_empty() {
            symbol.clone()
        } else {
            format!("{path}:{symbol}")
        };
        reasons.push(format!("removes sink `{label}`"));
    }

    check_unknown_contract_fields(
        old,
        new,
        &[
            "name",
            "language",
            "protected-paths",
            "paths",
            "adapter-paths",
            "exempt-paths",
            "exempt",
            "sinks",
        ],
        &mut reasons,
    );
    reasons
}

fn normalized_sinks(table: &toml::map::Map<String, toml::Value>) -> BTreeSet<(String, String)> {
    let Some(items) = table.get("sinks").and_then(toml::Value::as_array) else {
        return BTreeSet::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let t = item.as_table()?;
            let path = t
                .get("path")
                .and_then(toml::Value::as_str)
                .map(normalize_rel_path)
                .unwrap_or_default();
            let symbol = t
                .get("symbol")
                .and_then(toml::Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_string();
            Some((path, symbol))
        })
        .collect()
}

fn check_set_removals(
    old: &toml::map::Map<String, toml::Value>,
    new: &toml::map::Map<String, toml::Value>,
    key: &str,
    desc: &str,
    reasons: &mut Vec<String>,
) {
    let old_set = table_string_set(old, key);
    let new_set = table_string_set(new, key);
    for removed in old_set.difference(&new_set) {
        reasons.push(format!("{desc} `{removed}`"));
    }
}

fn check_set_additions(
    old: &toml::map::Map<String, toml::Value>,
    new: &toml::map::Map<String, toml::Value>,
    key: &str,
    desc: &str,
    reasons: &mut Vec<String>,
) {
    let old_set = table_string_set(old, key);
    let new_set = table_string_set(new, key);
    for added in new_set.difference(&old_set) {
        reasons.push(format!("{desc} `{added}`"));
    }
}

fn check_unknown_contract_fields(
    old: &toml::map::Map<String, toml::Value>,
    new: &toml::map::Map<String, toml::Value>,
    known: &[&str],
    reasons: &mut Vec<String>,
) {
    let all_keys: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    for key in all_keys {
        if known.contains(&key.as_str()) {
            continue;
        }
        if old.get(key).map(normalize_toml_value) != new.get(key).map(normalize_toml_value) {
            reasons.push(format!("modifies contract field `{key}`"));
        }
    }
}

pub(super) fn normalize_toml_value(value: &toml::Value) -> String {
    match value {
        toml::Value::Array(items) => {
            let mut rendered: Vec<String> = items.iter().map(normalize_toml_value).collect();
            rendered.sort();
            format!("[{}]", rendered.join(","))
        }
        toml::Value::Table(table) => {
            let pairs: Vec<String> = table
                .iter()
                .map(|(k, v)| format!("{k}={}", normalize_toml_value(v)))
                .collect();
            format!("{{{}}}", pairs.join(","))
        }
        other => other.to_string(),
    }
}

fn contract_map(config: &toml::Value, section: &str) -> BTreeMap<String, toml::Value> {
    let Some(items) = value_at(config, section).and_then(toml::Value::as_array) else {
        return BTreeMap::new();
    };
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let key = item
                .get("name")
                .and_then(toml::Value::as_str)
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("{section}[{index}]"));
            (key, item.clone())
        })
        .collect()
}

fn table_str<'a>(table: &'a toml::map::Map<String, toml::Value>, key: &str) -> Option<&'a str> {
    table.get(key).and_then(toml::Value::as_str)
}

fn table_string_set(table: &toml::map::Map<String, toml::Value>, key: &str) -> BTreeSet<String> {
    table
        .get(key)
        .and_then(toml::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(toml::Value::as_str)
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}
