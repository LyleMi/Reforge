use crate::lang::PYTHON_LANGUAGE;
use ObservationSource as O;
use SubjectKind as S;
use IssueFamily as F;
use MetricId as M;
use Rule as K;

const ALL_PARSED: &[&str] = &[
    "rust",
    "javascript",
    "typescript",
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
const UNUSED: &[&str] = &[
    "rust",
    "javascript",
    "typescript",
    "tsx",
    PYTHON_LANGUAGE,
    "go",
    "csharp",
];
const GRAPH: &[&str] = &[
    "rust",
    "javascript",
    "typescript",
    "tsx",
    PYTHON_LANGUAGE,
    "ruby",
    "c",
    "cpp",
    "csharp",
];
const FLOW: &[&str] = &["rust", "javascript", "typescript", "tsx", PYTHON_LANGUAGE];
const COHESION_MODULES: &[&str] = &[
    PYTHON_LANGUAGE,
    crate::lang::JAVASCRIPT_LANGUAGE,
    crate::lang::TYPESCRIPT_LANGUAGE,
    "tsx",
];
const PATHS: &[&str] = &["language_neutral_paths"];

const fn seed(
    kind: Rule,
    analysis: &'static str,
    issue: (IssueFamily, SubjectKind),
    detector: (&'static [&'static str], &'static [MetricId]),
) -> RuleSpecSeed {
    RuleSpecSeed {
        kind,
        analysis,
        family: issue.0,
        subject: issue.1,
        observation_source: seed_observation_source(kind, issue.1),
        languages: detector.0,
        measurements: detector.1,
        description: rule_description(kind),
    }
}

const fn seed_observation_source(kind: Rule, subject: SubjectKind) -> ObservationSource {
    match kind {
        K::SimilarFunctions => O::FunctionPairs,
        K::DataClump | K::ParallelImplementation | K::ShadowedAbstraction => O::Functions,
        K::DuplicateTypeShape => O::Types,
        K::LargeType => O::Types,
        K::DependencyCycle | K::DependencyHub => O::DependencyNodes,
        K::AdapterFlowBypass | K::ExcessiveRelay | K::FlowFanOut => O::DataflowSources,
        _ => match subject {
            S::Repository => O::Repositories,
            S::Directory => O::Directories,
            S::File => O::Files,
            S::Symbol => O::Functions,
            S::Group => O::Files,
        },
    }
}

const fn rule_description(kind: Rule) -> &'static str {
    match kind {
        K::DuplicateFile => "Groups files with identical decoded source and records every copy location.",
        K::RedefinedName => "Reports repeated undecorated Python definitions in the same direct lexical scope.",
        K::LargeFile
        | K::LargeDirectory
        | K::DebtMarker
        | K::CommentHygiene
        | K::SimilarFunctions
        | K::LongFunction
        | K::ComplexFunction
        | K::DeepNesting
        | K::ManyParameters
        | K::LargeType
        | K::LargePublicSurface
        | K::ImportHeavyFile
        | K::FunctionProliferation
        | K::LowModuleCohesion
        | K::UnusedFunction => codebase_metric_description(kind),
        K::RepeatedLiteral
        | K::RepeatedErrorPattern
        | K::TestDuplication
        | K::HappyPathOnlyTests
        | K::FileNamingDrift
        | K::DirectoryDrift
        | K::DataClump
        | K::ParallelImplementation
        | K::ShadowedAbstraction
        | K::DuplicateTypeShape
        | K::ConfigKeyDrift
        | K::FixtureFactoryDrift
        | K::GenericBucketDrift
        | K::AdapterBoundaryBypass => codebase_pattern_description(kind),
        K::AdapterFlowBypass | K::ExcessiveRelay | K::FlowFanOut => {
            dataflow_rule_description(kind)
        }
        K::StaleCompatibilityPath | K::DependencyCycle
        | K::DependencyHub => codebase_repository_description(kind),
        K::VocabularyDrift
        | K::SplitResourceOwnership
        | K::IgnoredBoundaryInput
        | K::DeviantEntryGuard
        | K::AntiGaming
        | K::ArchitectureContract => agent_signal_description(kind),
    }
}

const fn codebase_metric_description(kind: Rule) -> &'static str {
    match kind {
        K::LargeFile => "Reports source files whose line count exceeds the configured limit.",
        K::LargeDirectory => {
            "Reports directories whose direct source-file count exceeds the configured limit."
        }
        K::CommentHygiene => "Suggests review of empty, repeated, template or possibly commented-out code in ordinary comments; never authorizes deletion.",
        K::DebtMarker => "Reports TODO and FIXME comments that declare unresolved work.",
        K::SimilarFunctions => {
            "Groups functions with sufficiently similar normalized implementation bodies."
        }
        K::LongFunction => "Reports functions whose line span exceeds the configured limit.",
        K::ComplexFunction => {
            "Reports functions whose estimated cyclomatic complexity exceeds the configured limit."
        }
        K::DeepNesting => {
            "Reports functions whose nested control-flow depth exceeds the configured limit."
        }
        K::ManyParameters => {
            "Reports functions whose parameter count exceeds the configured limit."
        }
        K::LargeType => {
            "Reports types whose line span or member count exceeds configured limits."
        }
        K::LargePublicSurface => {
            "Reports files that expose more public items than the configured limit."
        }
        K::ImportHeavyFile => {
            "Reports files whose import count exceeds the configured limit."
        }
        K::FunctionProliferation => {
            "Reports files combining high function count, density, and small-function ratio."
        }
        K::LowModuleCohesion => {
            "Reports JavaScript-family and Python modules containing multiple call-connected responsibility clusters."
        }
        K::UnusedFunction => {
            "Reports private functions with no project-wide reference outside their own body."
        }
        _ => "",
    }
}

const fn codebase_pattern_description(kind: Rule) -> &'static str {
    match kind {
        K::RepeatedLiteral => {
            "Groups repeated string or numeric literals that may need one owner."
        }
        K::RepeatedErrorPattern => {
            "Groups repeated catch, except, or error-handling implementations."
        }
        K::TestDuplication => "Groups repeated setup, fixture, mock, fake, or before-hook patterns.",
        K::HappyPathOnlyTests => {
            "Reports test groups with assertion evidence but no failure or boundary cases."
        }
        K::FileNamingDrift => {
            "Reports directories that mix incompatible source-file naming conventions."
        }
        K::DirectoryDrift => {
            "Reports directories whose files suggest too many unrelated concepts."
        }
        K::DataClump => "Groups parameter combinations repeated across multiple functions.",
        K::ParallelImplementation => {
            "Groups similarly named capabilities implemented independently across files."
        }
        K::ShadowedAbstraction => {
            "Groups local helpers that duplicate an existing shared abstraction."
        }
        K::DuplicateTypeShape => {
            "Groups type declarations with substantially overlapping field shapes."
        }
        K::ConfigKeyDrift => {
            "Groups repeated configuration, route, environment, endpoint, or token keys."
        }
        K::FixtureFactoryDrift => {
            "Groups repeated fixture, factory, mock, fake, or sample concepts in tests."
        }
        K::GenericBucketDrift => {
            "Reports generic shared or utility directories that accumulate unrelated concepts."
        }
        K::AdapterBoundaryBypass => {
            "Reports heuristic direct access around a named adapter or boundary module."
        }
        _ => "",
    }
}

const fn dataflow_rule_description(kind: Rule) -> &'static str {
    match kind {
        K::AdapterFlowBypass => {
            "Reports exact policy-protected value paths that bypass their declared adapter."
        }
        K::ExcessiveRelay => {
            "Reports exact value paths dominated by cross-function and cross-module forwarding."
        }
        K::FlowFanOut => {
            "Reports source values that reach many distinct sinks across multiple modules."
        }
        _ => "",
    }
}

const fn codebase_repository_description(kind: Rule) -> &'static str {
    match kind {
        K::StaleCompatibilityPath => {
            "Reports compatibility paths that lack an explicit owner or retirement plan."
        }
        K::DependencyCycle => {
            "Reports cycles in the resolved project-local source dependency graph."
        }
        K::DependencyHub => {
            "Reports source files with unusually broad or deep resolved dependencies."
        }
        _ => "",
    }
}

const fn agent_signal_description(kind: Rule) -> &'static str {
    match kind {
        K::VocabularyDrift => {
            "Groups modules declaring overlapping string-literal vocabularies without a shared source of truth."
        }
        K::SplitResourceOwnership => {
            "Groups modules that write or parse the same SQL table or state file directly from separate areas."
        }
        K::IgnoredBoundaryInput => {
            "Reports declared CLI flags or route request fields that handlers or source code never consume."
        }
        K::DeviantEntryGuard => {
            "Reports boundary routes or SQL queries that deviate from majority guard, write-effect, or tenant-scope conventions."
        }
        K::AntiGaming => {
            "Reports superficial coding habits such as statement-packed line-golfing, unreasoned waivers, silent error swallows, and single-caller forwarding wrappers."
        }
        K::ArchitectureContract => {
            "Reports violations of declared layer dependency, resource ownership, or entry effect contracts in reforge.toml."
        }
        _ => "",
    }
}

const RULE_SPEC_SEEDS: &[RuleSpecSeed] = &[
    seed(K::LargeFile, ANALYSIS_CODEBASE, (F::ResponsibilityDecomposition, S::File), (PATHS, &[M::FileLoc])),
    seed(K::LargeDirectory, ANALYSIS_CODEBASE, (F::DirectoryOrganization, S::Directory), (PATHS, &[M::DirectorySourceFiles])),
    seed(K::CommentHygiene, ANALYSIS_CODEBASE, (F::DocumentationIntegrity, S::File), (ALL_PARSED, &[])),
    seed(K::DebtMarker, ANALYSIS_CODEBASE, (F::DeclaredDebt, S::File), (PATHS, &[])),
    seed(K::SimilarFunctions, ANALYSIS_CODEBASE, (F::ImplementationDuplication, S::Group), (ALL_PARSED, &[M::GroupSize])),
    seed(K::LongFunction, ANALYSIS_CODEBASE, (F::FunctionReadability, S::Symbol), (ALL_PARSED, &[M::FunctionLoc])),
    seed(K::ComplexFunction, ANALYSIS_CODEBASE, (F::FunctionReadability, S::Symbol), (ALL_PARSED, &[M::FunctionComplexity])),
    seed(K::DeepNesting, ANALYSIS_CODEBASE, (F::FunctionReadability, S::Symbol), (ALL_PARSED, &[M::FunctionNestingDepth])),
    seed(K::ManyParameters, ANALYSIS_CODEBASE, (F::FunctionReadability, S::Symbol), (ALL_PARSED, &[M::FunctionParameterCount])),
    seed(K::LargeType, ANALYSIS_CODEBASE, (F::ResponsibilityDecomposition, S::Symbol), (ALL_PARSED, &[M::TypeLoc, M::TypeMemberCount])),
    seed(K::LargePublicSurface, ANALYSIS_CODEBASE, (F::ModuleSurface, S::File), (ALL_PARSED, &[M::FilePublicItems])),
    seed(K::ImportHeavyFile, ANALYSIS_CODEBASE, (F::ModuleSurface, S::File), (ALL_PARSED, &[M::FileImports])),
    seed(K::FunctionProliferation, ANALYSIS_CODEBASE, (F::ResponsibilityDecomposition, S::File), (ALL_PARSED, &[M::FileFunctionCount, M::FileFunctionsPerHundredLines, M::FileSmallFunctionRatio])),
    seed(K::LowModuleCohesion, ANALYSIS_CODEBASE, (F::ResponsibilityDecomposition, S::File), (COHESION_MODULES, &[M::FileModuleFunctionCount, M::FileResponsibilityClusterCount, M::FileClusteredFunctionPercent])),
    seed(K::DuplicateFile, ANALYSIS_CODEBASE, (F::ImplementationDuplication, S::Group), (PATHS, &[M::GroupSize, M::FileLoc])),
    seed(K::RedefinedName, ANALYSIS_CODEBASE, (F::ImplementationDuplication, S::Group), (&[PYTHON_LANGUAGE], &[M::GroupSize])),
    seed(K::UnusedFunction, ANALYSIS_CODEBASE, (F::DeadCode, S::Symbol), (UNUSED, &[M::FunctionReferences])),
    seed(K::RepeatedLiteral, ANALYSIS_CODEBASE, (F::LiteralOwnership, S::Group), (ALL_PARSED, &[M::GroupSize])),
    seed(K::RepeatedErrorPattern, ANALYSIS_CODEBASE, (F::ErrorHandlingDuplication, S::Group), (ALL_PARSED, &[M::GroupSize])),
    seed(K::TestDuplication, ANALYSIS_CODEBASE, (F::TestSupport, S::Group), (ALL_PARSED, &[M::GroupSize])),
    seed(K::HappyPathOnlyTests, ANALYSIS_CODEBASE, (F::TestCoverage, S::Group), (ALL_PARSED, &[M::GroupSize])),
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
    seed(K::VocabularyDrift, ANALYSIS_CODEBASE, (F::LiteralOwnership, S::Group), (ALL_PARSED, &[M::GroupSize])),
    seed(K::SplitResourceOwnership, ANALYSIS_CODEBASE, (F::BoundaryIntegrity, S::Group), (ALL_PARSED, &[M::GroupSize])),
    seed(K::IgnoredBoundaryInput, ANALYSIS_CODEBASE, (F::DeadCode, S::Symbol), (ALL_PARSED, &[M::FunctionLoc])),
    seed(K::DeviantEntryGuard, ANALYSIS_CODEBASE, (F::BoundaryIntegrity, S::Symbol), (ALL_PARSED, &[M::FunctionLoc])),
    seed(K::AntiGaming, ANALYSIS_CODEBASE, (F::FunctionReadability, S::Symbol), (ALL_PARSED, &[])),
    seed(K::ArchitectureContract, ANALYSIS_CODEBASE, (F::BoundaryIntegrity, S::Symbol), (ALL_PARSED, &[M::FunctionLoc])),
];
