use std::collections::{BTreeSet, HashMap, HashSet};

use anyhow::{Context, Result};
use reforge_schema::{BaselineState, Issue, IssueKind, Report, RuleActivation};

use super::GateArg;

pub(crate) fn baseline_policy_failure_count(report: &Report) -> usize {
    let current_policy_failures = report
        .issues
        .iter()
        .filter(|issue| issue.kind == IssueKind::Policy)
        .filter(|issue| {
            report.baseline_entry(&issue.id).is_none_or(|entry| {
                matches!(
                    entry.state,
                    BaselineState::New | BaselineState::Updated | BaselineState::Unknown
                )
            })
        })
        .count();
    let (_, missing_unknown) = report.non_present_baseline_entries();
    let absent_unknown_policy = missing_unknown
        .into_iter()
        .filter(|(_, entry)| entry.is_policy_unknown())
        .count();
    current_policy_failures + absent_unknown_policy
}

pub(super) fn gate_failures(report: &Report, gate: Option<GateArg>) -> Result<usize> {
    Ok(match gate {
        None => 0,
        Some(GateArg::All) => report
            .issues
            .iter()
            .filter(|issue| issue.kind == IssueKind::Policy)
            .count(),
        Some(GateArg::New) => {
            report
                .baseline_comparison
                .as_ref()
                .context("--gate new requires --baseline")?;
            baseline_policy_failure_count(report)
        }
    })
}

/// Explicit repository acceptance rules (and configured `rules.enforce` policy rules)
/// fail closed on zero scanned files, incomplete coverage, and baseline contract drift.
pub(super) fn selected_rule_failures(
    report: &Report,
    baseline: Option<&Report>,
    selected: &[String],
    enforced: &BTreeSet<String>,
    mode: Option<GateArg>,
) -> Vec<String> {
    if mode.is_none() || (selected.is_empty() && enforced.is_empty()) {
        return Vec::new();
    }
    let selected_rules: BTreeSet<&str> = selected.iter().map(String::as_str).collect();
    let contract_rules: BTreeSet<&str> = selected_rules
        .iter()
        .copied()
        .chain(enforced.iter().map(String::as_str))
        .collect();
    let mut failures = BTreeSet::new();
    if report.summary.scanned_files == 0 {
        failures.insert("no source files were analyzed".into());
    }
    if matches!(mode, Some(GateArg::New))
        && let Some(before) = baseline
        && report.provenance.scope_digest != before.provenance.scope_digest
    {
        failures
            .insert("scan scope or suppressions changed; review and refresh the baseline".into());
    }
    for rule in &contract_rules {
        check_rule_coverage(report, rule, &mut failures);
        if matches!(mode, Some(GateArg::New))
            && let Some(before) = baseline
        {
            check_baseline_contract(report, before, rule, &mut failures);
        }
    }
    if !selected_rules.is_empty() {
        let baseline_by_id: HashMap<&str, &Issue> = baseline
            .map(|b| b.issues.iter().map(|i| (i.id.as_str(), i)).collect())
            .unwrap_or_default();
        check_current_issues(
            report,
            baseline.is_some(),
            &baseline_by_id,
            &selected_rules,
            mode,
            &mut failures,
        );
        if matches!(mode, Some(GateArg::New))
            && let Some(before) = baseline
        {
            check_absent_unknown(report, before, &selected_rules, &mut failures);
        }
    }
    failures.into_iter().collect()
}

fn check_current_issues(
    report: &Report,
    has_baseline: bool,
    baseline_by_id: &HashMap<&str, &Issue>,
    rules: &BTreeSet<&str>,
    mode: Option<GateArg>,
    failures: &mut BTreeSet<String>,
) {
    for issue in &report.issues {
        if issue.kind == IssueKind::Policy || !is_selected(issue, rules) {
            continue;
        }
        match mode {
            Some(GateArg::All) => {
                failures.insert(format!("{}: {}", issue.id, issue.title));
            }
            Some(GateArg::New) => {
                if let Some(reason) = has_baseline
                    .then(|| report.unknown_baseline_reason(&issue.id))
                    .flatten()
                {
                    failures.insert(format!("{}: baseline state unknown ({reason})", issue.id));
                } else if selected_issue_changed(
                    issue,
                    baseline_by_id.get(issue.id.as_str()).copied(),
                    rules,
                ) {
                    failures.insert(format!("{}: {}", issue.id, issue.title));
                }
            }
            None => {}
        }
    }
}

fn selected_issue_changed(issue: &Issue, previous: Option<&Issue>, rules: &BTreeSet<&str>) -> bool {
    let Some(previous) = previous else {
        return true;
    };
    let fingerprint = |item: &Issue| {
        let mut selected = item.clone();
        selected
            .evidence
            .retain(|ev| rules.contains(ev.rule.as_str()));
        reforge_schema::content_fingerprint(&selected)
    };
    fingerprint(issue) != fingerprint(previous)
}

fn is_selected(issue: &Issue, rules: &BTreeSet<&str>) -> bool {
    issue
        .evidence
        .iter()
        .any(|ev| rules.contains(ev.rule.as_str()))
}

fn check_rule_coverage(report: &Report, rule: &str, failures: &mut BTreeSet<String>) {
    match report.rule_execution(rule).map(|(_, exec)| exec) {
        None => {
            failures.insert(format!("{rule}: rule was not evaluated"));
        }
        Some(r)
            if matches!(
                r.enabled_source,
                RuleActivation::Disabled | RuleActivation::Internal
            ) =>
        {
            failures.insert(format!(
                "{rule}: explicitly enable this rule in rules.enable"
            ));
        }
        Some(r) => {
            if !r.has_complete_gate_coverage() {
                failures.insert(format!("{rule}: incomplete coverage ({:?})", r.status));
            }
        }
    }
}

fn check_baseline_contract(
    report: &Report,
    baseline: &Report,
    rule: &str,
    failures: &mut BTreeSet<String>,
) {
    if !report.provenance.rules.contains_key(rule)
        || report.provenance.rules.get(rule) != baseline.provenance.rules.get(rule)
    {
        failures.insert(format!("{rule}: rule configuration or semantics changed"));
    }
    let analysis = report
        .rule_execution(rule)
        .or_else(|| baseline.rule_execution(rule))
        .map(|(analysis, _)| analysis)
        .or_else(|| reforge_engine::api::analysis_for_rule(rule))
        .unwrap_or_else(|| rule.split('.').nth(1).unwrap_or_default());
    if !report.provenance.analyses.contains_key(analysis)
        || !baseline.provenance.analyses.contains_key(analysis)
    {
        failures.insert(format!("{rule}: analysis was not evaluated"));
    }
    let mut base_failures = BTreeSet::new();
    check_rule_coverage(baseline, rule, &mut base_failures);
    failures.extend(base_failures.into_iter().map(|f| format!("baseline {f}")));
}

fn check_absent_unknown(
    report: &Report,
    baseline: &Report,
    rules: &BTreeSet<&str>,
    failures: &mut BTreeSet<String>,
) {
    let (_, missing_unknown) = report.non_present_baseline_entries();
    let missing_unknown_ids: HashSet<&str> =
        missing_unknown.into_iter().map(|(id, _)| id).collect();
    if missing_unknown_ids.is_empty() {
        return;
    }
    for issue in &baseline.issues {
        if issue.kind != IssueKind::Policy
            && is_selected(issue, rules)
            && missing_unknown_ids.contains(issue.id.as_str())
        {
            failures.insert(format!(
                "{}: absent baseline issue remains unknown",
                issue.id
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::tests::test_report;
    use reforge_schema::{
        BaselineComparison, BaselineEntry, EntityRef, Evidence, IssueInput, Subject,
    };

    const COMPLEX_RULE: &str = "reforge.codebase.complex_function";

    fn gate_fixture(state: BaselineState, reason: Option<&str>) -> (Report, Report) {
        let issue = Issue::new(IssueInput {
            kind: IssueKind::Advisory,
            analysis: "codebase".into(),
            family: "reforge.codebase.function_readability".into(),
            subject: Subject::Symbol {
                entity: EntityRef::new("symbol", "src/lib.rs", Some("work".into())),
            },
            title: "Complex function".into(),
            guidance: "Simplify".into(),
            evidence: vec![Evidence::new(
                COMPLEX_RULE,
                "complex:src/lib.rs:work",
                "too complex",
            )],
        });
        let issue_id = issue.id.clone();
        let baseline = test_report(vec![issue]);
        let mut current = baseline.clone();
        current.baseline_comparison = Some(BaselineComparison {
            issues: BTreeMap::from([(
                issue_id,
                BaselineEntry {
                    state,
                    reason: reason.map(Into::into),
                },
            )]),
        });
        (current, baseline)
    }

    fn gate_new_failures(current: &Report, baseline: &Report) -> Vec<String> {
        selected_rule_failures(
            current,
            Some(baseline),
            &[COMPLEX_RULE.into()],
            &BTreeSet::new(),
            Some(GateArg::New),
        )
    }

    #[test]
    fn gate_new_fails_closed_on_unknown_state_and_contract_drift_while_isolating_unrelated_config()
    {
        let (unknown, base) = gate_fixture(BaselineState::Unknown, Some("rule_evaluation_changed"));
        assert!(
            gate_new_failures(&unknown, &base)
                .iter()
                .any(|f| f.contains("baseline state unknown"))
        );

        let (mut current, baseline) = gate_fixture(BaselineState::Unchanged, None);
        current
            .provenance
            .analyses
            .get_mut("codebase")
            .unwrap()
            .config_digest = "unrelated".into();
        current.baseline_comparison = Some(current.compare_to(&baseline).unwrap());
        assert!(gate_new_failures(&current, &baseline).is_empty());

        current
            .provenance
            .rules
            .get_mut(COMPLEX_RULE)
            .unwrap()
            .evaluation_digest = "changed".into();
        current.baseline_comparison = Some(current.compare_to(&baseline).unwrap());
        assert!(
            gate_new_failures(&current, &baseline)
                .iter()
                .any(|f| f.contains("rule configuration or semantics changed"))
        );

        let (mut missing_cur, mut missing_base) = gate_fixture(BaselineState::Unchanged, None);
        missing_base.provenance.analyses.remove("codebase");
        assert!(
            gate_new_failures(&missing_cur, &missing_base)
                .iter()
                .any(|f| f.contains("analysis was not evaluated"))
        );
        missing_cur.provenance.rules.remove(COMPLEX_RULE);
        missing_base.provenance.rules.remove(COMPLEX_RULE);
        assert!(
            gate_new_failures(&missing_cur, &missing_base)
                .iter()
                .any(|f| f.contains("rule configuration or semantics changed"))
        );
    }
}
