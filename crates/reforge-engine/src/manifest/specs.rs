use reforge_schema::ANALYSIS_CODEBASE;

use super::{RuleLanguageScope as L, RuleSpecSeed};
use crate::lang::LanguageCapability as Cap;
use crate::model::{
    CoveragePolicyRequirement as Pol, IssueFamily as F, MetricId as M, ObservationSource as O,
    Rule as K, RuleConfigBinding as Cfg, RuleMaturity as Mat, SubjectKind as S,
};

const ALL_PARSED: L = L::Capability(Cap::Parsed);
const TYPED_PARSED: L = L::Capability(Cap::Typed);
const GRAPH: L = L::Capability(Cap::DepGraph);
const ANTI_GAMING_LANGS: L = L::Capability(Cap::AntiGaming);
const REDEFINED_NAME_LANGS: L = L::Capability(Cap::RedefinedName);
const PATHS: L = L::LanguageNeutralPaths;

const fn seed(
    kind: K,
    analysis: &'static str,
    maturity: Mat,
    issue: (F, S, O),
    detector: (L, &'static [M]),
    description: &'static str,
) -> RuleSpecSeed {
    RuleSpecSeed {
        kind,
        analysis,
        family: issue.0,
        subject: issue.1,
        observation_source: issue.2,
        language_scope: detector.0,
        measurements: detector.1,
        maturity,
        description,
        coverage_policy: Pol::None,
        requires_ast: true,
        config_binding: Cfg::None,
    }
}

pub(super) const RULE_SPEC_SEEDS: &[RuleSpecSeed] = &[
    seed(
        K::LargeFile,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::ResponsibilityDecomposition, S::File, O::Files),
        (PATHS, &[M::FileLoc]),
        "Reports source files whose line count exceeds the configured limit.",
    )
    .without_ast()
    .with_config(Cfg::LargeFile),
    seed(
        K::LongFunction,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::FunctionReadability, S::Symbol, O::Functions),
        (ALL_PARSED, &[M::FunctionLoc]),
        "Reports functions whose line span exceeds the configured limit.",
    )
    .with_config(Cfg::LongFunction),
    seed(
        K::ComplexFunction,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::FunctionReadability, S::Symbol, O::Functions),
        (ALL_PARSED, &[M::FunctionComplexity]),
        "Reports functions whose estimated cyclomatic complexity exceeds the configured limit.",
    )
    .with_config(Cfg::ComplexFunction),
    seed(
        K::DeepNesting,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::FunctionReadability, S::Symbol, O::Functions),
        (ALL_PARSED, &[M::FunctionNestingDepth]),
        "Reports functions whose nested control-flow depth exceeds the configured limit.",
    )
    .with_config(Cfg::DeepNesting),
    seed(
        K::LargeType,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::ResponsibilityDecomposition, S::Symbol, O::Types),
        (TYPED_PARSED, &[M::TypeLoc, M::TypeMemberCount]),
        "Reports types whose line span or member count exceeds configured limits.",
    )
    .with_config(Cfg::LargeType),
    seed(
        K::DuplicateFile,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::ImplementationDuplication, S::Group, O::Files),
        (PATHS, &[M::GroupSize, M::FileLoc]),
        "Groups files with identical decoded source and records every copy location.",
    )
    .without_ast()
    .with_config(Cfg::DuplicateFile),
    seed(
        K::RedefinedName,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::ImplementationDuplication, S::Group, O::Files),
        (REDEFINED_NAME_LANGS, &[M::GroupSize]),
        "Reports repeated undecorated Python definitions in the same direct lexical scope.",
    ),
    seed(
        K::DependencyCycle,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::DependencyTopology, S::Group, O::DependencyNodes),
        (
            GRAPH,
            &[
                M::DependencyCycleFiles,
                M::DependencyCycleEdges,
                M::DependencyCycleDensityPercent,
            ],
        ),
        "Reports cycles in the resolved project-local source dependency graph.",
    ),
    seed(
        K::AntiGaming,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::FunctionReadability, S::Symbol, O::Files),
        (ANTI_GAMING_LANGS, &[]),
        "Reports superficial coding habits such as statement-packed line-golfing, unreasoned waivers, silent error swallows, and single-caller forwarding wrappers.",
    ),
    seed(
        K::ArchitectureContract,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::BoundaryIntegrity, S::Symbol, O::Files),
        (ALL_PARSED, &[]),
        "Reports violations of declared layer dependency or capability contracts in reforge.toml.",
    )
    .with_coverage_policy(Pol::ArchitectureContract)
    .with_config(Cfg::Architecture),
    seed(
        K::ArtificialFragmentation,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::ResponsibilityDecomposition, S::Group, O::Files),
        (
            TYPED_PARSED,
            &[
                M::TypeMemberCount,
                M::GroupSize,
                M::FragmentedClusterCouplingPercent,
            ],
        ),
        "Reports single-caller parameter-bag wrapper structs and tightly-coupled parent-private sibling file shred clusters.",
    ),
];
