use std::collections::{BTreeMap, BTreeSet};

use crate::execution::{ScopeConfig, ThresholdField};

use super::{
    CapabilityAstPatternConfig, CapabilityRuleConfig, ConfigFile, ConfigSuppression,
    LayerRuleConfig,
};

pub(crate) const CONFIG_ACTION: &str = "Do not weaken reforge.toml (suppressions, ignore-paths, thresholds, contracts, or rules) to silence findings; fix the code or re-run with --allow-config-changes after human review.";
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

pub(crate) fn diff_engine_and_scope_relaxations(
    old_engine: &ConfigFile,
    new_engine: &ConfigFile,
    old_scope: &ScopeConfig,
    new_scope: &ScopeConfig,
    out: &mut Vec<ConfigRelaxation>,
) {
    let mut differ = ConfigDiffer {
        old_engine,
        new_engine,
        old_scope,
        new_scope,
        out,
    };
    differ.diff_all();
}

struct ConfigDiffer<'a> {
    old_engine: &'a ConfigFile,
    new_engine: &'a ConfigFile,
    old_scope: &'a ScopeConfig,
    new_scope: &'a ScopeConfig,
    out: &'a mut Vec<ConfigRelaxation>,
}

impl ConfigDiffer<'_> {
    fn diff_all(&mut self) {
        push_suppression_additions(
            &self.old_engine.suppressions,
            &self.new_engine.suppressions,
            self.out,
        );
        self.diff_scope();
        self.diff_preset_and_thresholds();
        self.diff_ratchets();
        self.diff_contracts();
    }

    fn diff_scope(&mut self) {
        if !self.old_scope.exclude_tests && self.new_scope.exclude_tests {
            self.out.push(ConfigRelaxation {
                kind: "scope_narrowed",
                message: "sets exclude-tests = true".into(),
                action: CONFIG_ACTION,
                search_needles: vec!["exclude-tests".into()],
            });
        }
        let old_ignores: BTreeSet<String> = self
            .old_scope
            .ignore_paths
            .iter()
            .map(|p| normalize_config_path_pattern(p))
            .collect();
        let mut new_ignores: BTreeMap<String, &str> = BTreeMap::new();
        for pattern in &self.new_scope.ignore_paths {
            new_ignores
                .entry(normalize_config_path_pattern(pattern))
                .or_insert(pattern.as_str());
        }
        for (normalized, raw_pattern) in new_ignores {
            if !old_ignores.contains(&normalized) {
                self.out.push(ConfigRelaxation {
                    kind: "scope_narrowed",
                    message: format!("adds scope ignore-paths pattern `{raw_pattern}`"),
                    action: CONFIG_ACTION,
                    search_needles: vec![raw_pattern.to_owned(), "ignore-paths".into()],
                });
            }
        }
        for (key, old_val, new_val) in [
            (
                "include-hidden",
                self.old_scope.include_hidden,
                self.new_scope.include_hidden,
            ),
            (
                "include-generated",
                self.old_scope.include_generated,
                self.new_scope.include_generated,
            ),
            (
                "no-gitignore",
                self.old_scope.no_gitignore,
                self.new_scope.no_gitignore,
            ),
        ] {
            if old_val && !new_val {
                self.out.push(ConfigRelaxation {
                    kind: "scope_narrowed",
                    message: format!("narrows scan scope by disabling `{key}`"),
                    action: CONFIG_ACTION,
                    search_needles: vec![key.into()],
                });
            }
        }
    }

    fn diff_preset_and_thresholds(&mut self) {
        let old_preset = self.old_engine.preset.unwrap_or_default();
        let new_preset = self.new_engine.preset.unwrap_or_default();
        if new_preset.strictness_rank() < old_preset.strictness_rank() {
            self.out.push(ConfigRelaxation {
                kind: "policy_weakened",
                message: format!(
                    "weakens codebase preset from `{}` to `{}`",
                    old_preset.as_str(),
                    new_preset.as_str()
                ),
                action: CONFIG_ACTION,
                search_needles: vec!["preset".into()],
            });
        }

        let old_thresholds = self.old_engine.effective_thresholds();
        let new_thresholds = self.new_engine.effective_thresholds();

        for field in ThresholdField::ALL {
            if self.old_engine.explicit_threshold(field).is_none()
                && self.new_engine.explicit_threshold(field).is_none()
            {
                continue;
            }
            let old_val = field.get(&old_thresholds);
            let new_val = field.get(&new_thresholds);
            if new_val > old_val {
                self.push_threshold_relaxed(field.short_key(), old_val, new_val);
            }
        }

        let old_dup = self.old_engine.effective_min_duplicate_file_lines();
        let new_dup = self.new_engine.effective_min_duplicate_file_lines();
        if new_dup > old_dup {
            self.push_threshold_relaxed("min-duplicate-file-lines", old_dup, new_dup);
        }
    }

    fn push_threshold_relaxed(&mut self, short_key: &str, old_val: usize, new_val: usize) {
        self.out.push(ConfigRelaxation {
            kind: "threshold_relaxed",
            message: format!("relaxes threshold `{short_key}` from {old_val} to {new_val}"),
            action: THRESHOLD_ACTION,
            search_needles: vec![short_key.to_owned()],
        });
    }

    fn diff_ratchets(&mut self) {
        let old_r = &self.old_engine.architecture.ratchets;
        let new_r = &self.new_engine.architecture.ratchets;
        for (key, old_val, new_val) in [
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
        ] {
            if old_val && !new_val {
                self.out.push(ConfigRelaxation {
                    kind: "ratchet_disabled",
                    message: format!("disables architecture surface ratchet `{key}`"),
                    action: CONFIG_ACTION,
                    search_needles: vec![key.into(), "ratchets".into()],
                });
            }
        }
    }

    fn diff_contracts(&mut self) {
        diff_named_contracts(
            &self.old_engine.architecture.layers,
            &self.new_engine.architecture.layers,
            "architecture layer contract",
            |c| c.name.as_str(),
            diff_layer_contract,
            self.out,
        );
        diff_named_contracts(
            &self.old_engine.architecture.capabilities,
            &self.new_engine.architecture.capabilities,
            "architecture capability contract",
            |c| c.name.as_str(),
            diff_capability_contract,
            self.out,
        );
    }
}

fn normalize_config_path_pattern(path: &str) -> String {
    crate::pathing::normalize_glob_pattern(path)
}

fn suppression_counts(
    entries: &[ConfigSuppression],
) -> BTreeMap<(String, String, Option<usize>), (usize, String)> {
    let mut counts = BTreeMap::new();
    for entry in entries {
        let rule = entry.rule.rule_id().to_owned();
        let norm_path = crate::pathing::normalize_control_path(&entry.path);
        let key = (rule, norm_path, entry.line);
        counts
            .entry(key)
            .and_modify(|(count, _)| *count += 1)
            .or_insert_with(|| (1, entry.path.clone()));
    }
    counts
}

fn push_suppression_additions(
    old_entries: &[ConfigSuppression],
    new_entries: &[ConfigSuppression],
    out: &mut Vec<ConfigRelaxation>,
) {
    let old_counts = suppression_counts(old_entries);
    let new_counts = suppression_counts(new_entries);
    for ((rule, norm_path, line), (new_count, raw_path)) in new_counts {
        let old_count = old_counts
            .get(&(rule.clone(), norm_path, line))
            .map_or(0, |(count, _)| *count);
        if new_count > old_count {
            out.push(ConfigRelaxation {
                kind: "suppression_added",
                message: format!("adds a new [[suppressions]] entry (`{rule}` on `{raw_path}`)"),
                action: CONFIG_ACTION,
                search_needles: vec![raw_path, rule, "[[suppressions]]".into()],
            });
        }
    }
}

fn diff_named_contracts<T>(
    old_items: &[T],
    new_items: &[T],
    label: &str,
    name_of: impl Fn(&T) -> &str,
    diff_entry: impl Fn(&T, &T) -> Vec<String>,
    out: &mut Vec<ConfigRelaxation>,
) {
    let old_map: BTreeMap<&str, &T> = old_items.iter().map(|item| (name_of(item), item)).collect();
    let new_map: BTreeMap<&str, &T> = new_items.iter().map(|item| (name_of(item), item)).collect();
    for (name, old_entry) in old_map {
        match new_map.get(name) {
            None => out.push(ConfigRelaxation {
                kind: "contract_removed",
                message: format!("removes {label} `{name}`"),
                action: CONTRACT_REMOVED_ACTION,
                search_needles: vec![name.to_owned()],
            }),
            Some(new_entry) => {
                for reason in diff_entry(old_entry, new_entry) {
                    out.push(ConfigRelaxation {
                        kind: "contract_weakened",
                        message: format!("weakens {label} `{name}` ({reason})"),
                        action: CONTRACT_WEAKENED_ACTION,
                        search_needles: vec![name.to_owned()],
                    });
                }
            }
        }
    }
}

fn diff_layer_contract(old: &LayerRuleConfig, new: &LayerRuleConfig) -> Vec<String> {
    let mut reasons = Vec::new();
    push_normalized_path_difference(&old.from, &new.from, "removes `from` scope", &mut reasons);
    check_slice_removals(
        &old.forbid_import,
        &new.forbid_import,
        "removes `forbid-import` target",
        &mut reasons,
    );
    check_slice_removals(
        &old.forbid_call,
        &new.forbid_call,
        "removes `forbid-call` target",
        &mut reasons,
    );
    check_path_slice_additions(
        &old.exempt,
        &new.exempt,
        "adds `exempt` pattern",
        &mut reasons,
    );
    reasons
}

fn diff_capability_contract(old: &CapabilityRuleConfig, new: &CapabilityRuleConfig) -> Vec<String> {
    let mut reasons = Vec::new();
    check_path_slice_additions(
        &old.owner_paths,
        &new.owner_paths,
        "adds `owner-paths` owner",
        &mut reasons,
    );
    check_path_slice_additions(
        &old.exempt,
        &new.exempt,
        "adds `exempt` pattern",
        &mut reasons,
    );
    let old_scope = normalized_path_map(&old.scope);
    let new_scope = normalized_path_map(&new.scope);
    if old_scope.is_empty() && !new_scope.is_empty() {
        reasons.push(format!(
            "restricts `scope` from all files to [{}]",
            new_scope.values().copied().collect::<Vec<_>>().join(", ")
        ));
    } else if !new_scope.is_empty() {
        for (norm, raw) in &old_scope {
            if !new_scope.contains_key(norm) {
                reasons.push(format!("removes `scope` pattern `{raw}`"));
            }
        }
    }
    check_slice_removals(
        &old.forbid_imports,
        &new.forbid_imports,
        "removes `forbid-imports` target",
        &mut reasons,
    );
    check_slice_removals(
        &old.forbid_calls,
        &new.forbid_calls,
        "removes `forbid-calls` target",
        &mut reasons,
    );
    for old_pat in &old.forbid_ast_patterns {
        let old_kind = capability_pattern_kind(old_pat);
        let matching_new = new
            .forbid_ast_patterns
            .iter()
            .filter(|candidate| capability_pattern_kind(candidate) == old_kind)
            .collect::<Vec<_>>();
        if matching_new.is_empty() {
            reasons.push(format!("removes `forbid-ast-patterns` entry `{old_kind}`"));
            continue;
        }
        let preserved = matching_new
            .iter()
            .any(|candidate| capability_pattern_at_least_as_strict(old_pat, candidate));
        if !preserved {
            reasons.push(format!("weakens `forbid-ast-patterns` entry `{old_kind}`"));
        }
    }
    reasons
}

fn capability_pattern_kind(pattern: &CapabilityAstPatternConfig) -> &'static str {
    match pattern {
        CapabilityAstPatternConfig::DelimiterScannerLoop { .. } => "delimiter-scanner-loop",
        CapabilityAstPatternConfig::LinePrefixParser { .. } => "line-prefix-parser",
        CapabilityAstPatternConfig::UntypedKeyAccess { .. } => "untyped-key-access",
    }
}

fn capability_pattern_at_least_as_strict(
    old: &CapabilityAstPatternConfig,
    new: &CapabilityAstPatternConfig,
) -> bool {
    let (old_items, old_min, new_items, new_min) = match (old, new) {
        (
            CapabilityAstPatternConfig::DelimiterScannerLoop {
                literals: old_items,
                min_literals: old_min,
            },
            CapabilityAstPatternConfig::DelimiterScannerLoop {
                literals: new_items,
                min_literals: new_min,
            },
        )
        | (
            CapabilityAstPatternConfig::LinePrefixParser {
                prefixes: old_items,
                min_prefixes: old_min,
            },
            CapabilityAstPatternConfig::LinePrefixParser {
                prefixes: new_items,
                min_prefixes: new_min,
            },
        )
        | (
            CapabilityAstPatternConfig::UntypedKeyAccess {
                keys: old_items,
                min_keys: old_min,
            },
            CapabilityAstPatternConfig::UntypedKeyAccess {
                keys: new_items,
                min_keys: new_min,
            },
        ) => (old_items, *old_min, new_items, *new_min),
        _ => return false,
    };
    let old_set: BTreeSet<&str> = old_items.iter().map(String::as_str).collect();
    let new_set: BTreeSet<&str> = new_items.iter().map(String::as_str).collect();
    old_set.is_subset(&new_set) && new_min <= old_min
}

fn push_set_difference(
    source: &[String],
    exclude: &[String],
    desc: &str,
    reasons: &mut Vec<String>,
) {
    let source_set: BTreeSet<&str> = source.iter().map(String::as_str).collect();
    let exclude_set: BTreeSet<&str> = exclude.iter().map(String::as_str).collect();
    for item in source_set.difference(&exclude_set) {
        reasons.push(format!("{desc} `{item}`"));
    }
}

fn normalized_path_map(patterns: &[String]) -> BTreeMap<String, &str> {
    let mut out = BTreeMap::new();
    for item in patterns {
        out.entry(normalize_config_path_pattern(item))
            .or_insert(item.as_str());
    }
    out
}

fn push_normalized_path_difference(
    source: &[String],
    exclude: &[String],
    desc: &str,
    reasons: &mut Vec<String>,
) {
    let source_map = normalized_path_map(source);
    let exclude_set: BTreeSet<String> = exclude
        .iter()
        .map(|item| normalize_config_path_pattern(item))
        .collect();
    for (norm, raw) in source_map {
        if !exclude_set.contains(&norm) {
            reasons.push(format!("{desc} `{raw}`"));
        }
    }
}

fn check_path_slice_additions(
    old: &[String],
    new: &[String],
    desc: &str,
    reasons: &mut Vec<String>,
) {
    push_normalized_path_difference(new, old, desc, reasons);
}

fn check_slice_removals(old: &[String], new: &[String], desc: &str, reasons: &mut Vec<String>) {
    push_set_difference(old, new, desc, reasons);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{build_config_file, parse_raw_toml};

    fn diff_toml(old: &str, new: &str) -> Vec<ConfigRelaxation> {
        let old_val: toml::Value = toml::from_str(old).unwrap();
        let new_val: toml::Value = toml::from_str(new).unwrap();
        let old_raw = parse_raw_toml(&old_val).unwrap();
        let new_raw = parse_raw_toml(&new_val).unwrap();
        let old_engine =
            build_config_file(old_raw.codebase, old_raw.architecture, old_raw.suppressions)
                .unwrap();
        let new_engine =
            build_config_file(new_raw.codebase, new_raw.architecture, new_raw.suppressions)
                .unwrap();
        let mut out = Vec::new();
        diff_engine_and_scope_relaxations(
            &old_engine,
            &new_engine,
            &old_raw.scope,
            &new_raw.scope,
            &mut out,
        );
        out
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
