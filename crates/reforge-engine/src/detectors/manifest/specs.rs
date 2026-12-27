use reforge_schema::{ANALYSIS_CODEBASE, ANALYSIS_DATAFLOW};

use super::RuleSpecSeed;
use crate::lang::{JAVASCRIPT_LANGUAGE, PYTHON_LANGUAGE, TYPESCRIPT_LANGUAGE};
use crate::model::{
    IssueFamily as F, MetricId as M, ObservationSource as O, Rule as K, RuleMaturity,
    SubjectKind as S,
};

const ALL_PARSED: &[&str] = &[
    "rust",
    JAVASCRIPT_LANGUAGE,
    TYPESCRIPT_LANGUAGE,
    "tsx",
    PYTHON_LANGUAGE,
    "go",
    "java",
    "csharp",
    "kotlin",
    "php",
    "ruby",
    "bash",
    "powershell",
];
const TYPED_PARSED: &[&str] = &[
    "rust",
    JAVASCRIPT_LANGUAGE,
    TYPESCRIPT_LANGUAGE,
    "tsx",
    PYTHON_LANGUAGE,
    "go",
    "java",
    "csharp",
    "kotlin",
    "php",
    "ruby",
];
const IMPORT_PARSED: &[&str] = &[
    "rust",
    JAVASCRIPT_LANGUAGE,
    TYPESCRIPT_LANGUAGE,
    "tsx",
    PYTHON_LANGUAGE,
    "go",
    "java",
    "csharp",
    "kotlin",
    "php",
    "ruby",
];
const ERROR_PATTERNS: &[&str] = &[
    "rust",
    "go",
    PYTHON_LANGUAGE,
    JAVASCRIPT_LANGUAGE,
    TYPESCRIPT_LANGUAGE,
    "tsx",
];
const UNUSED: &[&str] = &[
    "rust",
    JAVASCRIPT_LANGUAGE,
    TYPESCRIPT_LANGUAGE,
    "tsx",
    PYTHON_LANGUAGE,
    "go",
    "csharp",
];
const GRAPH: &[&str] = &[
    "rust",
    JAVASCRIPT_LANGUAGE,
    TYPESCRIPT_LANGUAGE,
    "tsx",
    PYTHON_LANGUAGE,
    "ruby",
    "c",
    "cpp",
    "csharp",
];
const FLOW: &[&str] = &[
    "rust",
    JAVASCRIPT_LANGUAGE,
    TYPESCRIPT_LANGUAGE,
    "tsx",
    PYTHON_LANGUAGE,
];
const COHESION_MODULES: &[&str] = &[
    PYTHON_LANGUAGE,
    JAVASCRIPT_LANGUAGE,
    TYPESCRIPT_LANGUAGE,
    "tsx",
];
const BOUNDARY_LANGS: &[&str] = &[
    "rust",
    "go",
    PYTHON_LANGUAGE,
    JAVASCRIPT_LANGUAGE,
    TYPESCRIPT_LANGUAGE,
    "tsx",
];
const DEVIANT_GUARD_LANGS: &[&str] = &[
    PYTHON_LANGUAGE,
    JAVASCRIPT_LANGUAGE,
    TYPESCRIPT_LANGUAGE,
    "tsx",
];
const ANTI_GAMING_LANGS: &[&str] = &[
    "rust",
    JAVASCRIPT_LANGUAGE,
    TYPESCRIPT_LANGUAGE,
    "tsx",
    PYTHON_LANGUAGE,
    "go",
    "java",
    "csharp",
    "kotlin",
    "php",
];
const PATHS: &[&str] = &["language_neutral_paths"];

const fn seed(
    kind: K,
    analysis: &'static str,
    issue: (F, S),
    detector: (&'static [&'static str], &'static [M]),
) -> RuleSpecSeed {
    RuleSpecSeed {
        kind,
        analysis,
        family: issue.0,
        subject: issue.1,
        observation_source: seed_observation_source(kind, issue.1),
        languages: detector.0,
        measurements: detector.1,
        maturity: seed_maturity(kind),
        description: rule_description(kind),
    }
}

const fn seed_maturity(kind: K) -> RuleMaturity {
    match kind {
        K::LargeFile
        | K::LargeDirectory
        | K::LongFunction
        | K::ComplexFunction
        | K::DeepNesting
        | K::ManyParameters
        | K::LargeType
        | K::LargePublicSurface
        | K::ImportHeavyFile
        | K::DuplicateFile
        | K::DependencyCycle
        | K::RedefinedName
        | K::AntiGaming
        | K::ArchitectureContract => RuleMaturity::Stable,
        _ => RuleMaturity::Preview,
    }
}

const fn seed_observation_source(kind: K, subject: S) -> O {
    match kind {
        K::SimilarFunctions => O::FunctionPairs,
        K::DataClump | K::ParallelImplementation | K::ShadowedAbstraction => O::Functions,
        K::DuplicateTypeShape | K::LargeType => O::Types,
        K::DependencyCycle | K::DependencyHub => O::DependencyNodes,
        K::AdapterFlowBypass | K::ExcessiveRelay | K::FlowFanOut => O::DataflowSources,
        K::IgnoredBoundaryInput
        | K::DeviantEntryGuard
        | K::AntiGaming
        | K::ArchitectureContract => O::Files,
        _ => match subject {
            S::Repository => O::Repositories,
            S::Directory => O::Directories,
            S::File => O::Files,
            S::Symbol => O::Functions,
            S::Group => O::Files,
        },
    }
}

mod descriptions {
    pub(super) const LARGE_FILE: &str =
        "Reports source files whose line count exceeds the configured limit.";
    pub(super) const LARGE_DIRECTORY: &str =
        "Reports directories whose direct source-file count exceeds the configured limit.";
    pub(super) const COMMENT_HYGIENE: &str = "Suggests review of empty, repeated, template or possibly commented-out code in ordinary comments; never authorizes deletion.";
    pub(super) const DEBT_MARKER: &str =
        "Reports TODO and FIXME comments that declare unresolved work.";
    pub(super) const SIMILAR_FUNCTIONS: &str =
        "Groups functions with sufficiently similar normalized implementation bodies.";
    pub(super) const LONG_FUNCTION: &str =
        "Reports functions whose line span exceeds the configured limit.";
    pub(super) const COMPLEX_FUNCTION: &str =
        "Reports functions whose estimated cyclomatic complexity exceeds the configured limit.";
    pub(super) const DEEP_NESTING: &str =
        "Reports functions whose nested control-flow depth exceeds the configured limit.";
    pub(super) const MANY_PARAMETERS: &str =
        "Reports functions whose parameter count exceeds the configured limit.";
    pub(super) const LARGE_TYPE: &str =
        "Reports types whose line span or member count exceeds configured limits.";
    pub(super) const LARGE_PUBLIC_SURFACE: &str =
        "Reports files that expose more public items than the configured limit.";
    pub(super) const IMPORT_HEAVY_FILE: &str =
        "Reports files whose import count exceeds the configured limit.";
    pub(super) const FUNCTION_PROLIFERATION: &str =
        "Reports files combining high function count, density, and small-function ratio.";
    pub(super) const LOW_MODULE_COHESION: &str = "Reports JavaScript-family and Python modules containing multiple call-connected responsibility clusters.";
    pub(super) const DUPLICATE_FILE: &str =
        "Groups files with identical decoded source and records every copy location.";
    pub(super) const REDEFINED_NAME: &str =
        "Reports repeated undecorated Python definitions in the same direct lexical scope.";
    pub(super) const UNUSED_FUNCTION: &str =
        "Reports private functions with no project-wide reference outside their own body.";
    pub(super) const REPEATED_LITERAL: &str =
        "Groups repeated string or numeric literals that may need one owner.";
    pub(super) const REPEATED_ERROR_PATTERN: &str =
        "Groups repeated catch, except, or error-handling implementations.";
    pub(super) const TEST_DUPLICATION: &str =
        "Groups repeated setup, fixture, mock, fake, or before-hook patterns.";
    pub(super) const HAPPY_PATH_ONLY_TESTS: &str =
        "Reports test groups with assertion evidence but no failure or boundary cases.";
    pub(super) const FILE_NAMING_DRIFT: &str =
        "Reports directories that mix incompatible source-file naming conventions.";
    pub(super) const DIRECTORY_DRIFT: &str =
        "Reports directories whose files suggest too many unrelated concepts.";
    pub(super) const DATA_CLUMP: &str =
        "Groups parameter combinations repeated across multiple functions.";
    pub(super) const PARALLEL_IMPLEMENTATION: &str =
        "Groups similarly named capabilities implemented independently across files.";
    pub(super) const SHADOWED_ABSTRACTION: &str =
        "Groups local helpers that duplicate an existing shared abstraction.";
    pub(super) const DUPLICATE_TYPE_SHAPE: &str =
        "Groups type declarations with substantially overlapping field shapes.";
    pub(super) const CONFIG_KEY_DRIFT: &str =
        "Groups repeated configuration, route, environment, endpoint, or token keys.";
    pub(super) const FIXTURE_FACTORY_DRIFT: &str =
        "Groups repeated fixture, factory, mock, fake, or sample concepts in tests.";
    pub(super) const GENERIC_BUCKET_DRIFT: &str =
        "Reports generic shared or utility directories that accumulate unrelated concepts.";
    pub(super) const ADAPTER_BOUNDARY_BYPASS: &str =
        "Reports heuristic direct access around a named adapter or boundary module.";
    pub(super) const ADAPTER_FLOW_BYPASS: &str =
        "Reports exact policy-protected value paths that bypass their declared adapter.";
    pub(super) const EXCESSIVE_RELAY: &str =
        "Reports exact value paths dominated by cross-function and cross-module forwarding.";
    pub(super) const FLOW_FAN_OUT: &str =
        "Reports source values that reach many distinct sinks across multiple modules.";
    pub(super) const STALE_COMPATIBILITY_PATH: &str =
        "Reports compatibility paths that lack an explicit owner or retirement plan.";
    pub(super) const DEPENDENCY_CYCLE: &str =
        "Reports cycles in the resolved project-local source dependency graph.";
    pub(super) const DEPENDENCY_HUB: &str =
        "Reports source files with unusually broad or deep resolved dependencies.";
    pub(super) const VOCABULARY_DRIFT: &str = "Groups modules declaring overlapping string-literal vocabularies without a shared source of truth.";
    pub(super) const SPLIT_RESOURCE_OWNERSHIP: &str = "Groups modules that write or parse the same SQL table or state file directly from separate areas.";
    pub(super) const IGNORED_BOUNDARY_INPUT: &str = "Reports declared CLI flags or route request fields that handlers or source code never consume.";
    pub(super) const DEVIANT_ENTRY_GUARD: &str = "Reports boundary routes or SQL queries that deviate from majority guard, write-effect, or tenant-scope conventions.";
    pub(super) const ANTI_GAMING: &str = "Reports superficial coding habits such as statement-packed line-golfing, unreasoned waivers, silent error swallows, and single-caller forwarding wrappers.";
    pub(super) const ARCHITECTURE_CONTRACT: &str = "Reports violations of declared layer dependency, resource ownership, or entry effect contracts in reforge.toml.";
}

const fn rule_description(kind: K) -> &'static str {
    use descriptions as d;
    match kind {
        K::LargeFile => d::LARGE_FILE,
        K::LargeDirectory => d::LARGE_DIRECTORY,
        K::CommentHygiene => d::COMMENT_HYGIENE,
        K::DebtMarker => d::DEBT_MARKER,
        K::SimilarFunctions => d::SIMILAR_FUNCTIONS,
        K::LongFunction => d::LONG_FUNCTION,
        K::ComplexFunction => d::COMPLEX_FUNCTION,
        K::DeepNesting => d::DEEP_NESTING,
        K::ManyParameters => d::MANY_PARAMETERS,
        K::LargeType => d::LARGE_TYPE,
        K::LargePublicSurface => d::LARGE_PUBLIC_SURFACE,
        K::ImportHeavyFile => d::IMPORT_HEAVY_FILE,
        K::FunctionProliferation => d::FUNCTION_PROLIFERATION,
        K::LowModuleCohesion => d::LOW_MODULE_COHESION,
        K::DuplicateFile => d::DUPLICATE_FILE,
        K::RedefinedName => d::REDEFINED_NAME,
        K::UnusedFunction => d::UNUSED_FUNCTION,
        K::RepeatedLiteral => d::REPEATED_LITERAL,
        K::RepeatedErrorPattern => d::REPEATED_ERROR_PATTERN,
        K::TestDuplication => d::TEST_DUPLICATION,
        K::HappyPathOnlyTests => d::HAPPY_PATH_ONLY_TESTS,
        K::FileNamingDrift => d::FILE_NAMING_DRIFT,
        K::DirectoryDrift => d::DIRECTORY_DRIFT,
        K::DataClump => d::DATA_CLUMP,
        K::ParallelImplementation => d::PARALLEL_IMPLEMENTATION,
        K::ShadowedAbstraction => d::SHADOWED_ABSTRACTION,
        K::DuplicateTypeShape => d::DUPLICATE_TYPE_SHAPE,
        K::ConfigKeyDrift => d::CONFIG_KEY_DRIFT,
        K::FixtureFactoryDrift => d::FIXTURE_FACTORY_DRIFT,
        K::GenericBucketDrift => d::GENERIC_BUCKET_DRIFT,
        K::AdapterBoundaryBypass => d::ADAPTER_BOUNDARY_BYPASS,
        K::AdapterFlowBypass => d::ADAPTER_FLOW_BYPASS,
        K::ExcessiveRelay => d::EXCESSIVE_RELAY,
        K::FlowFanOut => d::FLOW_FAN_OUT,
        K::StaleCompatibilityPath => d::STALE_COMPATIBILITY_PATH,
        K::DependencyCycle => d::DEPENDENCY_CYCLE,
        K::DependencyHub => d::DEPENDENCY_HUB,
        K::VocabularyDrift => d::VOCABULARY_DRIFT,
        K::SplitResourceOwnership => d::SPLIT_RESOURCE_OWNERSHIP,
        K::IgnoredBoundaryInput => d::IGNORED_BOUNDARY_INPUT,
        K::DeviantEntryGuard => d::DEVIANT_ENTRY_GUARD,
        K::AntiGaming => d::ANTI_GAMING,
        K::ArchitectureContract => d::ARCHITECTURE_CONTRACT,
    }
}

pub(super) const RULE_SPEC_SEEDS: &[RuleSpecSeed] = &[
    seed(K::LargeFile, ANALYSIS_CODEBASE, (F::ResponsibilityDecomposition, S::File), (PATHS, &[M::FileLoc])),
    seed(K::LargeDirectory, ANALYSIS_CODEBASE, (F::DirectoryOrganization, S::Directory), (PATHS, &[M::DirectorySourceFiles])),
    seed(K::CommentHygiene, ANALYSIS_CODEBASE, (F::DocumentationIntegrity, S::File), (ALL_PARSED, &[])),
    seed(K::DebtMarker, ANALYSIS_CODEBASE, (F::DeclaredDebt, S::File), (PATHS, &[])),
    seed(K::SimilarFunctions, ANALYSIS_CODEBASE, (F::ImplementationDuplication, S::Group), (ALL_PARSED, &[M::GroupSize])),
    seed(K::LongFunction, ANALYSIS_CODEBASE, (F::FunctionReadability, S::Symbol), (ALL_PARSED, &[M::FunctionLoc])),
    seed(K::ComplexFunction, ANALYSIS_CODEBASE, (F::FunctionReadability, S::Symbol), (ALL_PARSED, &[M::FunctionComplexity])),
    seed(K::DeepNesting, ANALYSIS_CODEBASE, (F::FunctionReadability, S::Symbol), (ALL_PARSED, &[M::FunctionNestingDepth])),
    seed(K::ManyParameters, ANALYSIS_CODEBASE, (F::FunctionReadability, S::Symbol), (ALL_PARSED, &[M::FunctionParameterCount])),
    seed(K::LargeType, ANALYSIS_CODEBASE, (F::ResponsibilityDecomposition, S::Symbol), (TYPED_PARSED, &[M::TypeLoc, M::TypeMemberCount])),
    seed(K::LargePublicSurface, ANALYSIS_CODEBASE, (F::ModuleSurface, S::File), (TYPED_PARSED, &[M::FilePublicItems])),
    seed(K::ImportHeavyFile, ANALYSIS_CODEBASE, (F::ModuleSurface, S::File), (IMPORT_PARSED, &[M::FileImports])),
    seed(K::FunctionProliferation, ANALYSIS_CODEBASE, (F::ResponsibilityDecomposition, S::File), (ALL_PARSED, &[M::FileFunctionCount, M::FileFunctionsPerHundredLines, M::FileSmallFunctionRatio])),
    seed(K::LowModuleCohesion, ANALYSIS_CODEBASE, (F::ResponsibilityDecomposition, S::File), (COHESION_MODULES, &[M::FileModuleFunctionCount, M::FileResponsibilityClusterCount, M::FileClusteredFunctionPercent])),
    seed(K::DuplicateFile, ANALYSIS_CODEBASE, (F::ImplementationDuplication, S::Group), (PATHS, &[M::GroupSize, M::FileLoc])),
    seed(K::RedefinedName, ANALYSIS_CODEBASE, (F::ImplementationDuplication, S::Group), (&[PYTHON_LANGUAGE], &[M::GroupSize])),
    seed(K::UnusedFunction, ANALYSIS_CODEBASE, (F::DeadCode, S::Symbol), (UNUSED, &[M::FunctionReferences])),
    seed(K::RepeatedLiteral, ANALYSIS_CODEBASE, (F::LiteralOwnership, S::Group), (ALL_PARSED, &[M::GroupSize])),
    seed(K::RepeatedErrorPattern, ANALYSIS_CODEBASE, (F::ErrorHandlingDuplication, S::Group), (ERROR_PATTERNS, &[M::GroupSize])),
    seed(K::TestDuplication, ANALYSIS_CODEBASE, (F::TestSupport, S::Group), (ALL_PARSED, &[M::GroupSize])),
    seed(K::HappyPathOnlyTests, ANALYSIS_CODEBASE, (F::TestCoverage, S::Group), (TYPED_PARSED, &[M::GroupSize])),
    seed(K::FileNamingDrift, ANALYSIS_CODEBASE, (F::Naming, S::Directory), (PATHS, &[M::GroupSize])),
    seed(K::DirectoryDrift, ANALYSIS_CODEBASE, (F::DirectoryOrganization, S::Directory), (ALL_PARSED, &[M::GroupSize])),
    seed(K::DataClump, ANALYSIS_CODEBASE, (F::DataShapeDuplication, S::Group), (ALL_PARSED, &[M::GroupSize])),
    seed(K::ParallelImplementation, ANALYSIS_CODEBASE, (F::ImplementationDuplication, S::Group), (ALL_PARSED, &[M::GroupSize])),
    seed(K::ShadowedAbstraction, ANALYSIS_CODEBASE, (F::ImplementationDuplication, S::Group), (ALL_PARSED, &[M::GroupSize])),
    seed(K::DuplicateTypeShape, ANALYSIS_CODEBASE, (F::DataShapeDuplication, S::Group), (ALL_PARSED, &[M::GroupSize])),
    seed(K::ConfigKeyDrift, ANALYSIS_CODEBASE, (F::LiteralOwnership, S::Group), (ALL_PARSED, &[M::GroupSize])),
    seed(K::FixtureFactoryDrift, ANALYSIS_CODEBASE, (F::TestSupport, S::Group), (ALL_PARSED, &[M::GroupSize])),
    seed(K::GenericBucketDrift, ANALYSIS_CODEBASE, (F::DirectoryOrganization, S::Directory), (ALL_PARSED, &[M::GroupSize])),
    seed(K::AdapterBoundaryBypass, ANALYSIS_CODEBASE, (F::BoundaryIntegrity, S::Group), (ALL_PARSED, &[M::GroupSize])),
    seed(K::AdapterFlowBypass, ANALYSIS_DATAFLOW, (F::BoundaryIntegrity, S::Symbol), (FLOW, &[M::FlowModuleHops, M::FlowCallEdges, M::FlowPathSteps, M::FlowUnresolvedEdges, M::FlowPolicyConformingPaths, M::FlowPolicyBypassPaths])),
    seed(K::ExcessiveRelay, ANALYSIS_DATAFLOW, (F::DataflowOwnership, S::Symbol), (FLOW, &[M::FlowPathSteps, M::FlowFunctionHops, M::FlowModuleHops, M::FlowRelayRatioPercent])),
    seed(K::FlowFanOut, ANALYSIS_DATAFLOW, (F::DataflowOwnership, S::Symbol), (FLOW, &[M::FlowSinkCount, M::FlowBranchCount, M::FlowModuleCount, M::FlowMaxPathSteps])),
    seed(K::StaleCompatibilityPath, ANALYSIS_CODEBASE, (F::CompatibilityRetirement, S::Group), (ALL_PARSED, &[M::GroupSize])),
    seed(K::DependencyCycle, ANALYSIS_CODEBASE, (F::DependencyTopology, S::Group), (GRAPH, &[M::DependencyCycleFiles, M::DependencyCycleEdges, M::DependencyCycleDensityPercent])),
    seed(K::DependencyHub, ANALYSIS_CODEBASE, (F::DependencyTopology, S::File), (GRAPH, &[M::DependencyDepth, M::DependencyInstabilityPercent, M::DependencyFanOut, M::DependencyFanIn, M::DependencyTransitiveFanOut, M::DependencyTransitiveFanIn])),
    seed(K::VocabularyDrift, ANALYSIS_CODEBASE, (F::LiteralOwnership, S::Group), (TYPED_PARSED, &[M::GroupSize])),
    seed(K::SplitResourceOwnership, ANALYSIS_CODEBASE, (F::BoundaryIntegrity, S::Group), (TYPED_PARSED, &[M::GroupSize])),
    seed(K::IgnoredBoundaryInput, ANALYSIS_CODEBASE, (F::DeadCode, S::Symbol), (BOUNDARY_LANGS, &[])),
    seed(K::DeviantEntryGuard, ANALYSIS_CODEBASE, (F::BoundaryIntegrity, S::Symbol), (DEVIANT_GUARD_LANGS, &[])),
    seed(K::AntiGaming, ANALYSIS_CODEBASE, (F::FunctionReadability, S::Symbol), (ANTI_GAMING_LANGS, &[])),
    seed(K::ArchitectureContract, ANALYSIS_CODEBASE, (F::BoundaryIntegrity, S::Symbol), (ALL_PARSED, &[])),
];
