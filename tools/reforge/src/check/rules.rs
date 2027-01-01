use std::collections::BTreeMap;

use reforge_engine::api::{RuleLanguageCapability, RuleMaturity, RuleMetadata, RuleObservation};

pub(super) use reforge_engine::api::{
    ANTI_GAMING_RULE, ARCHITECTURE_CONTRACT_RULE, COMPLEX_FUNCTION_RULE, DEPENDENCY_CYCLE_RULE,
    EXTRA_CROSS_FILE_RULES, FILE_GROWTH_RULES, LONG_FUNCTION_RULE, SHARED_REUSE_RULES,
    SYMBOL_BODY_RULES,
};

pub(super) const SURFACE_RATCHET_RULE: &str = "reforge.architecture.surface_ratchet";
pub(super) const CONFIG_TAMPERING_RULE: &str = "reforge.anti_gaming.config_tampering";
pub(super) const TEST_WEAKENING_RULE: &str = "reforge.anti_gaming.test_weakening";
pub(super) const COVERAGE_REGRESSION_RULE: &str = "reforge.anti_gaming.coverage_regression";

pub(super) const ANTI_GAMING_FAMILY: &str = "reforge.check.anti_gaming";
pub(super) const BOUNDARY_INTEGRITY_FAMILY: &str = "reforge.check.boundary_integrity";

struct LocalRuleSpec {
    rule: &'static str,
    family: &'static str,
    source: &'static str,
    unit: &'static str,
    description: &'static str,
    guidance: &'static str,
}

const LOCAL_RULE_SPECS: &[LocalRuleSpec] = &[
    LocalRuleSpec {
        rule: CONFIG_TAMPERING_RULE,
        family: ANTI_GAMING_FAMILY,
        source: "git_diff",
        unit: "config_diff",
        description: "Detects weakening edits, contract gutting, or deletion of reforge.toml in diff-scoped checks.",
        guidance: "Fix structural issues in source code instead of weakening or deleting reforge.toml, or pass --allow-config-changes after human review.",
    },
    LocalRuleSpec {
        rule: COVERAGE_REGRESSION_RULE,
        family: ANTI_GAMING_FAMILY,
        source: "baseline_diff",
        unit: "coverage_receipt",
        description: "Detects suppression count growth and unresolved limitation regressions relative to a baseline report.",
        guidance: "Resolve findings genuinely instead of increasing suppressions or degrading static resolution behind unresolved imports.",
    },
    LocalRuleSpec {
        rule: TEST_WEAKENING_RULE,
        family: ANTI_GAMING_FAMILY,
        source: "git_diff",
        unit: "test_hunk",
        description: "Detects deleted test files, added skip/ignore directives, tautological assertions, and net assertion deletion in test diffs (including inline Rust #[cfg(test)] modules).",
        guidance: "Preserve and strengthen behavioral assertions instead of deleting tests, skipping them, or substituting vacuous checks.",
    },
    LocalRuleSpec {
        rule: SURFACE_RATCHET_RULE,
        family: BOUNDARY_INTEGRITY_FAMILY,
        source: "git_diff",
        unit: "added_line",
        description: "Enforces declared [architecture.ratchets] forbidding new CLI flags, environment variable reads, or compatibility/fallback branches in changed code.",
        guidance: "Reuse existing configuration and interfaces instead of expanding CLI flags, ad-hoc env switches, or fallback branches.",
    },
];

pub(super) fn is_check_local_rule(rule: &str) -> bool {
    LOCAL_RULE_SPECS.iter().any(|spec| spec.rule == rule)
}

pub(super) fn is_check_local_only_selector(rule: &str) -> bool {
    is_check_local_rule(rule) || rule == "reforge.check.*"
}

pub(super) fn local_rule_selected(
    selected_rules: &[String],
    local_rule: &str,
    alias_rule: &str,
) -> bool {
    selected_rules.is_empty()
        || selected_rules.iter().any(|rule| {
            rule == local_rule
                || rule == alias_rule
                || rule == "reforge.*"
                || rule == "reforge.check.*"
        })
}

pub(crate) fn check_local_rule_entries() -> Vec<RuleMetadata> {
    LOCAL_RULE_SPECS.iter().map(local_rule_entry).collect()
}

fn local_rule_entry(spec: &LocalRuleSpec) -> RuleMetadata {
    RuleMetadata {
        rule: spec.rule.to_owned(),
        analysis: "check".into(),
        family: spec.family.to_owned(),
        subjects: vec!["file".into()],
        observation: RuleObservation {
            source: spec.source.to_owned(),
            unit: spec.unit.to_owned(),
        },
        description: spec.description.to_owned(),
        guidance: spec.guidance.to_owned(),
        maturity: RuleMaturity::Stable,
        semantic_version: "1.0.0".into(),
        validation_basis: "diff_guard_contract".into(),
        default_enabled: true,
        enforceable: false,
        languages: BTreeMap::from([(
            "language_neutral_diff".into(),
            RuleLanguageCapability {
                maturity: RuleMaturity::Stable,
                capabilities: vec!["diff_guard".into()],
            },
        )]),
        measurements: Vec::new(),
    }
}
