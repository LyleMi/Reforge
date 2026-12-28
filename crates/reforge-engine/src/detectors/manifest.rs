use std::sync::LazyLock;

use crate::model::{
    IssueFamily, MetricId, ObservationSource, Rule, RuleLanguageCapability, RuleMaturity, RuleSpec,
    SubjectKind, ValidationBasis, serialized_rule,
};

#[derive(Clone, Copy)]
pub(super) struct RuleSpecSeed {
    pub(super) kind: Rule,
    pub(super) analysis: &'static str,
    pub(super) family: IssueFamily,
    pub(super) subject: SubjectKind,
    pub(super) observation_source: ObservationSource,
    pub(super) languages: &'static [&'static str],
    pub(super) measurements: &'static [MetricId],
    pub(super) maturity: RuleMaturity,
    pub(super) description: &'static str,
}

mod descriptions;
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
            rule: format!("reforge.{}.{}", seed.analysis, serialized_rule(seed.kind)),
            analysis: seed.analysis.into(),
            family: seed.family,
            allowed_subjects: allowed_subjects(seed),
            observation_source: seed.observation_source,
            language_capabilities: seed
                .languages
                .iter()
                .map(|value| {
                    (
                        (*value).into(),
                        RuleLanguageCapability {
                            maturity: seed.maturity,
                            capabilities: vec![
                                observation_capability(seed.observation_source).into(),
                            ],
                        },
                    )
                })
                .collect(),
            measurements: seed.measurements.to_vec(),
            description: seed.description.into(),
            maturity: seed.maturity,
            default_enabled: false,
            semantic_version: if seed.kind == Rule::LowModuleCohesion {
                "1.1.0"
            } else {
                "1.0.0"
            }
            .into(),
            validation_basis: ValidationBasis::Fixture,
        })
        .collect()
});

fn allowed_subjects(seed: RuleSpecSeed) -> Vec<SubjectKind> {
    match (seed.subject, seed.kind) {
        (SubjectKind::Directory, Rule::GenericBucketDrift) => vec![
            SubjectKind::Repository,
            SubjectKind::Directory,
            SubjectKind::File,
        ],
        (SubjectKind::Directory, _) => {
            vec![SubjectKind::Repository, SubjectKind::Directory]
        }
        _ => vec![seed.subject],
    }
}

pub(crate) fn rule_registry() -> &'static [RuleSpec] {
    &RULE_SPECS
}

fn rule_spec(rule: Rule) -> &'static RuleSpec {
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

fn observation_capability(source: ObservationSource) -> &'static str {
    match source {
        ObservationSource::Repositories => "repository_inventory",
        ObservationSource::Directories => "directory_inventory",
        ObservationSource::Files => "file_inventory",
        ObservationSource::Functions => "syntax_symbols",
        ObservationSource::Types => "syntax_types",
        ObservationSource::FunctionPairs => "syntax_similarity",
        ObservationSource::DependencyNodes => "static_dependencies",
        ObservationSource::DataflowSources => "conservative_dataflow",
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
        family: IssueFamily::DocumentationIntegrity,
        id: "documentation_integrity",
        title: "Documentation integrity",
        guidance: "Update the active documentation so it matches the implemented contract.",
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
        family: IssueFamily::ModuleSurface,
        id: "module_surface",
        title: "Module surface",
        guidance: "Narrow the module's dependencies and public surface to its owned responsibility.",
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
    IssueFamilyMeta {
        family: IssueFamily::DirectoryOrganization,
        id: "directory_organization",
        title: "Directory organization",
        guidance: "Organize files into directories with explicit conceptual ownership.",
    },
    IssueFamilyMeta {
        family: IssueFamily::LiteralOwnership,
        id: "literal_ownership",
        title: "Literal ownership",
        guidance: "Give repeated or drifting values one named owner.",
    },
    IssueFamilyMeta {
        family: IssueFamily::DataShapeDuplication,
        id: "data_shape_duplication",
        title: "Data shape duplication",
        guidance: "Introduce one owned data shape with explicit conversions at boundaries.",
    },
    IssueFamilyMeta {
        family: IssueFamily::ErrorHandlingDuplication,
        id: "error_handling_duplication",
        title: "Error handling duplication",
        guidance: "Centralize the repeated error-handling policy.",
    },
    IssueFamilyMeta {
        family: IssueFamily::TestSupport,
        id: "test_support",
        title: "Test support",
        guidance: "Consolidate shared test setup while keeping assertions explicit.",
    },
    IssueFamilyMeta {
        family: IssueFamily::TestCoverage,
        id: "test_coverage",
        title: "Test coverage",
        guidance: "Add focused failure and boundary cases for the same behavior.",
    },
    IssueFamilyMeta {
        family: IssueFamily::DeadCode,
        id: "dead_code",
        title: "Dead code",
        guidance: "Remove the unused path or restore its intended caller.",
    },
    IssueFamilyMeta {
        family: IssueFamily::DeclaredDebt,
        id: "declared_debt",
        title: "Declared debt",
        guidance: "Resolve the debt or record an owner, rationale, and tracking reference.",
    },
    IssueFamilyMeta {
        family: IssueFamily::Naming,
        id: "naming",
        title: "Naming",
        guidance: "Use one naming convention within the owning scope.",
    },
    IssueFamilyMeta {
        family: IssueFamily::CompatibilityRetirement,
        id: "compatibility_retirement",
        title: "Compatibility retirement",
        guidance: "Remove the compatibility path or record an explicit sunset plan.",
    },
    IssueFamilyMeta {
        family: IssueFamily::DataflowOwnership,
        id: "dataflow_ownership",
        title: "Dataflow ownership",
        guidance: "Assign the value flow an explicit owner or coordinator.",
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
mod policy;
