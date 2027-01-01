use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result};
use reforge_schema::{
    AnalysisCoverage, BaselineComparison, Issue, IssueKind, Location, Subject, load_report_str,
};

use super::{
    SummaryCommand, append_coverage_table, append_findings_table,
    append_stale_suppressions_section, append_suppression_bullets, format_coverage_row,
    format_language_list, md_cell, md_code_cell, status_label,
};

pub(super) fn render_analyze_summary(
    raw_json: &str,
    cmd: &SummaryCommand,
) -> Result<(usize, String)> {
    let report =
        load_report_str(raw_json).context("input JSON is not a valid `reforge analyze` report")?;
    let findings_count = report.summary.issue_count;
    let advisory_cnt = report
        .issues
        .iter()
        .filter(|i| i.kind == IssueKind::Advisory)
        .count();
    let policy_cnt = report
        .issues
        .iter()
        .filter(|i| i.kind == IssueKind::Policy)
        .count();
    let active_policy_failures = if report.baseline_comparison.is_some() {
        crate::gate::baseline_policy_failure_count(&report)
    } else {
        policy_cnt
    };
    let exit_code = cmd
        .exit_code
        .unwrap_or(i32::from(active_policy_failures > 0));
    let report_failed = cmd.advisory && active_policy_failures > 0;
    let analysis_label = cmd.analysis.clone().unwrap_or_else(|| {
        if report.coverage.is_empty() {
            "none".into()
        } else {
            report
                .coverage
                .keys()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        }
    });

    let mut lines = vec![
        "## Reforge (`analyze`)".into(),
        String::new(),
        format!(
            "- **Status:** `{}`",
            status_label(exit_code, report_failed, cmd.advisory)
        ),
        format!("- **Exit code:** `{exit_code}`"),
        format!("- **Schema version:** `{}`", report.schema_version),
        format!("- **Analysis:** `{}`", md_code_cell(&analysis_label)),
        format!("- **Scanned files:** `{}`", report.summary.scanned_files),
        format!(
            "- **Findings (Issues):** `{findings_count}` (`{advisory_cnt}` advisory, `{policy_cnt}` policy)"
        ),
    ];
    append_suppression_bullets(&mut lines, Some(&report.suppression));
    append_baseline_summary(&mut lines, report.baseline_comparison.as_ref());
    lines.push(String::new());

    append_analyze_coverage_table(&mut lines, &report.coverage);
    append_stale_suppressions_section(&mut lines, Some(&report.suppression));
    append_analyze_findings_table(&mut lines, &report.issues);

    lines.extend([
        "### Generated reports".into(),
        String::new(),
        format!(
            "- JSON: `{}`",
            md_code_cell(&cmd.input.display().to_string())
        ),
    ]);
    if let Some(sarif) = &cmd.sarif_file {
        lines.push(format!(
            "- SARIF: `{}`",
            md_code_cell(&sarif.display().to_string())
        ));
    }
    lines.push(String::new());

    Ok((findings_count, format!("{}\n", lines.join("\n"))))
}

fn append_baseline_summary(lines: &mut Vec<String>, cmp: Option<&BaselineComparison>) {
    let Some(cmp) = cmp else {
        return;
    };
    let mut counts = BTreeMap::<&str, usize>::new();
    for entry in cmp.issues.values() {
        *counts.entry(entry.state.as_str()).or_insert(0) += 1;
    }
    if !counts.is_empty() {
        let summary = counts
            .into_iter()
            .map(|(state, count)| format!("`{count}` {state}"))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!("- **Baseline comparison:** {summary}"));
    }
}

fn append_analyze_coverage_table(
    lines: &mut Vec<String>,
    coverage: &BTreeMap<String, AnalysisCoverage>,
) {
    let rows = coverage.iter().map(|(name, cov)| {
        let languages = format_language_list(&cov.languages, |l, lc| {
            format!(
                "`{}` ({}, {})",
                md_code_cell(l),
                md_cell(lc.status.as_str()),
                lc.files
            )
        });
        let limitations = cov.aggregate_limitations();
        format_coverage_row(
            name,
            cov.status.as_str(),
            cov.scanned_files,
            &languages,
            &limitations,
        )
    });
    append_coverage_table(lines, rows, None);
}

fn append_analyze_findings_table(lines: &mut Vec<String>, issues: &[Issue]) {
    append_findings_table(
        lines,
        issues,
        "| Rule | Kind | Location | Message |",
        "| --- | --- | --- | --- |",
        |issue| {
            let rules: BTreeSet<&str> = issue
                .evidence
                .iter()
                .filter(|ev| !ev.rule.is_empty())
                .map(|ev| ev.rule.as_str())
                .collect();
            let rule_str = if rules.is_empty() {
                if issue.family.is_empty() {
                    "-"
                } else {
                    &issue.family
                }
                .to_string()
            } else {
                rules.into_iter().collect::<Vec<_>>().join(", ")
            };
            let msg = if !issue.title.is_empty() {
                issue.title.as_str()
            } else {
                issue.evidence.first().map_or("", |ev| ev.message.as_str())
            };
            format!(
                "| `{}` | `{}` | `{}` | {} |",
                md_code_cell(&rule_str),
                md_code_cell(issue.kind.as_str()),
                md_code_cell(&issue_location(issue)),
                md_cell(msg)
            )
        },
    );
}

fn issue_location(issue: &Issue) -> String {
    if let Some(loc) = issue.evidence.iter().find_map(|ev| ev.locations.first()) {
        return Location::display(loc);
    }
    match &issue.subject {
        Subject::Repository => "repository".into(),
        Subject::Directory { entity } | Subject::File { entity } | Subject::Symbol { entity } => {
            entity.path.clone()
        }
        Subject::Group { members } => match members.first() {
            Some(first) if members.len() > 1 => format!("{} (+{})", first.path, members.len() - 1),
            Some(first) => first.path.clone(),
            None => "-".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use reforge_schema::{
        BaselineEntry, BaselineState, EntityRef, Evidence, IssueInput, RuleActivation,
    };

    use super::*;
    use crate::summary::{SummaryMode, test_summary_cmd};
    use crate::tests::{test_report, test_report_with_activation};

    fn test_cmd(exit_code: Option<i32>, advisory: bool) -> SummaryCommand {
        test_summary_cmd(SummaryMode::Analyze, exit_code, advisory)
    }

    #[test]
    fn renders_distinct_rules_and_handles_policy_baseline_states() {
        let issue = Issue::new(IssueInput {
            kind: IssueKind::Policy,
            analysis: "codebase".into(),
            family: "reforge.codebase.function_readability".into(),
            subject: Subject::Symbol {
                entity: EntityRef::new("symbol", "src/app.rs", Some("work".into())),
            },
            title: "Refactor work".into(),
            guidance: "Split.".into(),
            evidence: vec![
                Evidence::new("reforge.codebase.long_function", "long", "long"),
                Evidence::new("reforge.codebase.complex_function", "complex", "complex"),
                Evidence::new("reforge.codebase.long_function", "dup", "dup"),
            ],
        });
        let report = test_report_with_activation(vec![issue], RuleActivation::Enforce);
        let (count, md) = render_analyze_summary(
            &serde_json::to_string(&report).unwrap(),
            &test_cmd(None, false),
        )
        .unwrap();
        assert_eq!(count, 1);
        assert!(md.contains("- **Status:** `FAIL`") && md.contains("- **Exit code:** `1`"));
        assert!(md.contains("`reforge.codebase.complex_function, reforge.codebase.long_function`"));

        let mut unchanged = report.clone();
        unchanged.baseline_comparison = Some(unchanged.compare_to(&report).unwrap());
        let u_json = serde_json::to_string(&unchanged).unwrap();
        assert!(
            render_analyze_summary(&u_json, &test_cmd(Some(0), true))
                .unwrap()
                .1
                .contains("- **Status:** `PASS`")
        );
        assert!(
            render_analyze_summary(&u_json, &test_cmd(None, false))
                .unwrap()
                .1
                .contains("- **Exit code:** `0`")
        );

        let mut absent = test_report(Vec::new());
        absent.baseline_comparison = Some(BaselineComparison {
            issues: BTreeMap::from([(
                report.issues[0].id.clone(),
                BaselineEntry {
                    state: BaselineState::Unknown,
                    reason: Some("policy_issue:coverage_changed".into()),
                },
            )]),
        });
        assert!(
            render_analyze_summary(
                &serde_json::to_string(&absent).unwrap(),
                &test_cmd(None, false)
            )
            .unwrap()
            .1
            .contains("- **Status:** `FAIL`")
        );
    }
}
