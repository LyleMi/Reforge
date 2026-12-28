use crate::model::Rule as K;

const LARGE_FILE: &str = "Reports source files whose line count exceeds the configured limit.";
const LARGE_DIRECTORY: &str =
    "Reports directories whose direct source-file count exceeds the configured limit.";
const COMMENT_HYGIENE: &str = "Suggests review of empty, repeated, template or possibly commented-out code in ordinary comments; never authorizes deletion.";
const DEBT_MARKER: &str = "Reports TODO and FIXME comments that declare unresolved work.";
const SIMILAR_FUNCTIONS: &str =
    "Groups functions with sufficiently similar normalized implementation bodies.";
const LONG_FUNCTION: &str = "Reports functions whose line span exceeds the configured limit.";
const COMPLEX_FUNCTION: &str =
    "Reports functions whose estimated cyclomatic complexity exceeds the configured limit.";
const DEEP_NESTING: &str =
    "Reports functions whose nested control-flow depth exceeds the configured limit.";
const MANY_PARAMETERS: &str =
    "Reports functions whose parameter count exceeds the configured limit.";
const LARGE_TYPE: &str = "Reports types whose line span or member count exceeds configured limits.";
const LARGE_PUBLIC_SURFACE: &str =
    "Reports files that expose more public items than the configured limit.";
const IMPORT_HEAVY_FILE: &str = "Reports files whose import count exceeds the configured limit.";
const FUNCTION_PROLIFERATION: &str =
    "Reports files combining high function count, density, and small-function ratio.";
const LOW_MODULE_COHESION: &str = "Reports JavaScript-family and Python modules containing multiple call-connected responsibility clusters.";
const DUPLICATE_FILE: &str =
    "Groups files with identical decoded source and records every copy location.";
const REDEFINED_NAME: &str =
    "Reports repeated undecorated Python definitions in the same direct lexical scope.";
const UNUSED_FUNCTION: &str =
    "Reports private functions with no project-wide reference outside their own body.";
const REPEATED_LITERAL: &str =
    "Groups repeated string or numeric literals that may need one owner.";
const REPEATED_ERROR_PATTERN: &str =
    "Groups repeated catch, except, or error-handling implementations.";
const TEST_DUPLICATION: &str =
    "Groups repeated setup, fixture, mock, fake, or before-hook patterns.";
const HAPPY_PATH_ONLY_TESTS: &str =
    "Reports test groups with assertion evidence but no failure or boundary cases.";
const FILE_NAMING_DRIFT: &str =
    "Reports directories that mix incompatible source-file naming conventions.";
const DIRECTORY_DRIFT: &str =
    "Reports directories whose files suggest too many unrelated concepts.";
const DATA_CLUMP: &str = "Groups parameter combinations repeated across multiple functions.";
const PARALLEL_IMPLEMENTATION: &str =
    "Groups similarly named capabilities implemented independently across files.";
const SHADOWED_ABSTRACTION: &str =
    "Groups local helpers that duplicate an existing shared abstraction.";
const DUPLICATE_TYPE_SHAPE: &str =
    "Groups type declarations with substantially overlapping field shapes.";
const CONFIG_KEY_DRIFT: &str =
    "Groups repeated configuration, route, environment, endpoint, or token keys.";
const FIXTURE_FACTORY_DRIFT: &str =
    "Groups repeated fixture, factory, mock, fake, or sample concepts in tests.";
const GENERIC_BUCKET_DRIFT: &str =
    "Reports generic shared or utility directories that accumulate unrelated concepts.";
const ADAPTER_BOUNDARY_BYPASS: &str =
    "Reports heuristic direct access around a named adapter or boundary module.";
const ADAPTER_FLOW_BYPASS: &str =
    "Reports exact policy-protected value paths that bypass their declared adapter.";
const EXCESSIVE_RELAY: &str =
    "Reports exact value paths dominated by cross-function and cross-module forwarding.";
const FLOW_FAN_OUT: &str =
    "Reports source values that reach many distinct sinks across multiple modules.";
const STALE_COMPATIBILITY_PATH: &str =
    "Reports compatibility paths that lack an explicit owner or retirement plan.";
const DEPENDENCY_CYCLE: &str =
    "Reports cycles in the resolved project-local source dependency graph.";
const DEPENDENCY_HUB: &str =
    "Reports source files with unusually broad or deep resolved dependencies.";
const VOCABULARY_DRIFT: &str = "Groups modules declaring overlapping string-literal vocabularies without a shared source of truth.";
const SPLIT_RESOURCE_OWNERSHIP: &str = "Groups modules that write or parse the same SQL table or state file directly from separate areas.";
const IGNORED_BOUNDARY_INPUT: &str = "Reports declared CLI flags or route request fields that handlers or source code never consume.";
const DEVIANT_ENTRY_GUARD: &str = "Reports boundary routes or SQL queries that deviate from majority guard, write-effect, or tenant-scope conventions.";
const ANTI_GAMING: &str = "Reports superficial coding habits such as statement-packed line-golfing, unreasoned waivers, silent error swallows, and single-caller forwarding wrappers.";
const ARCHITECTURE_CONTRACT: &str = "Reports violations of declared layer dependency, resource ownership, or entry effect contracts in reforge.toml.";

pub(super) const fn rule_description(kind: K) -> &'static str {
    match kind {
        K::LargeFile => LARGE_FILE,
        K::LargeDirectory => LARGE_DIRECTORY,
        K::CommentHygiene => COMMENT_HYGIENE,
        K::DebtMarker => DEBT_MARKER,
        K::SimilarFunctions => SIMILAR_FUNCTIONS,
        K::LongFunction => LONG_FUNCTION,
        K::ComplexFunction => COMPLEX_FUNCTION,
        K::DeepNesting => DEEP_NESTING,
        K::ManyParameters => MANY_PARAMETERS,
        K::LargeType => LARGE_TYPE,
        K::LargePublicSurface => LARGE_PUBLIC_SURFACE,
        K::ImportHeavyFile => IMPORT_HEAVY_FILE,
        K::FunctionProliferation => FUNCTION_PROLIFERATION,
        K::LowModuleCohesion => LOW_MODULE_COHESION,
        K::DuplicateFile => DUPLICATE_FILE,
        K::RedefinedName => REDEFINED_NAME,
        K::UnusedFunction => UNUSED_FUNCTION,
        K::RepeatedLiteral => REPEATED_LITERAL,
        K::RepeatedErrorPattern => REPEATED_ERROR_PATTERN,
        K::TestDuplication => TEST_DUPLICATION,
        K::HappyPathOnlyTests => HAPPY_PATH_ONLY_TESTS,
        K::FileNamingDrift => FILE_NAMING_DRIFT,
        K::DirectoryDrift => DIRECTORY_DRIFT,
        K::DataClump => DATA_CLUMP,
        K::ParallelImplementation => PARALLEL_IMPLEMENTATION,
        K::ShadowedAbstraction => SHADOWED_ABSTRACTION,
        K::DuplicateTypeShape => DUPLICATE_TYPE_SHAPE,
        K::ConfigKeyDrift => CONFIG_KEY_DRIFT,
        K::FixtureFactoryDrift => FIXTURE_FACTORY_DRIFT,
        K::GenericBucketDrift => GENERIC_BUCKET_DRIFT,
        K::AdapterBoundaryBypass => ADAPTER_BOUNDARY_BYPASS,
        K::AdapterFlowBypass => ADAPTER_FLOW_BYPASS,
        K::ExcessiveRelay => EXCESSIVE_RELAY,
        K::FlowFanOut => FLOW_FAN_OUT,
        K::StaleCompatibilityPath => STALE_COMPATIBILITY_PATH,
        K::DependencyCycle => DEPENDENCY_CYCLE,
        K::DependencyHub => DEPENDENCY_HUB,
        K::VocabularyDrift => VOCABULARY_DRIFT,
        K::SplitResourceOwnership => SPLIT_RESOURCE_OWNERSHIP,
        K::IgnoredBoundaryInput => IGNORED_BOUNDARY_INPUT,
        K::DeviantEntryGuard => DEVIANT_ENTRY_GUARD,
        K::AntiGaming => ANTI_GAMING,
        K::ArchitectureContract => ARCHITECTURE_CONTRACT,
    }
}
