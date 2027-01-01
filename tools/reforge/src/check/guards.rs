use std::collections::BTreeSet;
use std::path::Path;

use anyhow::Result;
use reforge_engine::api::Config;
use reforge_schema::Report;

use super::git_diff::DiffScope;
use super::hints::{CheckFinding, LocalFinding};
use super::rules::{
    ANTI_GAMING_FAMILY, ANTI_GAMING_RULE, CONFIG_TAMPERING_RULE, COVERAGE_REGRESSION_RULE,
    TEST_WEAKENING_RULE, local_rule_selected,
};

mod config_tampering;
mod test_weakening;

pub(super) struct GuardContext<'a> {
    pub(super) root: &'a Path,
    pub(super) config_path: Option<&'a Path>,
    pub(super) config: &'a Config,
    pub(super) scope: &'a DiffScope,
    pub(super) selected_rules: &'a [String],
    pub(super) allow_config_changes: bool,
}

pub(super) fn evaluate_diff_guards(ctx: &GuardContext<'_>) -> Result<Vec<CheckFinding>> {
    let mut findings = Vec::new();
    if !ctx.allow_config_changes && guard_selected(ctx.selected_rules, CONFIG_TAMPERING_RULE) {
        config_tampering::evaluate_config_tampering(ctx, &mut findings)?;
    }
    if guard_selected(ctx.selected_rules, TEST_WEAKENING_RULE) {
        test_weakening::evaluate_test_weakening(ctx, &mut findings)?;
    }
    Ok(findings)
}

pub(super) fn evaluate_config_guard_only(ctx: &GuardContext<'_>) -> Result<Vec<CheckFinding>> {
    let mut findings = Vec::new();
    if !ctx.allow_config_changes && guard_selected(ctx.selected_rules, CONFIG_TAMPERING_RULE) {
        config_tampering::evaluate_config_tampering(ctx, &mut findings)?;
    }
    Ok(findings)
}

pub(super) fn evaluate_baseline_guards(
    report: &Report,
    baseline: &Report,
    selected_rules: &[String],
) -> Vec<CheckFinding> {
    if !guard_selected(selected_rules, COVERAGE_REGRESSION_RULE) {
        return Vec::new();
    }
    let mut findings = Vec::new();
    check_suppression_growth(report, baseline, &mut findings);
    check_unresolved_limitation_growth(report, baseline, &mut findings);
    findings
}

fn guard_selected(selected_rules: &[String], guard_rule: &str) -> bool {
    local_rule_selected(selected_rules, guard_rule, ANTI_GAMING_RULE)
}

fn check_suppression_growth(report: &Report, baseline: &Report, out: &mut Vec<CheckFinding>) {
    let before = baseline.suppression.evidence_count;
    let after = report.suppression.evidence_count;
    if after > before {
        out.push(repo_guard_finding(
            COVERAGE_REGRESSION_RULE,
            "suppression_growth",
            None,
            format!(
                "Suppressed evidence count increased from {before} to {after} relative to baseline"
            ),
            "Resolve findings in source code instead of adding suppressions.",
        ));
    }
}

fn check_unresolved_limitation_growth(
    report: &Report,
    baseline: &Report,
    out: &mut Vec<CheckFinding>,
) {
    let current_ids: BTreeSet<&str> = report
        .issues
        .iter()
        .map(|issue| issue.id.as_str())
        .collect();
    let disappeared_analyses: BTreeSet<&str> = baseline
        .issues
        .iter()
        .filter(|issue| !current_ids.contains(issue.id.as_str()))
        .map(|issue| issue.analysis.as_str())
        .collect();

    for (analysis, after_cov) in &report.coverage {
        let Some(before_cov) = baseline.coverage.get(analysis) else {
            continue;
        };
        let had_disappeared = disappeared_analyses.contains(analysis.as_str());
        let before_counts = before_cov.unresolved_limitation_counts();
        let after_counts = after_cov.unresolved_limitation_counts();
        for (code, after) in after_counts {
            let before = before_counts.get(&code).copied().unwrap_or(0);
            if after > before {
                let message = if had_disappeared {
                    format!(
                        "Analysis `{analysis}` limitation `{code}` increased from {before} to {after} while baseline issue(s) disappeared"
                    )
                } else {
                    format!(
                        "Analysis `{analysis}` limitation `{code}` increased from {before} to {after} relative to baseline (coverage regression)"
                    )
                };
                out.push(repo_guard_finding(
                    COVERAGE_REGRESSION_RULE,
                    "unresolved_edge_growth",
                    Some(&format!("{analysis}:{code}")),
                    message,
                    "Verify that code changes did not degrade static resolution behind dynamic dispatch or unresolved imports.",
                ));
            }
        }
    }
}

fn repo_guard_finding(
    rule: &str,
    kind: &str,
    scope_id: Option<&str>,
    message: String,
    action: &str,
) -> CheckFinding {
    let mut finding = CheckFinding::local(LocalFinding {
        prefix: "guard",
        rule,
        family: ANTI_GAMING_FAMILY,
        title_prefix: "Anti-gaming guard",
        kind,
        path: None,
        line: None,
        message,
        action,
    });
    if let Some(scope_id) = scope_id {
        finding.issue_id = format!("guard:{kind}:{scope_id}");
    }
    finding
}

pub(super) fn guard_finding(
    rule: &str,
    kind: &str,
    path: &str,
    line: usize,
    message: String,
    action: &str,
) -> CheckFinding {
    CheckFinding::local(LocalFinding {
        prefix: "guard",
        rule,
        family: ANTI_GAMING_FAMILY,
        title_prefix: "Anti-gaming guard",
        kind,
        path: Some(path),
        line: Some(line),
        message,
        action,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::test_report;
    use reforge_schema::{
        CoverageLimitation, CoverageStatus, EntityRef, Evidence, Issue, IssueInput, IssueKind,
        Subject,
    };

    fn make_report(unresolved_edges: usize, suppressed: usize, with_issue: bool) -> Report {
        let issues = if with_issue {
            vec![Issue::new(IssueInput {
                kind: IssueKind::Advisory,
                analysis: "codebase".into(),
                family: "boundary_integrity".into(),
                subject: Subject::File {
                    entity: EntityRef::new("file:src/route.ts", "src/route.ts", None),
                },
                title: "Bypass".into(),
                guidance: "Route through service".into(),
                evidence: vec![Evidence::new(
                    "reforge.codebase.adapter_boundary_bypass",
                    "bypass:route",
                    "direct access",
                )],
            })]
        } else {
            Vec::new()
        };
        let mut report = test_report(issues);
        report.suppression.evidence_count = suppressed;
        let cov = report.coverage.get_mut("codebase").unwrap();
        cov.status = CoverageStatus::Partial;
        cov.limitations.push(CoverageLimitation {
            code: "unresolved_dependency_edge".into(),
            count: unresolved_edges,
            message: "unresolved".into(),
        });
        report
    }

    #[test]
    fn baseline_guards_flag_suppression_and_unresolved_edge_regressions() {
        let baseline = make_report(2, 0, true);
        let mut current = make_report(5, 1, false);
        current.baseline_comparison = Some(current.compare_to(&baseline).unwrap());

        let findings = evaluate_baseline_guards(&current, &baseline, &[]);
        let supp = findings
            .iter()
            .find(|f| f.message.contains("Suppressed evidence count increased"))
            .expect("expected suppression_growth finding");
        assert!(
            supp.changed_locations.is_empty(),
            "suppression_growth must not fabricate a bogus file location: {supp:?}"
        );
        let unresolved = findings
            .iter()
            .find(|f| {
                f.message.contains("unresolved_dependency_edge")
                    && f.message.contains("from 2 to 5")
                    && f.message.contains("disappeared")
            })
            .expect("expected unresolved_edge_growth finding");
        assert!(
            unresolved.changed_locations.is_empty(),
            "unresolved_edge_growth must not fabricate a bogus `codebase:1` location: {unresolved:?}"
        );
        assert_eq!(
            unresolved.issue_id,
            "guard:unresolved_edge_growth:codebase:unresolved_dependency_edge"
        );

        // Even when no baseline issue disappeared, unresolved_* growth is flagged as coverage regression.
        let mut regressed = make_report(5, 0, true);
        regressed.baseline_comparison = Some(regressed.compare_to(&baseline).unwrap());
        let regressed_findings = evaluate_baseline_guards(&regressed, &baseline, &[]);
        assert!(
            regressed_findings.iter().any(|f| {
                f.message.contains("unresolved_dependency_edge")
                    && f.message.contains("from 2 to 5")
                    && f.message.contains("coverage regression")
            }),
            "expected unresolved_edge_growth even without disappeared issue: {regressed_findings:?}"
        );

        // Stable or shrinking unresolved counts must pass cleanly.
        let mut stable = make_report(2, 0, true);
        stable.baseline_comparison = Some(stable.compare_to(&baseline).unwrap());
        let stable_findings = evaluate_baseline_guards(&stable, &baseline, &[]);
        assert!(stable_findings.is_empty(), "{stable_findings:?}");
    }

    #[test]
    fn guard_selected_expands_reforge_and_check_wildcards() {
        for selector in ["reforge.*", "reforge.check.*"] {
            let rules = vec![selector.to_string()];
            assert!(guard_selected(&rules, CONFIG_TAMPERING_RULE), "{selector}");
            assert!(guard_selected(&rules, TEST_WEAKENING_RULE), "{selector}");
            assert!(
                guard_selected(&rules, COVERAGE_REGRESSION_RULE),
                "{selector}"
            );
        }
        let unrelated = vec!["reforge.codebase.large_file".to_string()];
        assert!(!guard_selected(&unrelated, CONFIG_TAMPERING_RULE));
        assert!(!guard_selected(&unrelated, TEST_WEAKENING_RULE));
    }
}
