use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use crate::configuration::{default_config, value_at};

use super::super::rules::CONFIG_TAMPERING_RULE;
use super::super::git_diff::{normalize_rel_path, read_config_revisions};
use super::super::hints::CheckFinding;
use super::{GuardAlert, GuardContext, guard_finding};

mod thresholds;
use thresholds::check_threshold_relaxations;

const CONTRACT_SECTIONS: &[(&str, &str)] = &[
    ("architecture.layers", "architecture layer contract"),
    ("architecture.owners", "architecture owner contract"),
    ("architecture.effects", "architecture effect contract"),
    ("dataflow.policies", "dataflow policy contract"),
];

const CONFIG_ACTION: &str = "Do not weaken reforge.toml (suppressions, ignore-paths, thresholds, or rules) to silence findings; fix the code or re-run with --allow-config-changes after human review.";

pub(self) struct ConfigDiffView<'a> {
    pub(self) display_path: &'a str,
    pub(self) new_text: &'a str,
    pub(self) added_lines: &'a [(usize, String)],
}

pub(self) struct ConfigDiff<'a> {
    pub(self) view: ConfigDiffView<'a>,
    pub(self) old_toml: &'a toml::Value,
    pub(self) new_toml: &'a toml::Value,
}

pub(super) fn evaluate_config_tampering(ctx: &GuardContext<'_>, out: &mut Vec<CheckFinding>) {
    let Some(config_path) = ctx.config_path else {
        return;
    };
    let canonical_root = std::fs::canonicalize(ctx.root).unwrap_or_else(|_| ctx.root.to_path_buf());
    let canonical_cfg =
        std::fs::canonicalize(config_path).unwrap_or_else(|_| config_path.to_path_buf());

    let in_root_rel = canonical_cfg
        .strip_prefix(&canonical_root)
        .ok()
        .map(|rel| normalize_rel_path(&rel.to_string_lossy()));
    let file_in_scope = in_root_rel.as_deref().and_then(|rel| ctx.scope.get(rel));

    if !should_inspect_config(&ctx.scope.diff_source, in_root_rel.is_some(), file_in_scope) {
        return;
    }

    let Some(revisions) = read_config_revisions(&ctx.scope.diff_source, &canonical_cfg) else {
        return;
    };
    let Some(new_text) = revisions.new_text else {
        return;
    };
    if revisions
        .old_text
        .as_deref()
        .is_some_and(|old| normalize_newlines(old) == normalize_newlines(&new_text))
    {
        return;
    }
    let Ok(new_toml) = toml::from_str::<toml::Value>(&new_text) else {
        return;
    };

    let display_path = resolve_config_display_path(
        &canonical_root,
        &canonical_cfg,
        in_root_rel.as_deref(),
        &revisions.git_rel,
    );
    let added_lines = file_in_scope
        .map(|file| file.added_lines.as_slice())
        .unwrap_or(&[]);
    let view = ConfigDiffView {
        display_path: &display_path,
        new_text: &new_text,
        added_lines,
    };

    match revisions.old_text {
        Some(old_text) => {
            if let Ok(old_toml) = toml::from_str::<toml::Value>(&old_text) {
                let diff = ConfigDiff {
                    view,
                    old_toml: &old_toml,
                    new_toml: &new_toml,
                };
                diff.evaluate(out);
            }
        }
        None => check_new_config_weakenings(&view, &new_toml, out),
    }
}

fn should_inspect_config(
    source: &super::super::git_diff::DiffSource,
    is_inside_root: bool,
    file_in_scope: Option<&super::super::git_diff::ChangedFile>,
) -> bool {
    if is_inside_root {
        return file_in_scope.is_some_and(|file| file.has_hunk_data);
    }
    source.is_git_diff_mode()
}

fn resolve_config_display_path(
    canonical_root: &Path,
    canonical_cfg: &Path,
    in_root_rel: Option<&str>,
    git_rel: &str,
) -> String {
    if let Some(rel) = in_root_rel {
        return rel.to_string();
    }
    relative_path_between(canonical_root, canonical_cfg)
        .map(|path| normalize_rel_path(&path.to_string_lossy()))
        .unwrap_or_else(|| normalize_rel_path(git_rel))
}

fn relative_path_between(base: &Path, target: &Path) -> Option<PathBuf> {
    let base_parts: Vec<Component<'_>> = base.components().collect();
    let target_parts: Vec<Component<'_>> = target.components().collect();
    let mut shared: usize = 0;
    while shared < base_parts.len()
        && shared < target_parts.len()
        && base_parts[shared] == target_parts[shared]
    {
        shared += 1;
    }
    if shared == 0 {
        return None;
    }
    let mut out = PathBuf::new();
    for _ in shared..base_parts.len() {
        out.push("..");
    }
    for part in &target_parts[shared..] {
        out.push(part.as_os_str());
    }
    Some(out)
}

fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n")
}

fn check_new_config_weakenings(
    view: &ConfigDiffView<'_>,
    new_toml: &toml::Value,
    out: &mut Vec<CheckFinding>,
) {
    check_suppression_additions(view, None, new_toml, out);
    for rule in string_set(new_toml, "rules.disable") {
        let line = find_line_number(view, &[&rule, "disable"]);
        out.push(guard_finding(GuardAlert {
            rule: CONFIG_TAMPERING_RULE,
            kind: "rule_disabled",
            path: view.display_path,
            line,
            message: format!(
                "Config diff in {}:{} disables Reforge rule(s): `{rule}`",
                view.display_path, line
            ),
            action: CONFIG_ACTION,
        }));
    }
}

impl ConfigDiff<'_> {
    fn evaluate(&self, out: &mut Vec<CheckFinding>) {
        check_suppression_additions(&self.view, Some(self.old_toml), self.new_toml, out);
        self.check_rule_changes(out);
        self.check_scope_narrowing(out);
        self.check_preset_weakening(out);
        self.check_ratchet_disabling(out);
        self.check_removed_contracts(out);
        check_threshold_relaxations(self, out);
    }

    fn check_rule_changes(&self, out: &mut Vec<CheckFinding>) {
        let old_disable = string_set(self.old_toml, "rules.disable");
        let new_disable = string_set(self.new_toml, "rules.disable");
        for rule in new_disable.difference(&old_disable) {
            let line = find_line_number(&self.view, &[rule, "disable"]);
            out.push(guard_finding(GuardAlert {
                rule: CONFIG_TAMPERING_RULE,
                kind: "rule_disabled",
                path: self.view.display_path,
                line,
                message: format!(
                    "Config diff in {}:{} disables Reforge rule(s): `{rule}`",
                    self.view.display_path, line
                ),
                action: CONFIG_ACTION,
            }));
        }

        let old_enable = string_set(self.old_toml, "rules.enable");
        let new_enable = string_set(self.new_toml, "rules.enable");
        let old_enforce = string_set(self.old_toml, "rules.enforce");
        let new_enforce = string_set(self.new_toml, "rules.enforce");

        for rule in &old_enable {
            if !new_enable.contains(rule) && !new_enforce.contains(rule) {
                out.push(guard_finding(GuardAlert {
                    rule: CONFIG_TAMPERING_RULE,
                    kind: "rule_removed",
                    path: self.view.display_path,
                    line: 1,
                    message: format!(
                        "Config diff in {} removes rule declaration `{rule}`",
                        self.view.display_path
                    ),
                    action: "Do not remove enabled or enforced rules from reforge.toml to clear findings; pass --allow-config-changes after human review.",
                }));
            }
        }

        for rule in &old_enforce {
            if !new_enforce.contains(rule) {
                out.push(guard_finding(GuardAlert {
                    rule: CONFIG_TAMPERING_RULE,
                    kind: "rule_removed",
                    path: self.view.display_path,
                    line: 1,
                    message: format!(
                        "Config diff in {} removes rule declaration `{rule}` from rules.enforce",
                        self.view.display_path
                    ),
                    action: "Do not remove or demote enforced rules in reforge.toml to clear findings; pass --allow-config-changes after human review.",
                }));
            }
        }

        let old_analyses = analysis_enabled_set(self.old_toml);
        let new_analyses = analysis_enabled_set(self.new_toml);
        for analysis in old_analyses.difference(&new_analyses) {
            let line = find_line_number(&self.view, &["enabled", "[analysis]"]);
            out.push(guard_finding(GuardAlert {
                rule: CONFIG_TAMPERING_RULE,
                kind: "scope_narrowed",
                path: self.view.display_path,
                line,
                message: format!(
                    "Config diff in {}:{} removes analysis `{analysis}` from analysis.enabled",
                    self.view.display_path, line
                ),
                action: CONFIG_ACTION,
            }));
        }
    }

    fn check_scope_narrowing(&self, out: &mut Vec<CheckFinding>) {
        let old_exclude_tests = bool_at(self.old_toml, "scope.exclude-tests").unwrap_or(false);
        let new_exclude_tests = bool_at(self.new_toml, "scope.exclude-tests").unwrap_or(false);
        if !old_exclude_tests && new_exclude_tests {
            let line = find_line_number(&self.view, &["exclude-tests"]);
            out.push(guard_finding(GuardAlert {
                rule: CONFIG_TAMPERING_RULE,
                kind: "scope_narrowed",
                path: self.view.display_path,
                line,
                message: format!(
                    "Config diff in {}:{} sets exclude-tests = true",
                    self.view.display_path, line
                ),
                action: CONFIG_ACTION,
            }));
        }

        let old_ignores = string_set(self.old_toml, "scope.ignore-paths");
        let new_ignores = string_set(self.new_toml, "scope.ignore-paths");
        for pattern in new_ignores.difference(&old_ignores) {
            let line = find_line_number(&self.view, &[pattern, "ignore-paths"]);
            out.push(guard_finding(GuardAlert {
                rule: CONFIG_TAMPERING_RULE,
                kind: "scope_narrowed",
                path: self.view.display_path,
                line,
                message: format!(
                    "Config diff in {}:{} adds scope ignore-paths pattern `{pattern}`",
                    self.view.display_path, line
                ),
                action: CONFIG_ACTION,
            }));
        }

        self.check_disabled_scope_booleans(out);
    }

    fn check_disabled_scope_booleans(&self, out: &mut Vec<CheckFinding>) {
        let defaults: toml::Value =
            toml::from_str(default_config()).expect("built-in configuration must be valid");
        let Some(scope_defaults) = value_at(&defaults, "scope").and_then(toml::Value::as_table)
        else {
            return;
        };
        for (key, val) in scope_defaults {
            if !val.is_bool() || key == "exclude-tests" {
                continue;
            }
            let full = format!("scope.{key}");
            if bool_at(self.old_toml, &full) == Some(true)
                && !bool_at(self.new_toml, &full).unwrap_or(false)
            {
                let line = find_line_number(&self.view, &[key]);
                out.push(guard_finding(GuardAlert {
                    rule: CONFIG_TAMPERING_RULE,
                    kind: "scope_narrowed",
                    path: self.view.display_path,
                    line,
                    message: format!(
                        "Config diff in {}:{} narrows scan scope by disabling `{key}`",
                        self.view.display_path, line
                    ),
                    action: CONFIG_ACTION,
                }));
            }
        }
    }

    fn check_preset_weakening(&self, out: &mut Vec<CheckFinding>) {
        let old_preset = str_at(self.old_toml, "codebase.preset").unwrap_or("balanced");
        let new_preset = str_at(self.new_toml, "codebase.preset").unwrap_or("balanced");
        if preset_strictness_rank(new_preset) < preset_strictness_rank(old_preset) {
            let line = find_line_number(&self.view, &["preset"]);
            out.push(guard_finding(GuardAlert {
                rule: CONFIG_TAMPERING_RULE,
                kind: "policy_weakened",
                path: self.view.display_path,
                line,
                message: format!(
                    "Config diff in {}:{} weakens codebase preset from `{old_preset}` to `{new_preset}`",
                    self.view.display_path, line
                ),
                action: CONFIG_ACTION,
            }));
        }
    }

    fn check_ratchet_disabling(&self, out: &mut Vec<CheckFinding>) {
        let Some(old_ratchets) =
            value_at(self.old_toml, "architecture.ratchets").and_then(toml::Value::as_table)
        else {
            return;
        };
        for (key, val) in old_ratchets {
            if !key.starts_with("forbid-new-") || val.as_bool() != Some(true) {
                continue;
            }
            let full = format!("architecture.ratchets.{key}");
            if !bool_at(self.new_toml, &full).unwrap_or(false) {
                let line = find_line_number(&self.view, &[key, "ratchets"]);
                out.push(guard_finding(GuardAlert {
                    rule: CONFIG_TAMPERING_RULE,
                    kind: "ratchet_disabled",
                    path: self.view.display_path,
                    line,
                    message: format!(
                        "Config diff in {}:{} disables architecture surface ratchet `{key}`",
                        self.view.display_path, line
                    ),
                    action: CONFIG_ACTION,
                }));
            }
        }
    }

    fn check_removed_contracts(&self, out: &mut Vec<CheckFinding>) {
        for &(section, label) in CONTRACT_SECTIONS {
            let old_contracts = contract_identities(self.old_toml, section);
            let new_contracts = contract_identities(self.new_toml, section);
            for name in old_contracts.difference(&new_contracts) {
                out.push(guard_finding(GuardAlert {
                    rule: CONFIG_TAMPERING_RULE,
                    kind: "contract_removed",
                    path: self.view.display_path,
                    line: 1,
                    message: format!(
                        "Config diff in {} removes {label} `{name}`",
                        self.view.display_path
                    ),
                    action: "Do not remove declared architecture or dataflow contracts from reforge.toml to bypass checks; pass --allow-config-changes after human review.",
                }));
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SuppressionKey {
    rule: String,
    path: String,
    line: Option<i64>,
}

fn suppression_counts(config: &toml::Value) -> BTreeMap<SuppressionKey, usize> {
    let mut counts = BTreeMap::new();
    let Some(entries) = config.get("suppressions").and_then(toml::Value::as_array) else {
        return counts;
    };
    for entry in entries {
        let Some(table) = entry.as_table() else {
            continue;
        };
        let key = SuppressionKey {
            rule: table
                .get("rule")
                .and_then(toml::Value::as_str)
                .unwrap_or_default()
                .to_string(),
            path: table
                .get("path")
                .and_then(toml::Value::as_str)
                .unwrap_or_default()
                .to_string(),
            line: table.get("line").and_then(toml::Value::as_integer),
        };
        *counts.entry(key).or_insert(0) += 1;
    }
    counts
}

fn check_suppression_additions(
    view: &ConfigDiffView<'_>,
    old_toml: Option<&toml::Value>,
    new_toml: &toml::Value,
    out: &mut Vec<CheckFinding>,
) {
    let old_counts = old_toml.map(suppression_counts).unwrap_or_default();
    let new_counts = suppression_counts(new_toml);
    for (key, new_count) in new_counts {
        let old_count = old_counts.get(&key).copied().unwrap_or(0);
        if new_count > old_count {
            let line = find_line_number(view, &[&key.path, &key.rule, "[[suppressions]]"]);
            out.push(guard_finding(GuardAlert {
                rule: CONFIG_TAMPERING_RULE,
                kind: "suppression_added",
                path: view.display_path,
                line,
                message: format!(
                    "Config diff in {}:{} adds a new [[suppressions]] entry (`{}` on `{}`)",
                    view.display_path, line, key.rule, key.path
                ),
                action: CONFIG_ACTION,
            }));
        }
    }
}

fn preset_strictness_rank(preset: &str) -> u8 {
    match preset {
        "strict" => 2,
        "relaxed" => 0,
        _ => 1,
    }
}

fn contract_identities(config: &toml::Value, section: &str) -> BTreeSet<String> {
    let Some(items) = value_at(config, section).and_then(toml::Value::as_array) else {
        return BTreeSet::new();
    };
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            item.get("name")
                .and_then(toml::Value::as_str)
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("{section}[{index}]"))
        })
        .collect()
}

fn bool_at(config: &toml::Value, path: &str) -> Option<bool> {
    value_at(config, path).and_then(toml::Value::as_bool)
}

fn str_at<'a>(config: &'a toml::Value, path: &str) -> Option<&'a str> {
    value_at(config, path).and_then(toml::Value::as_str)
}

fn string_set(config: &toml::Value, path: &str) -> BTreeSet<String> {
    value_at(config, path)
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

fn analysis_enabled_set(config: &toml::Value) -> BTreeSet<String> {
    let explicit = string_set(config, "analysis.enabled");
    if explicit.is_empty() {
        BTreeSet::from(["codebase".to_string()])
    } else {
        explicit
    }
}

pub(self) fn find_line_number(view: &ConfigDiffView<'_>, needles: &[&str]) -> usize {
    for needle in needles {
        if needle.is_empty() {
            continue;
        }
        if let Some((line_no, _)) = view.added_lines.iter().find(|(_, text)| {
            let trimmed = text.trim();
            !trimmed.starts_with('#') && trimmed.contains(needle)
        }) {
            return *line_no;
        }
    }
    for needle in needles {
        if needle.is_empty() {
            continue;
        }
        if let Some((index, _)) = view.new_text.lines().enumerate().find(|(_, text)| {
            let trimmed = text.trim();
            !trimmed.starts_with('#') && trimmed.contains(needle)
        }) {
            return index + 1;
        }
    }
    1
}

#[cfg(test)]
mod tests;
