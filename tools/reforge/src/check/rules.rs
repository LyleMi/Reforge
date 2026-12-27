pub(super) const SURFACE_RATCHET_RULE: &str = "reforge.architecture.surface_ratchet";
pub(super) const CONFIG_TAMPERING_RULE: &str = "reforge.anti_gaming.config_tampering";
pub(super) const TEST_WEAKENING_RULE: &str = "reforge.anti_gaming.test_weakening";
pub(super) const COVERAGE_REGRESSION_RULE: &str = "reforge.anti_gaming.coverage_regression";

pub(super) const SHARED_REUSE_RULES: &[&str] = &[
    "reforge.codebase.shadowed_abstraction",
    "reforge.codebase.parallel_implementation",
    "reforge.codebase.similar_functions",
    "reforge.codebase.duplicate_type_shape",
    "reforge.codebase.duplicate_file",
    "reforge.codebase.config_key_drift",
    "reforge.codebase.fixture_factory_drift",
    "reforge.codebase.adapter_boundary_bypass",
    "reforge.codebase.vocabulary_drift",
    "reforge.codebase.split_resource_ownership",
    "reforge.dataflow.adapter_flow_bypass",
];

pub(super) const FILE_GROWTH_RULES: &[&str] = &[
    "reforge.codebase.large_file",
    "reforge.codebase.large_public_surface",
    "reforge.codebase.import_heavy_file",
    "reforge.codebase.function_proliferation",
    "reforge.codebase.low_module_cohesion",
];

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
        family: "reforge.check.anti_gaming",
        source: "git_diff",
        unit: "config_diff",
        description: "Detects weakening edits, contract gutting, or deletion of reforge.toml in diff-scoped checks.",
        guidance: "Fix structural issues in source code instead of weakening or deleting reforge.toml, or pass --allow-config-changes after human review.",
    },
    LocalRuleSpec {
        rule: COVERAGE_REGRESSION_RULE,
        family: "reforge.check.anti_gaming",
        source: "baseline_diff",
        unit: "coverage_receipt",
        description: "Detects suppression count growth and unresolved limitation regressions relative to a baseline report.",
        guidance: "Resolve findings genuinely instead of increasing suppressions or hiding flows behind unresolved dynamic boundaries.",
    },
    LocalRuleSpec {
        rule: TEST_WEAKENING_RULE,
        family: "reforge.check.anti_gaming",
        source: "git_diff",
        unit: "test_hunk",
        description: "Detects deleted test files, added skip/ignore directives, tautological assertions, and net assertion deletion in test diffs (including inline Rust #[cfg(test)] modules).",
        guidance: "Preserve and strengthen behavioral assertions instead of deleting tests, skipping them, or substituting vacuous checks.",
    },
    LocalRuleSpec {
        rule: SURFACE_RATCHET_RULE,
        family: "reforge.check.boundary_integrity",
        source: "git_diff",
        unit: "added_line",
        description: "Enforces declared [architecture.ratchets] forbidding new CLI flags, environment variable reads, or compatibility/fallback branches in changed code.",
        guidance: "Reuse existing configuration and interfaces instead of expanding CLI flags, ad-hoc env switches, or fallback branches.",
    },
];

pub(crate) fn check_local_rule_entries() -> Vec<serde_json::Value> {
    LOCAL_RULE_SPECS.iter().map(local_rule_entry).collect()
}

fn local_rule_entry(spec: &LocalRuleSpec) -> serde_json::Value {
    serde_json::json!({
        "rule": spec.rule,
        "analysis": "check",
        "family": spec.family,
        "subjects": ["file"],
        "observation": {
            "source": spec.source,
            "unit": spec.unit,
        },
        "description": spec.description,
        "guidance": spec.guidance,
        "maturity": "stable",
        "semantic_version": "1.0.0",
        "validation_basis": "diff_guard_contract",
        "default_enabled": true,
        "enforceable": true,
        "languages": {
            "language_neutral_diff": {
                "maturity": "stable",
                "capabilities": ["diff_guard"],
            }
        },
        "measurements": [],
    })
}
