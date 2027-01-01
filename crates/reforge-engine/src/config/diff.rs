use std::collections::{BTreeMap, BTreeSet};

use crate::execution::ThresholdField;
use crate::model::Rule;

use super::{
    CapabilityAstPatternConfig, CapabilityRuleConfig, Config, ConfigSuppression, LayerRuleConfig,
};

pub const CONFIG_ACTION: &str = "Do not weaken reforge.toml (suppressions, ignore-paths, thresholds, contracts, or rules) to silence findings; fix the code or re-run with --allow-config-changes after human review.";
const RULE_REMOVAL_ACTION: &str = "Do not remove enabled or enforced rules from reforge.toml to clear findings; pass --allow-config-changes after human review.";
const ENFORCE_REMOVAL_ACTION: &str = "Do not remove or demote enforced rules in reforge.toml to clear findings; pass --allow-config-changes after human review.";
const THRESHOLD_ACTION: &str = "Fix the structural issue instead of raising thresholds in reforge.toml, or pass --allow-config-changes after human review.";
const CONTRACT_REMOVED_ACTION: &str = "Do not remove declared architecture contracts from reforge.toml to bypass checks; pass --allow-config-changes after human review.";
const CONTRACT_WEAKENED_ACTION: &str = "Do not weaken declared architecture contracts in reforge.toml to bypass checks; pass --allow-config-changes after human review.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigRelaxation {
    pub kind: &'static str,
    pub message: String,
    pub action: &'static str,
    pub search_needles: Vec<String>,
}

/// Diffs `old` vs `new` (or `None` vs `new` for newly added `reforge.toml`)
/// using typed `Config` semantics.
pub fn diff_config_relaxations(old: Option<&Config>, new: &Config) -> Vec<ConfigRelaxation> {
    let mut out = Vec::new();
    let baseline;
    let (old_ref, is_new_file) = match old {
        Some(old) => (old, false),
        None => {
            baseline = {
                let mut cfg = Config::defaults();
                cfg.enable_default_check_rules();
                cfg
            };
            (&baseline, true)
        }
    };
    ConfigDiffer {
        old: old_ref,
        new,
        out: &mut out,
    }
    .diff_all(is_new_file);
    out
}

struct ConfigDiffer<'a> {
    old: &'a Config,
    new: &'a Config,
    out: &'a mut Vec<ConfigRelaxation>,
}

impl ConfigDiffer<'_> {
    fn diff_all(&mut self, is_new_file: bool) {
        self.diff_rules(is_new_file);
        self.diff_suppressions();
        self.diff_scope();
        self.diff_preset_and_thresholds();
        self.diff_ratchets();
        self.diff_contracts();
    }

    fn push(
        &mut self,
        kind: &'static str,
        message: impl Into<String>,
        action: &'static str,
        search_needles: impl IntoIterator<Item = String>,
    ) {
        self.out.push(ConfigRelaxation {
            kind,
            message: message.into(),
            action,
            search_needles: search_needles.into_iter().collect(),
        });
    }

    fn diff_rules(&mut self, is_new_file: bool) {
        let old_enabled = self.old.effective_enabled_rules();
        let new_enabled = self.new.effective_enabled_rules();
        let newly_disabled: BTreeSet<Rule> = if is_new_file {
            self.new.rules.disabled().clone()
        } else {
            self.new
                .rules
                .disabled()
                .difference(self.old.rules.disabled())
                .copied()
                .collect()
        };
        for &rule in &newly_disabled {
            let id = rule.rule_id();
            self.push(
                "rule_disabled",
                format!("disables Reforge rule(s): `{id}`"),
                CONFIG_ACTION,
                [id.to_owned(), "disable".into()],
            );
        }
        if is_new_file && new_enabled.is_empty() {
            self.push(
                "rule_removed",
                "enables zero Reforge rules in newly added configuration",
                RULE_REMOVAL_ACTION,
                ["enable".into(), "[rules]".into()],
            );
        } else {
            for rule in &old_enabled {
                let kind = Rule::from_rule_id(rule);
                let is_disabled = kind.is_some_and(|k| newly_disabled.contains(&k));
                if !new_enabled.contains(rule) && !is_disabled {
                    let message = if is_new_file {
                        format!("omits default check rule `{rule}` in newly added configuration")
                    } else {
                        format!("removes rule declaration `{rule}`")
                    };
                    self.push(
                        "rule_removed",
                        message,
                        RULE_REMOVAL_ACTION,
                        ["enable".into(), "profile".into(), "[rules]".into()],
                    );
                }
            }
        }
        if !is_new_file {
            for &rule in self
                .old
                .rules
                .enforced()
                .difference(self.new.rules.enforced())
            {
                self.push(
                    "rule_removed",
                    format!(
                        "removes rule declaration `{}` from rules.enforce",
                        rule.rule_id()
                    ),
                    ENFORCE_REMOVAL_ACTION,
                    ["enforce".into(), "[rules]".into()],
                );
            }
            for analysis in self.old.enabled().difference(self.new.enabled()) {
                self.push(
                    "scope_narrowed",
                    format!(
                        "removes analysis `{}` from analysis.enabled",
                        analysis.as_str()
                    ),
                    CONFIG_ACTION,
                    ["enabled".into(), "[analysis]".into()],
                );
            }
        }
    }

    fn diff_scope(&mut self) {
        if !self.old.scope.exclude_tests && self.new.scope.exclude_tests {
            self.push(
                "scope_narrowed",
                "sets exclude-tests = true",
                CONFIG_ACTION,
                ["exclude-tests".into()],
            );
        }
        for raw_pattern in
            normalized_path_diff(&self.new.scope.ignore_paths, &self.old.scope.ignore_paths)
        {
            self.push(
                "scope_narrowed",
                format!("adds scope ignore-paths pattern `{raw_pattern}`"),
                CONFIG_ACTION,
                [raw_pattern.to_owned(), "ignore-paths".into()],
            );
        }
        self.push_disabled_bools(
            [
                (
                    "include-hidden",
                    self.old.scope.include_hidden,
                    self.new.scope.include_hidden,
                ),
                (
                    "include-generated",
                    self.old.scope.include_generated,
                    self.new.scope.include_generated,
                ),
                (
                    "no-gitignore",
                    self.old.scope.no_gitignore,
                    self.new.scope.no_gitignore,
                ),
            ],
            "scope_narrowed",
            "narrows scan scope by disabling",
            None,
        );
    }

    fn diff_preset_and_thresholds(&mut self) {
        let old_preset = self.old.preset.unwrap_or_default();
        let new_preset = self.new.preset.unwrap_or_default();
        if new_preset.strictness_rank() < old_preset.strictness_rank() {
            self.push(
                "policy_weakened",
                format!(
                    "weakens codebase preset from `{}` to `{}`",
                    old_preset.as_str(),
                    new_preset.as_str()
                ),
                CONFIG_ACTION,
                ["preset".into()],
            );
        }

        let old_thresholds = self.old.effective_thresholds();
        let new_thresholds = self.new.effective_thresholds();

        for &field in ThresholdField::ALL {
            if self.old.explicit_threshold(field).is_none()
                && self.new.explicit_threshold(field).is_none()
            {
                continue;
            }
            let old_val = field.get(&old_thresholds);
            let new_val = field.get(&new_thresholds);
            if new_val > old_val {
                self.push_threshold_relaxed(field.short_key(), old_val, new_val);
            }
        }

        let old_dup = self.old.effective_min_duplicate_file_lines();
        let new_dup = self.new.effective_min_duplicate_file_lines();
        if new_dup > old_dup {
            self.push_threshold_relaxed("min-duplicate-file-lines", old_dup, new_dup);
        }
    }

    fn push_threshold_relaxed(&mut self, short_key: &str, old_val: usize, new_val: usize) {
        self.push(
            "threshold_relaxed",
            format!("relaxes threshold `{short_key}` from {old_val} to {new_val}"),
            THRESHOLD_ACTION,
            [short_key.to_owned()],
        );
    }

    fn diff_ratchets(&mut self) {
        let old_r = &self.old.architecture.ratchets;
        let new_r = &self.new.architecture.ratchets;
        self.push_disabled_bools(
            [
                (
                    "forbid-new-cli-flags",
                    old_r.forbid_new_cli_flags,
                    new_r.forbid_new_cli_flags,
                ),
                (
                    "forbid-new-env-vars",
                    old_r.forbid_new_env_vars,
                    new_r.forbid_new_env_vars,
                ),
                (
                    "forbid-new-compat-branches",
                    old_r.forbid_new_compat_branches,
                    new_r.forbid_new_compat_branches,
                ),
            ],
            "ratchet_disabled",
            "disables architecture surface ratchet",
            Some("ratchets"),
        );
    }

    fn diff_contracts(&mut self) {
        self.diff_named_contracts(
            &self.old.architecture.layers,
            &self.new.architecture.layers,
            "architecture layer contract",
            |c| c.name.as_str(),
            diff_layer_contract,
        );
        self.diff_named_contracts(
            &self.old.architecture.capabilities,
            &self.new.architecture.capabilities,
            "architecture capability contract",
            |c| c.name.as_str(),
            diff_capability_contract,
        );
    }

    fn push_disabled_bools<const N: usize>(
        &mut self,
        entries: [(&str, bool, bool); N],
        kind: &'static str,
        prefix: &str,
        extra_needle: Option<&str>,
    ) {
        for (key, old_val, new_val) in entries {
            if old_val && !new_val {
                let mut search_needles = vec![key.to_owned()];
                if let Some(extra) = extra_needle {
                    search_needles.push(extra.to_owned());
                }
                self.push(
                    kind,
                    format!("{prefix} `{key}`"),
                    CONFIG_ACTION,
                    search_needles,
                );
            }
        }
    }

    fn diff_suppressions(&mut self) {
        let old_counts = suppression_counts(&self.old.suppressions);
        let new_counts = suppression_counts(&self.new.suppressions);
        for ((rule, norm_path, line), (new_count, raw_path)) in new_counts {
            let old_count = old_counts
                .get(&(rule, norm_path, line))
                .map_or(0, |(count, _)| *count);
            if new_count > old_count {
                let rule_id = rule.rule_id();
                self.push(
                    "suppression_added",
                    format!("adds a new [[suppressions]] entry (`{rule_id}` on `{raw_path}`)"),
                    CONFIG_ACTION,
                    [
                        raw_path.to_owned(),
                        rule_id.to_owned(),
                        "[[suppressions]]".into(),
                    ],
                );
            }
        }
    }

    fn diff_named_contracts<T>(
        &mut self,
        old_items: &[T],
        new_items: &[T],
        label: &str,
        name_of: impl Fn(&T) -> &str,
        diff_entry: impl Fn(&T, &T) -> Vec<String>,
    ) {
        let old_map: BTreeMap<&str, &T> =
            old_items.iter().map(|item| (name_of(item), item)).collect();
        let new_map: BTreeMap<&str, &T> =
            new_items.iter().map(|item| (name_of(item), item)).collect();
        for (name, old_entry) in old_map {
            match new_map.get(name) {
                None => self.push(
                    "contract_removed",
                    format!("removes {label} `{name}`"),
                    CONTRACT_REMOVED_ACTION,
                    [name.to_owned()],
                ),
                Some(new_entry) => {
                    for reason in diff_entry(old_entry, new_entry) {
                        self.push(
                            "contract_weakened",
                            format!("weakens {label} `{name}` ({reason})"),
                            CONTRACT_WEAKENED_ACTION,
                            [name.to_owned()],
                        );
                    }
                }
            }
        }
    }
}

fn suppression_counts(
    entries: &[ConfigSuppression],
) -> BTreeMap<(Rule, String, Option<usize>), (usize, &str)> {
    let mut counts = BTreeMap::new();
    for entry in entries {
        let norm_path = crate::pathing::normalize_control_path(&entry.path);
        let key = (entry.rule, norm_path, entry.line);
        counts
            .entry(key)
            .and_modify(|(count, _)| *count += 1)
            .or_insert((1, entry.path.as_str()));
    }
    counts
}

fn diff_layer_contract(old: &LayerRuleConfig, new: &LayerRuleConfig) -> Vec<String> {
    let mut reasons = Vec::new();
    push_normalized_path_difference(&old.from, &new.from, "removes `from` scope", &mut reasons);
    push_set_difference(
        &old.forbid_import,
        &new.forbid_import,
        "removes `forbid-import` target",
        &mut reasons,
    );
    push_set_difference(
        &old.forbid_call,
        &new.forbid_call,
        "removes `forbid-call` target",
        &mut reasons,
    );
    push_normalized_path_difference(
        &new.exempt,
        &old.exempt,
        "adds `exempt` pattern",
        &mut reasons,
    );
    reasons
}

fn diff_capability_contract(old: &CapabilityRuleConfig, new: &CapabilityRuleConfig) -> Vec<String> {
    let mut reasons = Vec::new();
    push_normalized_path_difference(
        &new.owner_paths,
        &old.owner_paths,
        "adds `owner-paths` owner",
        &mut reasons,
    );
    push_normalized_path_difference(
        &new.exempt,
        &old.exempt,
        "adds `exempt` pattern",
        &mut reasons,
    );
    let old_scope = keyed_map(&old.scope, crate::pathing::normalize_glob_pattern);
    let new_scope = keyed_map(&new.scope, crate::pathing::normalize_glob_pattern);
    if old_scope.is_empty() && !new_scope.is_empty() {
        reasons.push(format!(
            "restricts `scope` from all files to [{}]",
            new_scope.values().copied().collect::<Vec<_>>().join(", ")
        ));
    } else if !new_scope.is_empty() {
        for (key, raw) in &old_scope {
            if !new_scope.contains_key(key) {
                reasons.push(format!("removes `scope` pattern `{raw}`"));
            }
        }
    }
    push_set_difference(
        &old.forbid_imports,
        &new.forbid_imports,
        "removes `forbid-imports` target",
        &mut reasons,
    );
    push_set_difference(
        &old.forbid_calls,
        &new.forbid_calls,
        "removes `forbid-calls` target",
        &mut reasons,
    );
    for old_pat in &old.forbid_ast_patterns {
        let old_kind = old_pat.kind();
        let old_label = old_kind.kind_name();
        let matching_new = new
            .forbid_ast_patterns
            .iter()
            .filter(|candidate| candidate.kind() == old_kind)
            .collect::<Vec<_>>();
        if matching_new.is_empty() {
            reasons.push(format!("removes `forbid-ast-patterns` entry `{old_label}`"));
            continue;
        }
        let preserved = matching_new
            .iter()
            .any(|candidate| capability_pattern_at_least_as_strict(old_pat, candidate));
        if !preserved {
            reasons.push(format!("weakens `forbid-ast-patterns` entry `{old_label}`"));
        }
    }
    reasons
}

fn capability_pattern_at_least_as_strict(
    old: &CapabilityAstPatternConfig,
    new: &CapabilityAstPatternConfig,
) -> bool {
    if old.kind() != new.kind() {
        return false;
    }
    let old_set: BTreeSet<&str> = old.items().iter().map(String::as_str).collect();
    let new_set: BTreeSet<&str> = new.items().iter().map(String::as_str).collect();
    old_set.is_subset(&new_set) && new.min_required() <= old.min_required()
}

fn keyed_map<'a, K: Ord>(items: &'a [String], key: impl Fn(&'a str) -> K) -> BTreeMap<K, &'a str> {
    let mut out = BTreeMap::new();
    for item in items {
        out.entry(key(item.as_str())).or_insert(item.as_str());
    }
    out
}

fn diff_by_key<'a, K: Ord>(
    source: &'a [String],
    exclude: &'a [String],
    key: impl Fn(&'a str) -> K,
) -> Vec<&'a str> {
    let exclude_set: BTreeSet<K> = exclude.iter().map(|s| key(s.as_str())).collect();
    keyed_map(source, key)
        .into_iter()
        .filter(|(k, _)| !exclude_set.contains(k))
        .map(|(_, raw)| raw)
        .collect()
}

fn push_diff_by_key<'a, K: Ord>(
    source: &'a [String],
    exclude: &'a [String],
    key: impl Fn(&'a str) -> K,
    desc: &str,
    reasons: &mut Vec<String>,
) {
    for item in diff_by_key(source, exclude, key) {
        reasons.push(format!("{desc} `{item}`"));
    }
}

fn push_set_difference(
    source: &[String],
    exclude: &[String],
    desc: &str,
    reasons: &mut Vec<String>,
) {
    push_diff_by_key(source, exclude, |s| s, desc, reasons);
}

fn normalized_path_diff<'a>(source: &'a [String], exclude: &'a [String]) -> Vec<&'a str> {
    diff_by_key(source, exclude, crate::pathing::normalize_glob_pattern)
}

fn push_normalized_path_difference(
    source: &[String],
    exclude: &[String],
    desc: &str,
    reasons: &mut Vec<String>,
) {
    push_diff_by_key(
        source,
        exclude,
        crate::pathing::normalize_glob_pattern,
        desc,
        reasons,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff_toml(old: &str, new: &str) -> Vec<ConfigRelaxation> {
        let old_cfg = Config::parse_toml(old).unwrap();
        let new_cfg = Config::parse_toml(new).unwrap();
        diff_config_relaxations(Some(&old_cfg), &new_cfg)
    }

    #[test]
    fn capability_contract_diff_flags_weakenings_and_allows_tightening() {
        let base = r#"version = 2
[[architecture.capabilities]]
name = "syntax-parsing"
owner-paths = ["src/lang/**"]
forbid-calls = ["raw_scan"]
forbid-ast-patterns = [
  { kind = "delimiter-scanner-loop", literals = ["\"", "'", "\\", "//"], min-literals = 3 },
]
"#;

        let widened_owner = r#"version = 2
[[architecture.capabilities]]
name = "syntax-parsing"
owner-paths = ["src/lang/**", "src/hack/**"]
forbid-calls = ["raw_scan"]
forbid-ast-patterns = [
  { kind = "delimiter-scanner-loop", literals = ["\"", "'", "\\", "//"], min-literals = 3 },
]
"#;
        assert!(
            diff_toml(base, widened_owner)
                .iter()
                .any(|r| r.kind == "contract_weakened" && r.message.contains("owner-paths"))
        );

        let raised_threshold = r#"version = 2
[[architecture.capabilities]]
name = "syntax-parsing"
owner-paths = ["src/lang/**"]
forbid-calls = ["raw_scan"]
forbid-ast-patterns = [
  { kind = "delimiter-scanner-loop", literals = ["\"", "'", "\\", "//"], min-literals = 4 },
]
"#;
        assert!(
            diff_toml(base, raised_threshold)
                .iter()
                .any(|r| r.kind == "contract_weakened" && r.message.contains("forbid-ast-patterns"))
        );

        let restricted_scope = r#"version = 2
[[architecture.capabilities]]
name = "syntax-parsing"
owner-paths = ["src/lang/**"]
scope = ["src/only_one/**"]
forbid-calls = ["raw_scan"]
forbid-ast-patterns = [
  { kind = "delimiter-scanner-loop", literals = ["\"", "'", "\\", "//"], min-literals = 3 },
]
"#;
        assert!(
            diff_toml(base, restricted_scope)
                .iter()
                .any(|r| r.kind == "contract_weakened" && r.message.contains("restricts `scope`"))
        );

        let tightened = r#"version = 2
[[architecture.capabilities]]
name = "syntax-parsing"
owner-paths = ["src/lang/**"]
forbid-calls = ["raw_scan", "manual_lex"]
forbid-ast-patterns = [
  { kind = "delimiter-scanner-loop", literals = ["\"", "'", "\\", "//", "/*"], min-literals = 2 },
]
"#;
        assert!(
            diff_toml(base, tightened).is_empty(),
            "tightening a capability contract must not be flagged as tampering"
        );
    }

    #[test]
    fn formatting_only_path_glob_changes_do_not_fire_config_tampering() {
        let old = r#"version = 2
[scope]
ignore-paths = ["src\\gen/**", "./dist/", "././vendor\\out/"]

[[architecture.layers]]
name = "core"
from = ["src\\core/**", "./crates/core/"]
forbid-import = ["src/cli"]
exempt = ["./src\\core\\legacy.rs"]

[[architecture.capabilities]]
name = "syntax"
owner-paths = ["src\\lang/**", "./src/index.rs"]
scope = ["tools\\reforge\\src/**"]
forbid-calls = ["raw_scan"]
"#;
        let new = r#"version = 2
[scope]
ignore-paths = ["src/gen/**", "dist", "vendor/out"]

[[architecture.layers]]
name = "core"
from = ["src/core/**", "crates/core"]
forbid-import = ["src/cli"]
exempt = ["src/core/legacy.rs"]

[[architecture.capabilities]]
name = "syntax"
owner-paths = ["src/lang/**", "src/index.rs"]
scope = ["tools/reforge/src/**"]
forbid-calls = ["raw_scan"]
"#;
        let relaxations = diff_toml(old, new);
        assert!(
            relaxations.is_empty(),
            "formatting-only path changes must not trigger config tampering: {relaxations:?}"
        );
    }

    #[test]
    fn suppression_path_diff_uses_control_path_semantics() {
        let old_abs = r#"version = 2
[[suppressions]]
rule = "reforge.codebase.large_file"
path = "/src/foo.rs"
reason = "legacy"
"#;
        let new_rel = r#"version = 2
[[suppressions]]
rule = "reforge.codebase.large_file"
path = "src/foo.rs"
reason = "legacy"
"#;
        let relaxations = diff_toml(old_abs, new_rel);
        assert!(
            relaxations.iter().any(|r| r.kind == "suppression_added"),
            "changing suppression path from leading `/` to relative must be flagged: {relaxations:?}"
        );

        let old_equiv = r#"version = 2
[[suppressions]]
rule = "reforge.codebase.large_file"
path = '\\?\C:\repo\src\foo.rs'
reason = "legacy"

[[suppressions]]
rule = "reforge.codebase.duplicate_file"
path = './src\foo.rs/'
reason = "legacy"
"#;
        let new_equiv = r#"version = 2
[[suppressions]]
rule = "reforge.codebase.large_file"
path = "C:/repo/src/foo.rs"
reason = "legacy"

[[suppressions]]
rule = "reforge.codebase.duplicate_file"
path = "src/foo.rs"
reason = "legacy"
"#;
        let equiv_relaxations = diff_toml(old_equiv, new_equiv);
        assert!(
            equiv_relaxations.is_empty(),
            "equivalent control paths must not trigger config tampering: {equiv_relaxations:?}"
        );
    }
}
