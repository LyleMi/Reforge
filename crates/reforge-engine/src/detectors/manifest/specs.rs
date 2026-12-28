use reforge_schema::{ANALYSIS_CODEBASE, ANALYSIS_DATAFLOW};

use super::RuleSpecSeed;
use super::descriptions::rule_description;
use crate::lang::{JAVASCRIPT_LANGUAGE, LEAN_LANGUAGE, PYTHON_LANGUAGE, TYPESCRIPT_LANGUAGE};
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
    LEAN_LANGUAGE,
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
    LEAN_LANGUAGE,
    "php",
    "ruby",
];
const TEST_RISK_LANGS: &[&str] = &[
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
    LEAN_LANGUAGE,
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
    LEAN_LANGUAGE,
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
    LEAN_LANGUAGE,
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

pub(super) const RULE_SPEC_SEEDS: &[RuleSpecSeed] = &[
    seed(
        K::LargeFile,
        ANALYSIS_CODEBASE,
        (F::ResponsibilityDecomposition, S::File),
        (PATHS, &[M::FileLoc]),
    ),
    seed(
        K::LargeDirectory,
        ANALYSIS_CODEBASE,
        (F::DirectoryOrganization, S::Directory),
        (PATHS, &[M::DirectorySourceFiles]),
    ),
    seed(
        K::CommentHygiene,
        ANALYSIS_CODEBASE,
        (F::DocumentationIntegrity, S::File),
        (ALL_PARSED, &[]),
    ),
    seed(
        K::DebtMarker,
        ANALYSIS_CODEBASE,
        (F::DeclaredDebt, S::File),
        (PATHS, &[]),
    ),
    seed(
        K::SimilarFunctions,
        ANALYSIS_CODEBASE,
        (F::ImplementationDuplication, S::Group),
        (ALL_PARSED, &[M::GroupSize]),
    ),
    seed(
        K::LongFunction,
        ANALYSIS_CODEBASE,
        (F::FunctionReadability, S::Symbol),
        (ALL_PARSED, &[M::FunctionLoc]),
    ),
    seed(
        K::ComplexFunction,
        ANALYSIS_CODEBASE,
        (F::FunctionReadability, S::Symbol),
        (ALL_PARSED, &[M::FunctionComplexity]),
    ),
    seed(
        K::DeepNesting,
        ANALYSIS_CODEBASE,
        (F::FunctionReadability, S::Symbol),
        (ALL_PARSED, &[M::FunctionNestingDepth]),
    ),
    seed(
        K::ManyParameters,
        ANALYSIS_CODEBASE,
        (F::FunctionReadability, S::Symbol),
        (ALL_PARSED, &[M::FunctionParameterCount]),
    ),
    seed(
        K::LargeType,
        ANALYSIS_CODEBASE,
        (F::ResponsibilityDecomposition, S::Symbol),
        (TYPED_PARSED, &[M::TypeLoc, M::TypeMemberCount]),
    ),
    seed(
        K::LargePublicSurface,
        ANALYSIS_CODEBASE,
        (F::ModuleSurface, S::File),
        (TYPED_PARSED, &[M::FilePublicItems]),
    ),
    seed(
        K::ImportHeavyFile,
        ANALYSIS_CODEBASE,
        (F::ModuleSurface, S::File),
        (IMPORT_PARSED, &[M::FileImports]),
    ),
    seed(
        K::FunctionProliferation,
        ANALYSIS_CODEBASE,
        (F::ResponsibilityDecomposition, S::File),
        (
            ALL_PARSED,
            &[
                M::FileFunctionCount,
                M::FileFunctionsPerHundredLines,
                M::FileSmallFunctionRatio,
            ],
        ),
    ),
    seed(
        K::LowModuleCohesion,
        ANALYSIS_CODEBASE,
        (F::ResponsibilityDecomposition, S::File),
        (
            COHESION_MODULES,
            &[
                M::FileModuleFunctionCount,
                M::FileResponsibilityClusterCount,
                M::FileClusteredFunctionPercent,
            ],
        ),
    ),
    seed(
        K::DuplicateFile,
        ANALYSIS_CODEBASE,
        (F::ImplementationDuplication, S::Group),
        (PATHS, &[M::GroupSize, M::FileLoc]),
    ),
    seed(
        K::RedefinedName,
        ANALYSIS_CODEBASE,
        (F::ImplementationDuplication, S::Group),
        (&[PYTHON_LANGUAGE], &[M::GroupSize]),
    ),
    seed(
        K::UnusedFunction,
        ANALYSIS_CODEBASE,
        (F::DeadCode, S::Symbol),
        (UNUSED, &[M::FunctionReferences]),
    ),
    seed(
        K::RepeatedLiteral,
        ANALYSIS_CODEBASE,
        (F::LiteralOwnership, S::Group),
        (ALL_PARSED, &[M::GroupSize]),
    ),
    seed(
        K::RepeatedErrorPattern,
        ANALYSIS_CODEBASE,
        (F::ErrorHandlingDuplication, S::Group),
        (ERROR_PATTERNS, &[M::GroupSize]),
    ),
    seed(
        K::TestDuplication,
        ANALYSIS_CODEBASE,
        (F::TestSupport, S::Group),
        (ALL_PARSED, &[M::GroupSize]),
    ),
    seed(
        K::HappyPathOnlyTests,
        ANALYSIS_CODEBASE,
        (F::TestCoverage, S::Group),
        (TEST_RISK_LANGS, &[M::GroupSize]),
    ),
    seed(
        K::FileNamingDrift,
        ANALYSIS_CODEBASE,
        (F::Naming, S::Directory),
        (PATHS, &[M::GroupSize]),
    ),
    seed(
        K::DirectoryDrift,
        ANALYSIS_CODEBASE,
        (F::DirectoryOrganization, S::Directory),
        (ALL_PARSED, &[M::GroupSize]),
    ),
    seed(
        K::DataClump,
        ANALYSIS_CODEBASE,
        (F::DataShapeDuplication, S::Group),
        (ALL_PARSED, &[M::GroupSize]),
    ),
    seed(
        K::ParallelImplementation,
        ANALYSIS_CODEBASE,
        (F::ImplementationDuplication, S::Group),
        (ALL_PARSED, &[M::GroupSize]),
    ),
    seed(
        K::ShadowedAbstraction,
        ANALYSIS_CODEBASE,
        (F::ImplementationDuplication, S::Group),
        (ALL_PARSED, &[M::GroupSize]),
    ),
    seed(
        K::DuplicateTypeShape,
        ANALYSIS_CODEBASE,
        (F::DataShapeDuplication, S::Group),
        (ALL_PARSED, &[M::GroupSize]),
    ),
    seed(
        K::ConfigKeyDrift,
        ANALYSIS_CODEBASE,
        (F::LiteralOwnership, S::Group),
        (ALL_PARSED, &[M::GroupSize]),
    ),
    seed(
        K::FixtureFactoryDrift,
        ANALYSIS_CODEBASE,
        (F::TestSupport, S::Group),
        (ALL_PARSED, &[M::GroupSize]),
    ),
    seed(
        K::GenericBucketDrift,
        ANALYSIS_CODEBASE,
        (F::DirectoryOrganization, S::Directory),
        (ALL_PARSED, &[M::GroupSize]),
    ),
    seed(
        K::AdapterBoundaryBypass,
        ANALYSIS_CODEBASE,
        (F::BoundaryIntegrity, S::Group),
        (ALL_PARSED, &[M::GroupSize]),
    ),
    seed(
        K::AdapterFlowBypass,
        ANALYSIS_DATAFLOW,
        (F::BoundaryIntegrity, S::Symbol),
        (
            FLOW,
            &[
                M::FlowModuleHops,
                M::FlowCallEdges,
                M::FlowPathSteps,
                M::FlowUnresolvedEdges,
                M::FlowPolicyConformingPaths,
                M::FlowPolicyBypassPaths,
            ],
        ),
    ),
    seed(
        K::ExcessiveRelay,
        ANALYSIS_DATAFLOW,
        (F::DataflowOwnership, S::Symbol),
        (
            FLOW,
            &[
                M::FlowPathSteps,
                M::FlowFunctionHops,
                M::FlowModuleHops,
                M::FlowRelayRatioPercent,
            ],
        ),
    ),
    seed(
        K::FlowFanOut,
        ANALYSIS_DATAFLOW,
        (F::DataflowOwnership, S::Symbol),
        (
            FLOW,
            &[
                M::FlowSinkCount,
                M::FlowBranchCount,
                M::FlowModuleCount,
                M::FlowMaxPathSteps,
            ],
        ),
    ),
    seed(
        K::StaleCompatibilityPath,
        ANALYSIS_CODEBASE,
        (F::CompatibilityRetirement, S::Group),
        (ALL_PARSED, &[M::GroupSize]),
    ),
    seed(
        K::DependencyCycle,
        ANALYSIS_CODEBASE,
        (F::DependencyTopology, S::Group),
        (
            GRAPH,
            &[
                M::DependencyCycleFiles,
                M::DependencyCycleEdges,
                M::DependencyCycleDensityPercent,
            ],
        ),
    ),
    seed(
        K::DependencyHub,
        ANALYSIS_CODEBASE,
        (F::DependencyTopology, S::File),
        (
            GRAPH,
            &[
                M::DependencyDepth,
                M::DependencyInstabilityPercent,
                M::DependencyFanOut,
                M::DependencyFanIn,
                M::DependencyTransitiveFanOut,
                M::DependencyTransitiveFanIn,
            ],
        ),
    ),
    seed(
        K::VocabularyDrift,
        ANALYSIS_CODEBASE,
        (F::LiteralOwnership, S::Group),
        (TYPED_PARSED, &[M::GroupSize]),
    ),
    seed(
        K::SplitResourceOwnership,
        ANALYSIS_CODEBASE,
        (F::BoundaryIntegrity, S::Group),
        (TYPED_PARSED, &[M::GroupSize]),
    ),
    seed(
        K::IgnoredBoundaryInput,
        ANALYSIS_CODEBASE,
        (F::DeadCode, S::Symbol),
        (BOUNDARY_LANGS, &[]),
    ),
    seed(
        K::DeviantEntryGuard,
        ANALYSIS_CODEBASE,
        (F::BoundaryIntegrity, S::Symbol),
        (DEVIANT_GUARD_LANGS, &[]),
    ),
    seed(
        K::AntiGaming,
        ANALYSIS_CODEBASE,
        (F::FunctionReadability, S::Symbol),
        (ANTI_GAMING_LANGS, &[]),
    ),
    seed(
        K::ArchitectureContract,
        ANALYSIS_CODEBASE,
        (F::BoundaryIntegrity, S::Symbol),
        (ALL_PARSED, &[]),
    ),
];
