use std::collections::{BTreeMap, BTreeSet};

use crate::{
    AnalysisCoverage, AnalysisProvenance, CoverageStatus, EntityRef, Evidence, Issue, IssueInput,
    IssueKind, Producer, Report, ReportInput, ReportProvenance, RuleActivation, RuleExecution,
    RuleMaturity, RuleProvenance, Subject, SuppressionSummary, Target, stable_id,
};

pub(crate) fn observed_rule(maturity: RuleMaturity) -> RuleExecution {
    RuleExecution {
        status: CoverageStatus::Observed,
        maturity,
        enabled_source: RuleActivation::Enable,
        observations: Vec::new(),
        limitations: Vec::new(),
    }
}

pub(crate) fn report_with_coverage(
    coverage: BTreeMap<String, AnalysisCoverage>,
    issues: Vec<Issue>,
) -> Report {
    Report::new(ReportInput {
        producer: Producer {
            name: "reforge.analyze".into(),
            version: "1".into(),
            revision: None,
        },
        target: Target {
            root: "/tmp/checkout".into(),
            workspace_identity: "rw5-test".into(),
            source_revision: None,
        },
        provenance: default_provenance(&coverage, &issues),
        suppression: SuppressionSummary::default(),
        coverage,
        issues,
    })
}

pub(crate) fn large_file_issue_with_evidence(evidence: Vec<Evidence>) -> Issue {
    Issue::new(IssueInput {
        kind: IssueKind::Advisory,
        analysis: "codebase".into(),
        family: "reforge.codebase.large_file".into(),
        subject: Subject::File {
            entity: EntityRef::new("file", "./src\\lib.rs", None),
        },
        title: "Large file: src/lib.rs".into(),
        guidance: "Split cohesive responsibilities.".into(),
        evidence,
    })
}

pub(crate) fn default_provenance(
    coverage: &BTreeMap<String, AnalysisCoverage>,
    issues: &[Issue],
) -> ReportProvenance {
    let analyses = coverage
        .keys()
        .map(|analysis| {
            (
                analysis.clone(),
                AnalysisProvenance {
                    config_digest: stable_id("cfg7", [analysis]),
                    policy_digest: stable_id("pol7", [analysis]),
                },
            )
        })
        .collect();
    let rules = coverage
        .values()
        .flat_map(|analysis| analysis.rules.keys().map(String::as_str))
        .chain(
            issues
                .iter()
                .flat_map(|issue| issue.evidence.iter().map(|evidence| evidence.rule.as_str())),
        )
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|rule| {
            (
                rule.to_owned(),
                RuleProvenance {
                    semantic_version: "0.0.0".into(),
                    evaluation_digest: stable_id("eval7", [rule]),
                },
            )
        })
        .collect();
    ReportProvenance {
        identity_scheme: crate::IDENTITY_SCHEME.into(),
        scope_digest: stable_id("scope7", ["default"]),
        analyses,
        rules,
    }
}

pub(crate) fn without_issues(source: &Report) -> Report {
    let mut cleared = source.clone();
    cleared.issues.clear();
    cleared.summary.issue_count = 0;
    cleared.summary.evidence_count = 0;
    cleared
}
