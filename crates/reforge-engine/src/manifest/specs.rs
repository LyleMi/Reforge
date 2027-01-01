use reforge_schema::ANALYSIS_CODEBASE;

use super::{RuleLanguageScope as L, RuleSpec};
use crate::execution::ThresholdField as T;
use crate::lang::LanguageCapability as Cap;
use crate::model::{
    IssueFamily as F, MetricId as M, ObservationSource as O, Rule as K, RuleConfigBinding as Cfg,
    RuleMaturity as Mat, SubjectKind as S,
};

const ALL_PARSED: L = L::Capability(Cap::Parsed);
const TYPED_PARSED: L = L::Capability(Cap::Typed);
const GRAPH: L = L::Capability(Cap::DepGraph);
const ANTI_GAMING_LANGS: L = L::Capability(Cap::AntiGaming);
const REDEFINED_NAME_LANGS: L = L::Capability(Cap::RedefinedName);
const PATHS: L = L::LanguageNeutralPaths;

const FILE_SUBJECT: &[S] = &[S::File];
const SYMBOL_SUBJECT: &[S] = &[S::Symbol];
const GROUP_SUBJECT: &[S] = &[S::Group];
const SYMBOL_OR_GROUP: &[S] = &[S::Symbol, S::Group];

const fn spec(
    kind: K,
    analysis: &'static str,
    maturity: Mat,
    issue: (F, &'static [S], O),
    detector: (L, &'static [M]),
    description: &'static str,
) -> RuleSpec {
    RuleSpec {
        kind,
        rule: kind.rule_id(),
        analysis,
        family: issue.0,
        allowed_subjects: issue.1,
        observation_source: issue.2,
        language_scope: detector.0,
        measurements: detector.1,
        description,
        maturity,
        default_enabled: false,
        semantic_version: "1.0.0",
        validation_basis: "fixture",
        requires_ast: true,
        config_binding: Cfg::None,
    }
}

pub(super) const RULE_SPECS: &[RuleSpec] = &[
    spec(
        K::LargeFile,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::ResponsibilityDecomposition, FILE_SUBJECT, O::Files),
        (PATHS, &[M::FileLoc]),
        "Reports source files whose line count exceeds the configured limit.",
    )
    .without_ast()
    .with_config(Cfg::Thresholds(&[T::FileLines])),
    spec(
        K::LongFunction,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::FunctionReadability, SYMBOL_SUBJECT, O::Functions),
        (ALL_PARSED, &[M::FunctionLoc]),
        "Reports functions whose line span exceeds the configured limit.",
    )
    .with_config(Cfg::Thresholds(&[T::FunctionLines])),
    spec(
        K::ComplexFunction,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::FunctionReadability, SYMBOL_SUBJECT, O::Functions),
        (ALL_PARSED, &[M::FunctionComplexity]),
        "Reports functions whose estimated cyclomatic complexity exceeds the configured limit.",
    )
    .with_config(Cfg::Thresholds(&[T::FunctionComplexity])),
    spec(
        K::DeepNesting,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::FunctionReadability, SYMBOL_SUBJECT, O::Functions),
        (ALL_PARSED, &[M::FunctionNestingDepth]),
        "Reports functions whose nested control-flow depth exceeds the configured limit.",
    )
    .with_config(Cfg::Thresholds(&[T::NestingDepth])),
    spec(
        K::LargeType,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::ResponsibilityDecomposition, SYMBOL_SUBJECT, O::Types),
        (TYPED_PARSED, &[M::TypeLoc, M::TypeMemberCount]),
        "Reports types whose line span or member count exceeds configured limits.",
    )
    .with_config(Cfg::Thresholds(&[T::TypeLines, T::TypeMembers])),
    spec(
        K::RedefinedName,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::ImplementationDuplication, GROUP_SUBJECT, O::Files),
        (REDEFINED_NAME_LANGS, &[M::GroupSize]),
        "Reports repeated undecorated Python definitions in the same direct lexical scope.",
    ),
    spec(
        K::DuplicateFile,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::ImplementationDuplication, GROUP_SUBJECT, O::Files),
        (PATHS, &[M::GroupSize, M::FileLoc]),
        "Groups files with identical decoded source and records every copy location.",
    )
    .without_ast()
    .with_config(Cfg::DuplicateFile),
    spec(
        K::DependencyCycle,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::DependencyTopology, GROUP_SUBJECT, O::DependencyNodes),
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
    spec(
        K::AntiGaming,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::FunctionReadability, SYMBOL_SUBJECT, O::Files),
        (ANTI_GAMING_LANGS, &[]),
        "Reports superficial coding habits such as statement-packed line-golfing, unreasoned waivers, silent error swallows, and single-caller forwarding wrappers.",
    ),
    spec(
        K::ArchitectureContract,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::BoundaryIntegrity, SYMBOL_SUBJECT, O::Files),
        (ALL_PARSED, &[]),
        "Reports violations of declared layer dependency or capability contracts in reforge.toml.",
    )
    .with_config(Cfg::Architecture),
    spec(
        K::ArtificialFragmentation,
        ANALYSIS_CODEBASE,
        Mat::Stable,
        (F::ResponsibilityDecomposition, SYMBOL_OR_GROUP, O::Files),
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
