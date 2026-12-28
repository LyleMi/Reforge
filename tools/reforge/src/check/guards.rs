use std::collections::BTreeSet;
use std::path::Path;

use anyhow::Result;
use reforge_schema::Report;

use super::git_diff::DiffScope;
use super::hints::{CheckFinding, LocalFinding};
use super::rules::{CONFIG_TAMPERING_RULE, COVERAGE_REGRESSION_RULE, TEST_WEAKENING_RULE};

mod config_tampering;
mod test_weakening;

const ANTI_GAMING_RULE: &str = "reforge.codebase.anti_gaming";

pub(super) struct GuardContext<'a> {
    pub(super) root: &'a Path,
    pub(super) config_path: Option<&'a Path>,
    pub(super) config: &'a toml::Value,
    pub(super) scope: &'a DiffScope,
    pub(super) selected_rules: &'a [String],
    pub(super) cli_ignore_paths: &'a [String],
    pub(super) allow_config_changes: bool,
}

pub(super) struct GuardAlert<'a> {
    pub(super) rule: &'a str,
    pub(super) kind: &'a str,
    pub(super) path: &'a str,
    pub(super) line: usize,
    pub(super) message: String,
    pub(super) action: &'a str,
}

pub(super) fn evaluate_diff_guards(ctx: &GuardContext<'_>) -> Result<Vec<CheckFinding>> {
    let mut findings = Vec::new();
    if !ctx.allow_config_changes && guard_selected(ctx.selected_rules, CONFIG_TAMPERING_RULE) {
        config_tampering::evaluate_config_tampering(ctx, &mut findings);
    }
    if guard_selected(ctx.selected_rules, TEST_WEAKENING_RULE) {
        test_weakening::evaluate_test_weakening(ctx, &mut findings)?;
    }
    Ok(findings)
}

pub(super) fn evaluate_config_guard_only(ctx: &GuardContext<'_>) -> Vec<CheckFinding> {
    let mut findings = Vec::new();
    if !ctx.allow_config_changes && guard_selected(ctx.selected_rules, CONFIG_TAMPERING_RULE) {
        config_tampering::evaluate_config_tampering(ctx, &mut findings);
    }
    findings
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
    selected_rules.is_empty()
        || selected_rules
            .iter()
            .any(|rule| rule == guard_rule || rule == ANTI_GAMING_RULE)
}

fn check_suppression_growth(report: &Report, baseline: &Report, out: &mut Vec<CheckFinding>) {
    let before = baseline.suppression.evidence_count;
    let after = report.suppression.evidence_count;
    if after > before {
        out.push(guard_finding(GuardAlert {
            rule: COVERAGE_REGRESSION_RULE,
            kind: "suppression_growth",
            path: "reforge.toml",
            line: 1,
            message: format!(
                "Suppressed evidence count increased from {before} to {after} relative to baseline"
            ),
            action: "Resolve findings in source code instead of adding suppressions.",
        }));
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
                out.push(guard_finding(GuardAlert {
                    rule: COVERAGE_REGRESSION_RULE,
                    kind: "unresolved_edge_growth",
                    path: analysis,
                    line: 1,
                    message,
                    action: "Verify that code changes did not degrade static resolution behind dynamic dispatch or unresolved imports.",
                }));
            }
        }
    }
}

pub(super) fn guard_finding(alert: GuardAlert<'_>) -> CheckFinding {
    CheckFinding::local(LocalFinding {
        prefix: "guard",
        rule: alert.rule,
        family: "anti_gaming",
        title_prefix: "Anti-gaming guard",
        kind: alert.kind,
        path: alert.path,
        line: alert.line,
        message: alert.message,
        action: alert.action,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use reforge_schema::{
        AnalysisCoverage, AnalysisProvenance, CoverageLimitation, CoverageStatus, EntityRef,
        Evidence, IDENTITY_SCHEME, Issue, IssueInput, IssueKind, Producer, ReportInput,
        ReportProvenance, RuleProvenance, Subject, SuppressionSummary, Target,
    };

    fn test_provenance(
        coverage: &BTreeMap<String, AnalysisCoverage>,
        issues: &[Issue],
    ) -> ReportProvenance {
        let analyses = coverage
            .keys()
            .map(|analysis| {
                (
                    analysis.clone(),
                    AnalysisProvenance {
                        config_digest: format!("cfg7-{analysis}"),
                        policy_digest: format!("pol7-{analysis}"),
                    },
                )
            })
            .collect();
        let rules = issues
            .iter()
            .flat_map(|issue| issue.evidence.iter().map(|ev| ev.rule.clone()))
            .map(|rule| {
                (
                    rule.clone(),
                    RuleProvenance {
                        semantic_version: "1.0.0".into(),
                        evaluation_digest: format!("eval7-{rule}"),
                    },
                )
            })
            .collect();
        ReportProvenance {
            identity_scheme: IDENTITY_SCHEME.into(),
            scope_digest: "scope7-test".into(),
            analyses,
            rules,
        }
    }

    fn make_report(unresolved_edges: usize, suppressed: usize, with_issue: bool) -> Report {
        let coverage = BTreeMap::from([(
            "dataflow".into(),
            AnalysisCoverage {
                status: CoverageStatus::Partial,
                scanned_files: 1,
                languages: BTreeMap::new(),
                rules: BTreeMap::new(),
                limitations: vec![CoverageLimitation {
                    code: "unresolved_flow_edge".into(),
                    count: unresolved_edges,
                    message: "unresolved".into(),
                }],
            },
        )]);
        let issues = if with_issue {
            vec![Issue::new(IssueInput {
                kind: IssueKind::Advisory,
                analysis: "dataflow".into(),
                family: "boundary_integrity".into(),
                subject: Subject::File {
                    entity: EntityRef::new("file:src/route.ts", "src/route.ts", None),
                },
                title: "Bypass".into(),
                guidance: "Route through service".into(),
                evidence: vec![Evidence::new(
                    "reforge.dataflow.adapter_flow_bypass",
                    "bypass:route",
                    "direct access",
                )],
            })]
        } else {
            Vec::new()
        };
        let provenance = test_provenance(&coverage, &issues);
        Report::new(ReportInput {
            producer: Producer {
                name: "reforge.analyze".into(),
                version: "test".into(),
                revision: None,
            },
            target: Target {
                root: "/work".into(),
                workspace_identity: "rw5-test".into(),
                source_revision: None,
            },
            provenance,
            suppression: SuppressionSummary {
                evidence_count: suppressed,
                by_rule: BTreeMap::new(),
                unused_config_suppressions: Vec::new(),
            },
            coverage,
            issues,
        })
    }

    #[test]
    fn baseline_guards_flag_suppression_and_unresolved_edge_regressions() {
        let baseline = make_report(2, 0, true);
        let mut current = make_report(5, 1, false);
        current.baseline_comparison = Some(crate::compare_reports(&current, &baseline).unwrap());

        let findings = evaluate_baseline_guards(&current, &baseline, &[]);
        assert!(
            findings
                .iter()
                .any(|f| f.message.contains("Suppressed evidence count increased")),
            "expected suppression_growth finding: {findings:?}"
        );
        assert!(
            findings.iter().any(|f| {
                f.message.contains("unresolved_flow_edge")
                    && f.message.contains("from 2 to 5")
                    && f.message.contains("disappeared")
            }),
            "expected unresolved_edge_growth finding: {findings:?}"
        );

        // Even when no baseline issue disappeared, unresolved_* growth is flagged as coverage regression.
        let mut regressed = make_report(5, 0, true);
        regressed.baseline_comparison =
            Some(crate::compare_reports(&regressed, &baseline).unwrap());
        let regressed_findings = evaluate_baseline_guards(&regressed, &baseline, &[]);
        assert!(
            regressed_findings.iter().any(|f| {
                f.message.contains("unresolved_flow_edge")
                    && f.message.contains("from 2 to 5")
                    && f.message.contains("coverage regression")
            }),
            "expected unresolved_edge_growth even without disappeared issue: {regressed_findings:?}"
        );

        // Stable or shrinking unresolved counts must pass cleanly.
        let mut stable = make_report(2, 0, true);
        stable.baseline_comparison = Some(crate::compare_reports(&stable, &baseline).unwrap());
        let stable_findings = evaluate_baseline_guards(&stable, &baseline, &[]);
        assert!(stable_findings.is_empty(), "{stable_findings:?}");
    }
}
