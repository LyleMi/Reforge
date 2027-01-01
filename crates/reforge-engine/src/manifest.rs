use std::sync::LazyLock;

use crate::lang::{LanguageCapability, language_names_with};
use crate::model::{
    CoveragePolicyRequirement, IssueFamily, MetricId, ObservationSource, Rule, RuleConfigBinding,
    RuleLanguageCapability, RuleMaturity, RuleSpec, SubjectKind, ValidationBasis,
};

#[derive(Clone, Copy)]
pub(super) enum RuleLanguageScope {
    Capability(LanguageCapability),
    LanguageNeutralPaths,
}

#[derive(Clone, Copy)]
pub(super) struct RuleSpecSeed {
    pub(super) kind: Rule,
    pub(super) analysis: &'static str,
    pub(super) family: IssueFamily,
    pub(super) subject: SubjectKind,
    pub(super) observation_source: ObservationSource,
    pub(super) language_scope: RuleLanguageScope,
    pub(super) measurements: &'static [MetricId],
    pub(super) maturity: RuleMaturity,
    pub(super) description: &'static str,
    pub(super) coverage_policy: CoveragePolicyRequirement,
    pub(super) requires_ast: bool,
    pub(super) config_binding: RuleConfigBinding,
}

impl RuleSpecSeed {
    pub(super) const fn with_config(mut self, binding: RuleConfigBinding) -> Self {
        self.config_binding = binding;
        self
    }

    pub(super) const fn without_ast(mut self) -> Self {
        self.requires_ast = false;
        self
    }

    pub(super) const fn with_coverage_policy(mut self, policy: CoveragePolicyRequirement) -> Self {
        self.coverage_policy = policy;
        self
    }
}

mod specs;
use specs::RULE_SPEC_SEEDS;

static RULE_SPECS: LazyLock<Vec<RuleSpec>> = LazyLock::new(|| {
    assert_eq!(
        RULE_SPEC_SEEDS.len(),
        Rule::ALL.len(),
        "every executable rule must have one RuleSpec"
    );
    RULE_SPEC_SEEDS
        .iter()
        .copied()
        .map(|seed| RuleSpec {
            kind: seed.kind,
            rule: format!("reforge.{}.{}", seed.analysis, seed.kind.as_str()),
            analysis: seed.analysis.into(),
            family: seed.family,
            allowed_subjects: allowed_subjects(seed),
            observation_source: seed.observation_source,
            language_capabilities: seed_languages(seed.language_scope)
                .into_iter()
                .map(|value| {
                    (
                        value.into(),
                        RuleLanguageCapability {
                            maturity: seed.maturity,
                            capabilities: vec![
                                observation_capability(seed.observation_source, seed.requires_ast)
                                    .into(),
                            ],
                        },
                    )
                })
                .collect(),
            measurements: seed.measurements.to_vec(),
            description: seed.description.into(),
            maturity: seed.maturity,
            default_enabled: false,
            semantic_version: "1.0.0".into(),
            validation_basis: ValidationBasis::Fixture,
            coverage_policy: seed.coverage_policy,
            requires_ast: seed.requires_ast,
            config_binding: seed.config_binding,
        })
        .collect()
});

fn seed_languages(scope: RuleLanguageScope) -> Vec<&'static str> {
    match scope {
        RuleLanguageScope::Capability(cap) => language_names_with(cap),
        RuleLanguageScope::LanguageNeutralPaths => vec!["language_neutral_paths"],
    }
}

fn allowed_subjects(seed: RuleSpecSeed) -> Vec<SubjectKind> {
    if seed.kind == Rule::ArtificialFragmentation {
        return vec![SubjectKind::Symbol, SubjectKind::Group];
    }
    match seed.subject {
        SubjectKind::Directory => vec![SubjectKind::Repository, SubjectKind::Directory],
        _ => vec![seed.subject],
    }
}

pub(crate) fn rule_registry() -> &'static [RuleSpec] {
    &RULE_SPECS
}

pub(crate) fn rule_spec(rule: Rule) -> &'static RuleSpec {
    rule_registry()
        .iter()
        .find(|entry| entry.kind == rule)
        .expect("every executable rule must have one RuleSpec")
}

pub(crate) fn analysis_name(rule: Rule) -> &'static str {
    rule_spec(rule).analysis.as_str()
}

pub(crate) fn input_metrics(rule: Rule) -> &'static [MetricId] {
    &rule_spec(rule).measurements
}

fn observation_capability(source: ObservationSource, requires_ast: bool) -> &'static str {
    match source {
        ObservationSource::Repositories => "repository_inventory",
        ObservationSource::Directories => "directory_inventory",
        ObservationSource::Files if requires_ast => "syntax_ast",
        ObservationSource::Files => "file_inventory",
        ObservationSource::Functions => "syntax_symbols",
        ObservationSource::Types => "syntax_types",
        ObservationSource::DependencyNodes => "static_dependencies",
    }
}

struct IssueFamilyMeta {
    family: IssueFamily,
    id: &'static str,
    title: &'static str,
    guidance: &'static str,
}

const ISSUE_FAMILY_SPECS: &[IssueFamilyMeta] = &[
    IssueFamilyMeta {
        family: IssueFamily::FunctionReadability,
        id: "function_readability",
        title: "Function readability",
        guidance: "Reduce the function to a clear sequence of named responsibilities.",
    },
    IssueFamilyMeta {
        family: IssueFamily::ImplementationDuplication,
        id: "implementation_duplication",
        title: "Implementation duplication",
        guidance: "Consolidate shared behavior or make intentionally separate variants explicit.",
    },
    IssueFamilyMeta {
        family: IssueFamily::DependencyTopology,
        id: "dependency_topology",
        title: "Dependency topology",
        guidance: "Reshape dependencies around stable, acyclic ownership boundaries.",
    },
    IssueFamilyMeta {
        family: IssueFamily::BoundaryIntegrity,
        id: "boundary_integrity",
        title: "Boundary integrity",
        guidance: "Route access and value flow through the declared boundary.",
    },
    IssueFamilyMeta {
        family: IssueFamily::ResponsibilityDecomposition,
        id: "responsibility_decomposition",
        title: "Responsibility decomposition",
        guidance: "Split the subject around cohesive responsibilities.",
    },
];

impl IssueFamily {
    fn metadata(self) -> &'static IssueFamilyMeta {
        ISSUE_FAMILY_SPECS
            .iter()
            .find(|meta| meta.family == self)
            .expect("every IssueFamily must have a metadata entry")
    }

    pub(crate) fn id(self) -> &'static str {
        self.metadata().id
    }

    pub(crate) fn qualified(self, analysis: &str) -> String {
        format!("reforge.{analysis}.{}", self.id())
    }

    pub(crate) fn title(self) -> &'static str {
        self.metadata().title
    }

    pub(crate) fn guidance(self) -> &'static str {
        self.metadata().guidance
    }
}

#[cfg(test)]
mod policy_tests;
