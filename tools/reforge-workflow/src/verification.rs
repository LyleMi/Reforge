use std::collections::{BTreeMap, BTreeSet};

use reforge_schema::{AnalysisCoverage, Report};

use crate::{PlanArtifact, RunArtifact, VerificationOutcome};

pub(crate) struct IssueChanges {
    pub resolved: Vec<String>,
    pub remaining: Vec<String>,
    pub new_issues: Vec<String>,
    pub unknown: Vec<String>,
}

pub(crate) fn issue_changes(
    run: &RunArtifact,
    plan: &PlanArtifact,
    baselines: &[Report],
    fresh: &[Report],
) -> IssueChanges {
    let initial = run
        .initial_issue_ids
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    let selected = plan
        .selected_issue_ids
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    let fresh_by_producer = fresh
        .iter()
        .map(|report| (report.producer.name.as_str(), report))
        .collect::<BTreeMap<_, _>>();
    let mut states = BTreeMap::new();
    for baseline in baselines {
        let Some(current) = fresh_by_producer.get(baseline.producer.name.as_str()) else {
            continue;
        };
        if current.validate_baseline(baseline).is_ok() {
            states.extend(current.compare_to(baseline).issues);
        }
    }
    let current = fresh
        .iter()
        .flat_map(|report| report.issues.iter().map(|issue| issue.id.clone()))
        .collect::<BTreeSet<_>>();
    let unknown = states
        .iter()
        .filter(|(_, entry)| entry.state == reforge_schema::BaselineState::Unknown)
        .map(|(id, _)| id.clone())
        .collect::<BTreeSet<_>>();
    IssueChanges {
        remaining: selected
            .intersection(&current)
            .filter(|id| !unknown.contains(*id))
            .cloned()
            .collect(),
        resolved: selected
            .iter()
            .filter(|id| {
                states
                    .get(*id)
                    .is_some_and(|entry| entry.state == reforge_schema::BaselineState::Absent)
            })
            .cloned()
            .collect(),
        new_issues: current
            .difference(&initial)
            .filter(|id| !unknown.contains(*id))
            .cloned()
            .collect(),
        unknown: unknown.into_iter().collect(),
    }
}

pub(crate) fn missing_producers(run: &RunArtifact, fresh: &[Report]) -> Vec<String> {
    let available = fresh
        .iter()
        .map(|report| report.producer.name.as_str())
        .collect::<BTreeSet<_>>();
    run.initial_producers
        .iter()
        .filter(|producer| !available.contains(producer.as_str()))
        .map(|producer| format!("verification report from producer {producer} is missing"))
        .collect()
}

pub(crate) fn outcome(
    mut failed: Vec<String>,
    needs_input: Vec<String>,
) -> (VerificationOutcome, Vec<String>) {
    if !failed.is_empty() {
        failed.extend(needs_input);
        (VerificationOutcome::Failed, failed)
    } else if !needs_input.is_empty() {
        (VerificationOutcome::NeedsInput, needs_input)
    } else {
        (VerificationOutcome::Pass, Vec::new())
    }
}

pub(crate) fn evaluate_suppressions(
    initial: &[Report],
    fresh: &[Report],
    failed: &mut Vec<String>,
) {
    let fresh_by_producer: BTreeMap<&str, usize> = fresh
        .iter()
        .map(|report| {
            (
                report.producer.name.as_str(),
                report.suppression.evidence_count,
            )
        })
        .collect();
    for baseline in initial {
        let producer = baseline.producer.name.as_str();
        let before = baseline.suppression.evidence_count;
        if let Some(&after) = fresh_by_producer.get(producer)
            && after > before
        {
            failed.push(format!(
                "suppressed evidence count for {producer} increased from {before} to {after}"
            ));
        }
    }
}

pub(crate) fn evaluate_coverage(
    initial: &[Report],
    fresh: &[Report],
    plan: &PlanArtifact,
    failed: &mut Vec<String>,
    needs_input: &mut Vec<String>,
) {
    let initial_map = coverage_by_producer(initial);
    let fresh_map = coverage_by_producer(fresh);
    let selected_coverage = initial
        .iter()
        .flat_map(|report| {
            report
                .issues
                .iter()
                .filter(|issue| plan.selected_issue_ids.contains(&issue.id))
                .map(|issue| (report.producer.name.as_str(), issue.analysis.as_str()))
        })
        .collect::<BTreeSet<_>>();
    for ((producer, analysis), before) in initial_map {
        if !selected_coverage.contains(&(producer, analysis)) {
            continue;
        }
        let Some(after) = fresh_map
            .get(&(producer, analysis))
            .copied()
            .filter(|after| after.status.is_observable())
        else {
            needs_input.push(format!("coverage for {analysis} is not observable"));
            continue;
        };
        if after.status.rank() < before.status.rank() {
            failed.push(format!(
                "coverage for {} degraded from {:?} to {:?}",
                analysis, before.status, after.status
            ));
        }
        check_unresolved_regressions(analysis, before, after, failed);
    }
}

fn check_unresolved_regressions(
    analysis: &str,
    before: &AnalysisCoverage,
    after: &AnalysisCoverage,
    failed: &mut Vec<String>,
) {
    let before_counts = before.unresolved_limitation_counts();
    let after_counts = after.unresolved_limitation_counts();
    for (code, after_count) in after_counts {
        let before_count = before_counts.get(&code).copied().unwrap_or(0);
        if after_count > before_count {
            failed.push(format!(
                "unresolved coverage limitation `{code}` for {analysis} increased from {before_count} to {after_count}"
            ));
        }
    }
}

fn coverage_by_producer(reports: &[Report]) -> BTreeMap<(&str, &str), &AnalysisCoverage> {
    reports
        .iter()
        .flat_map(|report| {
            report.coverage.iter().map(move |(analysis, coverage)| {
                ((report.producer.name.as_str(), analysis.as_str()), coverage)
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CheckKind, RequiredCheck, SCHEMA_VERSION};
    use reforge_schema::{
        CoverageLimitation, CoverageStatus, EntityRef, Evidence, Issue, IssueInput, IssueKind,
        Producer, ReportInput, Subject, SuppressionSummary, Target, default_provenance,
    };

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
        let issues = vec![issue];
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
                by_rule: BTreeMap::new(),
            },
            coverage,
            issues,
        })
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
}
