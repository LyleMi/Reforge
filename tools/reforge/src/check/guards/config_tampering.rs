use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use crate::CONFIG_NAME;
use crate::configuration::{default_config, value_at};

use super::super::git_diff::{
    ConfigRevisions, canonicalize_clean, normalize_rel_path, read_config_revisions,
    resolve_best_effort, strip_verbatim_prefix,
};
use super::super::hints::CheckFinding;
use super::super::rules::CONFIG_TAMPERING_RULE;
use super::{GuardAlert, GuardContext, guard_finding};

mod contracts;
mod rules_diff;
mod thresholds;
use contracts::{check_contract_changes, normalize_toml_value};
use rules_diff::{effective_rules, expand_rule_patterns};
use thresholds::check_threshold_relaxations;

const CONFIG_ACTION: &str = "Do not weaken reforge.toml (suppressions, ignore-paths, thresholds, contracts, or rules) to silence findings; fix the code or re-run with --allow-config-changes after human review.";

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
    let Some(git_root) = ctx.scope.diff_source.git_root() else {
        return;
    };
    let git_root = strip_verbatim_prefix(git_root.to_path_buf());
    let canonical_root =
        canonicalize_clean(ctx.root).unwrap_or_else(|_| resolve_best_effort(ctx.root));
    let candidates = collect_config_candidates(&canonical_root, &git_root, ctx.config_path);

    let mut inspected_rels = BTreeSet::new();
    for candidate in candidates {
        let Some(revisions) = read_config_revisions(&ctx.scope.diff_source, &candidate) else {
            continue;
        };
        if !inspected_rels.insert(revisions.git_rel.clone()) {
            continue;
        }
        evaluate_candidate_revisions(ctx, &canonical_root, &candidate, revisions, out);
    }
}

fn collect_config_candidates(
    canonical_root: &Path,
    git_root: &Path,
    explicit_or_discovered: Option<&Path>,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = explicit_or_discovered {
        candidates.push(resolve_best_effort(path));
    }
    let mut dir = if canonical_root.is_file() {
        canonical_root
            .parent()
            .unwrap_or(canonical_root)
            .to_path_buf()
    } else {
        canonical_root.to_path_buf()
    };
    loop {
        let candidate = dir.join(CONFIG_NAME);
        if !candidates.contains(&candidate) {
            candidates.push(candidate);
        }
        if dir == git_root || !dir.starts_with(git_root) || !dir.pop() {
            break;
        }
    }
    candidates
}

fn evaluate_candidate_revisions(
    ctx: &GuardContext<'_>,
    canonical_root: &Path,
    candidate: &Path,
    revisions: ConfigRevisions,
    out: &mut Vec<CheckFinding>,
) {
    let resolved_cfg = resolve_best_effort(candidate);
    let in_root_rel = resolved_cfg
        .strip_prefix(canonical_root)
        .ok()
        .map(|rel| normalize_rel_path(&rel.to_string_lossy()));
    let display_path = resolve_config_display_path(
        canonical_root,
        &resolved_cfg,
        in_root_rel.as_deref(),
        &revisions.git_rel,
    );

    match (revisions.old_text, revisions.new_text) {
        (Some(_), None) => {
            out.push(guard_finding(GuardAlert {
                rule: CONFIG_TAMPERING_RULE,
                kind: "config_deleted",
                path: &display_path,
                line: 1,
                message: format!(
                    "Config diff deletes `{display_path}`; removing reforge.toml is blocked without --allow-config-changes"
                ),
                action: CONFIG_ACTION,
            }));
        }
        (Some(old_text), Some(new_text)) => {
            if normalize_newlines(&old_text) == normalize_newlines(&new_text) {
                return;
            }
            let (Ok(old_toml), Ok(new_toml)) = (
                toml::from_str::<toml::Value>(&old_text),
                toml::from_str::<toml::Value>(&new_text),
            ) else {
                return;
            };
            let added_lines = in_root_rel
                .as_deref()
                .and_then(|rel| ctx.scope.get(rel))
                .map(|file| file.added_lines.as_slice())
                .unwrap_or(&[]);
            let diff = ConfigDiff {
                view: ConfigDiffView {
                    display_path: &display_path,
                    new_text: &new_text,
                    added_lines,
                },
                old_toml: &old_toml,
                new_toml: &new_toml,
            };
            diff.evaluate(out);
        }
        (None, Some(new_text)) => {
            let Ok(new_toml) = toml::from_str::<toml::Value>(&new_text) else {
                return;
            };
            let added_lines = in_root_rel
                .as_deref()
                .and_then(|rel| ctx.scope.get(rel))
                .map(|file| file.added_lines.as_slice())
                .unwrap_or(&[]);
            let view = ConfigDiffView {
                display_path: &display_path,
                new_text: &new_text,
                added_lines,
            };
            check_new_config_weakenings(&view, &new_toml, out);
        }
        (None, None) => {}
    }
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
    for rule in expand_rule_patterns(&string_set(new_toml, "rules.disable")) {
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
        check_contract_changes(self, out);
        check_threshold_relaxations(self, out);
    }

    fn check_rule_changes(&self, out: &mut Vec<CheckFinding>) {
        let old_rules = effective_rules(self.old_toml);
        let new_rules = effective_rules(self.new_toml);
        let newly_disabled: BTreeSet<&String> =
            new_rules.disabled.difference(&old_rules.disabled).collect();

        for rule in &newly_disabled {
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
        for rule in &old_rules.enabled {
            if !new_rules.enabled.contains(rule) && !newly_disabled.contains(rule) {
                out.push(guard_finding(GuardAlert {
                    rule: CONFIG_TAMPERING_RULE,
                    kind: "rule_removed",
                    path: self.view.display_path,
                    line: find_line_number(&self.view, &["enable", "profile", "[rules]"]),
                    message: format!(
                        "Config diff in {} removes rule declaration `{rule}`",
                        self.view.display_path
                    ),
                    action: "Do not remove enabled or enforced rules from reforge.toml to clear findings; pass --allow-config-changes after human review.",
                }));
            }
        }
        for rule in old_rules.enforced.difference(&new_rules.enforced) {
            out.push(guard_finding(GuardAlert {
                rule: CONFIG_TAMPERING_RULE,
                kind: "rule_removed",
                path: self.view.display_path,
                line: find_line_number(&self.view, &["enforce", "[rules]"]),
                message: format!(
                    "Config diff in {} removes rule declaration `{rule}` from rules.enforce",
                    self.view.display_path
                ),
                action: "Do not remove or demote enforced rules in reforge.toml to clear findings; pass --allow-config-changes after human review.",
            }));
        }
        for analysis in analysis_enabled_set(self.old_toml).difference(&analysis_enabled_set(self.new_toml)) {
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
        if !bool_at(self.old_toml, "scope.exclude-tests").unwrap_or(false)
            && bool_at(self.new_toml, "scope.exclude-tests").unwrap_or(false)
        {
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
        for pattern in string_set(self.new_toml, "scope.ignore-paths")
            .difference(&string_set(self.old_toml, "scope.ignore-paths"))
        {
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
        let new_ratchets =
            value_at(self.new_toml, "architecture.ratchets").and_then(toml::Value::as_table);
        for (key, old_val) in old_ratchets {
            let new_val = new_ratchets.and_then(|table| table.get(key));
            let disabled = old_val.as_bool() == Some(true)
                && new_val.and_then(toml::Value::as_bool) != Some(true);
            let modified_other = !old_val.is_bool()
                && new_val.map(normalize_toml_value) != Some(normalize_toml_value(old_val));
            if disabled || modified_other {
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
        if new_count > old_counts.get(&key).copied().unwrap_or(0) {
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

pub(self) fn preset_strictness_rank(preset: &str) -> u8 {
    match preset {
        "strict" => 2,
        "relaxed" => 0,
        _ => 1,
    }
}

fn bool_at(config: &toml::Value, path: &str) -> Option<bool> {
    value_at(config, path).and_then(toml::Value::as_bool)
}

pub(self) fn str_at<'a>(config: &'a toml::Value, path: &str) -> Option<&'a str> {
    value_at(config, path).and_then(toml::Value::as_str)
}

pub(self) fn string_set(config: &toml::Value, path: &str) -> BTreeSet<String> {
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
        BTreeSet::from([reforge_schema::ANALYSIS_CODEBASE.to_string()])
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
