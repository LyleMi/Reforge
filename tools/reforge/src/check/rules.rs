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
