use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result};
use reforge_schema::{
    AnalysisCoverage, BaselineComparison, Issue, IssueKind, Location, Subject, load_report_str,
};

use super::{
    MAX_TABLE_ITEMS, SummaryCommand, append_stale_suppressions_section, append_suppression_bullets,
    format_limitation_map, md_cell, md_code_cell, merge_limitation_counts, status_label,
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
    let active_policy_failures = report
        .baseline_comparison
        .as_ref()
        .map_or(policy_cnt, |cmp| {
            crate::baseline_policy_failure_count(&report, cmp)
        });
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
    if coverage.is_empty() {
        return;
    }
    lines.extend([
        "### Coverage receipts".into(),
        String::new(),
        "| Analysis | Status | Scanned files | Languages | Limitations |".into(),
        "| --- | --- | --- | --- | --- |".into(),
    ]);
    for (name, cov) in coverage {
        let mut lims = BTreeMap::new();
        merge_limitation_counts(&mut lims, &cov.aggregate_limitations());
        let langs = if cov.languages.is_empty() {
            "none".into()
        } else {
            cov.languages
                .iter()
                .map(|(l, lc)| {
                    format!(
                        "`{}` ({}, {})",
                        md_code_cell(l),
                        md_cell(lc.status.as_str()),
                        lc.files
                    )
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        lines.push(format!(
            "| `{}` | `{}` | {} | {} | {} |",
            md_code_cell(name),
            md_code_cell(cov.status.as_str()),
            cov.scanned_files,
            langs,
            format_limitation_map(&lims)
        ));
    }
    lines.push(String::new());
}

fn append_analyze_findings_table(lines: &mut Vec<String>, issues: &[Issue]) {
    if issues.is_empty() {
        return;
    }
    lines.extend([
        "### Top findings".into(),
        String::new(),
        "| Rule | Kind | Location | Message |".into(),
        "| --- | --- | --- | --- |".into(),
    ]);
    for issue in issues.iter().take(MAX_TABLE_ITEMS) {
        let mut seen = BTreeSet::new();
        let rules: Vec<&str> = issue
            .evidence
            .iter()
            .filter(|ev| !ev.rule.is_empty() && seen.insert(ev.rule.as_str()))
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
            rules.join(", ")
        };
        let msg = if !issue.title.is_empty() {
            issue.title.as_str()
        } else {
            issue.evidence.first().map_or("", |ev| ev.message.as_str())
        };
        lines.push(format!(
            "| `{}` | `{}` | `{}` | {} |",
            md_code_cell(&rule_str),
            md_code_cell(issue.kind.as_str()),
            md_code_cell(&issue_location(issue)),
            md_cell(msg)
        ));
    }
    if issues.len() > MAX_TABLE_ITEMS {
        lines.push(String::new());
        lines.push(format!(
            "_Showing top {MAX_TABLE_ITEMS} of {} findings._",
            issues.len()
        ));
    }
    lines.push(String::new());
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
    use std::path::PathBuf;

    use reforge_schema::{
        BaselineEntry, BaselineState, EntityRef, Evidence, IssueInput, RuleActivation,
    };

    use super::*;
    use crate::summary::SummaryMode;
    use crate::tests::{test_report, test_report_with_activation};

    fn test_cmd(exit_code: Option<i32>, advisory: bool) -> SummaryCommand {
        SummaryCommand {
            input: PathBuf::from("analyze.json"),
            mode: SummaryMode::Analyze,
            output_file: None,
            append: false,
            findings_count_file: None,
            exit_code,
            advisory,
            analysis: None,
            sarif_file: None,
        }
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
        assert!(
            md.contains("`reforge.codebase.long_function, reforge.codebase.complex_function`")
                || md.contains(
                    "`reforge.codebase.complex_function, reforge.codebase.long_function`"
                )
        );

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
