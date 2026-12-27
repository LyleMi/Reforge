use std::collections::BTreeMap;

use reforge_schema::{
    AnalysisCoverage, CoverageLimitation, CoverageObservation, CoverageStatus, EntityRef, Evidence,
    Issue, IssueInput, IssueKind, Producer, Report, ReportInput, RuleActivation, RuleExecution,
    Subject, SuppressionSummary, Target, default_provenance,
};

use super::*;
use crate::{CheckKind, Phase, RequiredCheck, SCHEMA_VERSION};

fn build_report(
    coverage: BTreeMap<String, AnalysisCoverage>,
    issues: Vec<Issue>,
    suppressed_rule: &str,
    suppressed: usize,
) -> Report {
    let by_rule = if suppressed > 0 {
        BTreeMap::from([(suppressed_rule.into(), suppressed)])
    } else {
        BTreeMap::new()
    };
    Report::new(ReportInput {
        producer: Producer {
            name: "reforge.analyze".into(),
            version: "test".into(),
            revision: None,
        },
        target: Target {
            root: "/tmp/work".into(),
            workspace_identity: "rw5-one".into(),
            source_revision: Some("rev".into()),
        },
        provenance: default_provenance(&coverage, &issues),
        suppression: SuppressionSummary {
            evidence_count: suppressed,
            by_rule,
        },
        coverage,
        issues,
    })
}

fn sample_report(unresolved: usize, suppressed: usize) -> Report {
    let issue = Issue::new(IssueInput {
        kind: IssueKind::Advisory,
        analysis: "dataflow".into(),
        family: "reforge.dataflow.boundary_integrity".into(),
        subject: Subject::File {
            entity: EntityRef::new("file:src/lib.rs", "src/lib.rs", None),
        },
        title: "Bypass".into(),
        guidance: "Route through adapter".into(),
        evidence: vec![Evidence::new(
            "reforge.dataflow.adapter_flow_bypass",
            "bypass:src/lib.rs",
            "direct flow",
        )],
    });
    let coverage = BTreeMap::from([(
        "dataflow".into(),
        AnalysisCoverage {
            status: CoverageStatus::Partial,
            scanned_files: 1,
            languages: BTreeMap::new(),
            rules: BTreeMap::new(),
            limitations: vec![CoverageLimitation {
                code: "unresolved_flow_edge".into(),
                count: unresolved,
                message: "unresolved".into(),
            }],
        },
    )]);
    build_report(
        coverage,
        vec![issue],
        "reforge.dataflow.adapter_flow_bypass",
        suppressed,
    )
}

fn observed_rule_coverage(analysis: &str, rule: &str) -> BTreeMap<String, AnalysisCoverage> {
    BTreeMap::from([(
        analysis.into(),
        AnalysisCoverage {
            status: CoverageStatus::Observed,
            scanned_files: 1,
            languages: BTreeMap::new(),
            rules: BTreeMap::from([(
                rule.into(),
                RuleExecution {
                    status: CoverageStatus::Observed,
                    maturity: "preview".into(),
                    enabled_source: RuleActivation::Enable,
                    observations: vec![CoverageObservation {
                        name: "items".into(),
                        count: 1,
                        unit: "item".into(),
                    }],
                    limitations: Vec::new(),
                },
            )]),
            limitations: Vec::new(),
        },
    )])
}

fn sample_codebase_report(with_issue: bool, suppressed: usize) -> Report {
    let issues = if with_issue {
        vec![Issue::new(IssueInput {
            kind: IssueKind::Advisory,
            analysis: "codebase".into(),
            family: "reforge.codebase.responsibility_decomposition".into(),
            subject: Subject::File {
                entity: EntityRef::new("file:src/big.rs", "src/big.rs", None),
            },
            title: "Large file".into(),
            guidance: "Split file".into(),
            evidence: vec![Evidence::new(
                "reforge.codebase.large_file",
                "large_file:src/big.rs",
                "file exceeds threshold",
            )],
        })]
    } else {
        Vec::new()
    };
    build_report(
        observed_rule_coverage("codebase", "reforge.codebase.large_file"),
        issues,
        "reforge.codebase.large_file",
        suppressed,
    )
}

fn sample_observed_dataflow_report(suppressed: usize) -> Report {
    let issue = Issue::new(IssueInput {
        kind: IssueKind::Advisory,
        analysis: "dataflow".into(),
        family: "reforge.dataflow.boundary_integrity".into(),
        subject: Subject::File {
            entity: EntityRef::new("file:src/lib.rs", "src/lib.rs", None),
        },
        title: "Bypass".into(),
        guidance: "Route through adapter".into(),
        evidence: vec![Evidence::new(
            "reforge.dataflow.adapter_flow_bypass",
            "bypass:src/lib.rs",
            "direct flow",
        )],
    });
    build_report(
        observed_rule_coverage("dataflow", "reforge.dataflow.adapter_flow_bypass"),
        vec![issue],
        "reforge.dataflow.adapter_flow_bypass",
        suppressed,
    )
}

#[test]
fn selects_all_terminal_verification_outcomes() {
    assert_eq!(outcome(Vec::new(), Vec::new()).0, VerificationOutcome::Pass);
    assert_eq!(
        outcome(vec!["failed".into()], Vec::new()).0,
        VerificationOutcome::Failed
    );
    assert_eq!(
        outcome(Vec::new(), vec!["input".into()]).0,
        VerificationOutcome::NeedsInput
    );
}

#[test]
fn blocks_suppression_growth_and_unresolved_limitation_regression() {
    let initial = sample_report(2, 0);
    let fresh = sample_report(5, 1);
    let plan = PlanArtifact {
        artifact_schema_version: SCHEMA_VERSION,
        goal: "fix bypass".into(),
        selected_issue_ids: vec![initial.issues[0].id.clone()],
        notes: vec![],
        changes: vec![],
        write_set: vec!["src/lib.rs".into()],
        required_checks: vec![RequiredCheck {
            kind: CheckKind::Test,
            description: String::new(),
        }],
    };

    let mut failed = Vec::new();
    let mut needs_input = Vec::new();
    evaluate_suppressions(
        std::slice::from_ref(&initial),
        std::slice::from_ref(&fresh),
        &mut failed,
    );
    evaluate_coverage(
        std::slice::from_ref(&initial),
        std::slice::from_ref(&fresh),
        &plan,
        &mut failed,
        &mut needs_input,
    );

    assert!(
        failed
            .iter()
            .any(|reason| reason.contains("suppressed evidence count")
                && reason.contains("from 0 to 1")),
        "expected suppression growth failure: {failed:?}"
    );
    assert!(
        failed
            .iter()
            .any(|reason| reason.contains("unresolved_flow_edge")
                && reason.contains("from 2 to 5")),
        "expected unresolved limitation failure: {failed:?}"
    );
    assert!(needs_input.is_empty());
}

#[test]
fn isolated_codebase_and_dataflow_reports_do_not_overwrite_each_other() {
    let codebase_before = sample_codebase_report(true, 0);
    let dataflow_before = sample_observed_dataflow_report(0);
    let codebase_issue_id = codebase_before.issues[0].id.clone();
    let dataflow_issue_id = dataflow_before.issues[0].id.clone();

    let codebase_after = sample_codebase_report(false, 2);
    let dataflow_after = sample_observed_dataflow_report(0);

    let run = RunArtifact {
        artifact_schema_version: SCHEMA_VERSION,
        phase: Phase::Applied,
        goal: "split big file".into(),
        workspace_root: "/tmp/work".into(),
        workspace_identity: "rw5-one".into(),
        source_revision: Some("rev".into()),
        initial_reports: vec![],
        initial_issue_ids: vec![codebase_issue_id.clone(), dataflow_issue_id],
        initial_producers: vec!["reforge.analyze".into()],
    };
    let plan = PlanArtifact {
        artifact_schema_version: SCHEMA_VERSION,
        goal: "split big file".into(),
        selected_issue_ids: vec![codebase_issue_id.clone()],
        notes: vec![],
        changes: vec![],
        write_set: vec!["src/big.rs".into()],
        required_checks: vec![RequiredCheck {
            kind: CheckKind::Test,
            description: String::new(),
        }],
    };

    let initial = [codebase_before, dataflow_before];
    let fresh = [codebase_after, dataflow_after];

    let changes = issue_changes(&run, &plan, &initial, &fresh);
    assert_eq!(changes.resolved, vec![codebase_issue_id]);
    assert!(changes.remaining.is_empty());
    assert!(changes.new_issues.is_empty());
    assert!(changes.unknown.is_empty());

    let mut failed = Vec::new();
    evaluate_suppressions(&initial, &fresh, &mut failed);
    assert!(
        failed
            .iter()
            .any(|reason| reason.contains("codebase") && reason.contains("from 0 to 2")),
        "expected codebase suppression growth failure: {failed:?}"
    );

    let missing = missing_producers(&run, &initial, &fresh[..1]);
    assert!(
        missing.iter().any(|msg| msg.contains("dataflow")),
        "expected missing dataflow report notice: {missing:?}"
    );
}
