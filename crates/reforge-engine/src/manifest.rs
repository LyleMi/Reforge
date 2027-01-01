use std::collections::BTreeMap;

use crate::lang::{LanguageCapability, language_has_capability, language_names_with};
use crate::model::{
    IssueFamily, MetricId, ObservationSource, Rule, RuleConfigBinding, RuleLanguageCapability,
    RuleMaturity, SubjectKind,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuleLanguageScope {
    Capability(LanguageCapability),
    LanguageNeutralPaths,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RuleSpec {
    pub(crate) kind: Rule,
    pub(crate) rule: &'static str,
    pub(crate) analysis: &'static str,
    pub(crate) family: IssueFamily,
    pub(crate) allowed_subjects: &'static [SubjectKind],
    pub(crate) observation_source: ObservationSource,
    pub(crate) language_scope: RuleLanguageScope,
    pub(crate) measurements: &'static [MetricId],
    pub(crate) description: &'static str,
    pub(crate) maturity: RuleMaturity,
    pub(crate) default_enabled: bool,
    pub(crate) semantic_version: &'static str,
    pub(crate) validation_basis: &'static str,
    pub(crate) requires_ast: bool,
    pub(crate) config_binding: RuleConfigBinding,
}

impl RuleSpec {
    pub(super) const fn with_config(mut self, binding: RuleConfigBinding) -> Self {
        self.config_binding = binding;
        self
    }

    pub(super) const fn without_ast(mut self) -> Self {
        self.requires_ast = false;
        self
    }

    pub(crate) const fn is_language_neutral(&self) -> bool {
        matches!(self.language_scope, RuleLanguageScope::LanguageNeutralPaths)
    }

    pub(crate) fn supports_language(&self, language: &str) -> bool {
        match self.language_scope {
            RuleLanguageScope::LanguageNeutralPaths => true,
            RuleLanguageScope::Capability(cap) => language_has_capability(language, cap),
        }
    }

    pub(crate) fn language_capabilities(&self) -> BTreeMap<String, RuleLanguageCapability> {
        let capability = observation_capability(self.observation_source, self.requires_ast);
        let languages: Vec<&'static str> = match self.language_scope {
            RuleLanguageScope::Capability(cap) => language_names_with(cap),
            RuleLanguageScope::LanguageNeutralPaths => vec!["language_neutral_paths"],
        };
        languages
            .into_iter()
            .map(|value| {
                (
                    value.into(),
                    RuleLanguageCapability {
                        maturity: self.maturity,
                        capabilities: vec![capability.into()],
                    },
                )
            })
            .collect()
    }
}

mod specs;
use specs::RULE_SPECS;

const _: () = {
    assert!(RULE_SPECS.len() == Rule::ALL.len());
    let mut i = 0;
    while i < RULE_SPECS.len() {
        assert!(RULE_SPECS[i].kind as usize == i);
        i += 1;
    }
};

pub(crate) fn rule_registry() -> &'static [RuleSpec] {
    RULE_SPECS
}

pub(crate) fn rule_spec(rule: Rule) -> &'static RuleSpec {
    &RULE_SPECS[rule as usize]
}

pub(crate) fn analysis_name(rule: Rule) -> &'static str {
    rule_spec(rule).analysis
}

pub(crate) fn input_metrics(rule: Rule) -> &'static [MetricId] {
    rule_spec(rule).measurements
}

fn observation_capability(source: ObservationSource, requires_ast: bool) -> &'static str {
    match source {
        ObservationSource::Files if requires_ast => "syntax_ast",
        ObservationSource::Files => "file_inventory",
        ObservationSource::Functions => "syntax_symbols",
        ObservationSource::Types => "syntax_types",
        ObservationSource::DependencyNodes => "static_dependencies",
    }
}

struct IssueFamilyMeta {
    id: &'static str,
    title: &'static str,
    guidance: &'static str,
}

const ISSUE_FAMILY_SPECS: &[IssueFamilyMeta] = &[
    IssueFamilyMeta {
        id: "function_readability",
        title: "Function readability",
        guidance: "Reduce the function to a clear sequence of named responsibilities.",
    },
    IssueFamilyMeta {
        id: "implementation_duplication",
        title: "Implementation duplication",
        guidance: "Consolidate shared behavior or make intentionally separate variants explicit.",
    },
    IssueFamilyMeta {
        id: "dependency_topology",
        title: "Dependency topology",
        guidance: "Reshape dependencies around stable, acyclic ownership boundaries.",
    },
    IssueFamilyMeta {
        id: "boundary_integrity",
        title: "Boundary integrity",
        guidance: "Route access and value flow through the declared boundary.",
    },
    IssueFamilyMeta {
        id: "responsibility_decomposition",
        title: "Responsibility decomposition",
        guidance: "Split the subject around cohesive responsibilities.",
    },
];

impl IssueFamily {
    fn metadata(self) -> &'static IssueFamilyMeta {
        &ISSUE_FAMILY_SPECS[self as usize]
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
