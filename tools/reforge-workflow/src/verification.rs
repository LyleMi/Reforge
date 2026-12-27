use std::collections::{BTreeMap, BTreeSet};

use reforge_schema::{AnalysisCoverage, Report};

use crate::{PlanArtifact, RunArtifact, VerificationOutcome};

pub(crate) struct IssueChanges {
    pub resolved: Vec<String>,
    pub remaining: Vec<String>,
    pub new_issues: Vec<String>,
    pub unknown: Vec<String>,
}

fn report_analyses_key(report: &Report) -> String {
    report
        .coverage
        .keys()
        .cloned()
        .collect::<Vec<_>>()
        .join("+")
}

fn report_key(report: &Report) -> (String, String) {
    (report.producer.name.clone(), report_analyses_key(report))
}

fn find_matching_fresh<'a>(
    baseline: &Report,
    fresh_by_key: &BTreeMap<(String, String), &'a Report>,
    fresh: &'a [Report],
) -> Option<&'a Report> {
    let key = report_key(baseline);
    if let Some(report) = fresh_by_key.get(&key) {
        return Some(*report);
    }
    fresh.iter().find(|candidate| {
        candidate.producer.name == baseline.producer.name
            && baseline
                .coverage
                .keys()
                .all(|analysis| candidate.coverage.contains_key(analysis))
    })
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
    let fresh_by_key = fresh
        .iter()
        .map(|report| (report_key(report), report))
        .collect::<BTreeMap<_, _>>();
    let mut states = BTreeMap::new();
    for baseline in baselines {
        let Some(current) = find_matching_fresh(baseline, &fresh_by_key, fresh) else {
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

pub(crate) fn missing_producers(
    run: &RunArtifact,
    initial: &[Report],
    fresh: &[Report],
) -> Vec<String> {
    let available_producers = fresh
        .iter()
        .map(|report| report.producer.name.as_str())
        .collect::<BTreeSet<_>>();
    let mut missing: Vec<String> = run
        .initial_producers
        .iter()
        .filter(|producer| !available_producers.contains(producer.as_str()))
        .map(|producer| format!("verification report from producer {producer} is missing"))
        .collect();

    let available_analyses = producer_analysis_pairs(fresh);
    for (producer, analysis) in producer_analysis_pairs(initial) {
        if available_producers.contains(producer)
            && !available_analyses.contains(&(producer, analysis))
        {
            missing.push(format!(
                "verification report from producer {producer} for analysis {analysis} is missing"
            ));
        }
    }
    missing
}

fn producer_analysis_pairs(reports: &[Report]) -> BTreeSet<(&str, &str)> {
    reports
        .iter()
        .flat_map(|report| {
            report
                .coverage
                .keys()
                .map(move |analysis| (report.producer.name.as_str(), analysis.as_str()))
        })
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
    let fresh_by_key: BTreeMap<(String, String), usize> = fresh
        .iter()
        .map(|report| (report_key(report), report.suppression.evidence_count))
        .collect();
    for baseline in initial {
        let key = report_key(baseline);
        let before = baseline.suppression.evidence_count;
        if let Some(&after) = fresh_by_key.get(&key)
            && after > before
        {
            failed.push(format!(
                "suppressed evidence count for {} ({}) increased from {before} to {after}",
                key.0, key.1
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
    let initial_map = coverage_by_report_key(initial);
    let fresh_map = coverage_by_report_key(fresh);
    let fresh_by_producer_analysis = fresh
        .iter()
        .flat_map(|report| {
            report.coverage.iter().map(move |(analysis, coverage)| {
                ((report.producer.name.as_str(), analysis.as_str()), coverage)
            })
        })
        .collect::<BTreeMap<_, _>>();
    let selected_coverage = initial
        .iter()
        .flat_map(|report| {
            let key = report_key(report);
            report
                .issues
                .iter()
                .filter(|issue| plan.selected_issue_ids.contains(&issue.id))
                .map(move |issue| (key.clone(), issue.analysis.clone()))
        })
        .collect::<BTreeSet<_>>();
    for ((key, analysis), before) in initial_map {
        if !selected_coverage.contains(&(key.clone(), analysis.clone())) {
            continue;
        }
        let Some(after) = fresh_map
            .get(&(key.clone(), analysis.clone()))
            .or_else(|| fresh_by_producer_analysis.get(&(key.0.as_str(), analysis.as_str())))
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
        check_unresolved_regressions(&analysis, before, after, failed);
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

fn coverage_by_report_key(
    reports: &[Report],
) -> BTreeMap<((String, String), String), &AnalysisCoverage> {
    reports
        .iter()
        .flat_map(|report| {
            let key = report_key(report);
            report
                .coverage
                .iter()
                .map(move |(analysis, coverage)| ((key.clone(), analysis.clone()), coverage))
        })
        .collect()
}

#[cfg(test)]
#[path = "verification_tests.rs"]
mod tests;
