use std::collections::BTreeMap;

use anyhow::{Context, Result};
use reforge_schema::{
    AnalysisCoverage, BaselineComparison, Issue, IssueKind, LanguageCoverage, Location, Subject,
    load_report_str,
};

use super::{
    MAX_TABLE_ITEMS, SummaryCommand, append_stale_suppressions_section, append_suppression_bullets,
    format_limitation_map, md_cell, merge_limitation_counts, status_label,
};

pub(super) fn render_analyze_summary(
    raw_json: &str,
    cmd: &SummaryCommand,
) -> Result<(usize, String)> {
    let report =
        load_report_str(raw_json).context("input JSON is not a valid `reforge analyze` report")?;

    let findings_count = report.summary.issue_count;
    let scanned_files = report.summary.scanned_files;
    let advisory_cnt = report
        .issues
        .iter()
        .filter(|issue| issue.kind == IssueKind::Advisory)
        .count();
    let policy_cnt = report
        .issues
        .iter()
        .filter(|issue| issue.kind == IssueKind::Policy)
        .count();
    let exit_code = cmd.exit_code.unwrap_or(0);
    let analysis_label = resolve_analysis_label(cmd, &report.coverage);

    let mut lines = vec![
        "## Reforge (`analyze`)".to_string(),
        String::new(),
        format!("- **Status:** `{}`", status_label(exit_code, cmd.advisory)),
        format!("- **Exit code:** `{exit_code}`"),
        format!("- **Schema version:** `{}`", report.schema_version),
        format!("- **Analysis:** `{}`", md_cell(&analysis_label)),
        format!("- **Scanned files:** `{scanned_files}`"),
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
    append_generated_reports(&mut lines, cmd);

    Ok((findings_count, format!("{}\n", lines.join("\n"))))
}

fn resolve_analysis_label(
    cmd: &SummaryCommand,
    coverage: &BTreeMap<String, AnalysisCoverage>,
) -> String {
    if let Some(explicit) = &cmd.analysis {
        return explicit.clone();
    }
    if coverage.is_empty() {
        return "none".to_string();
    }
    coverage.keys().cloned().collect::<Vec<_>>().join(", ")
}

fn append_baseline_summary(lines: &mut Vec<String>, cmp: Option<&BaselineComparison>) {
    let Some(cmp) = cmp else {
        return;
    };
    let mut counts = BTreeMap::<&str, usize>::new();
    for entry in cmp.issues.values() {
        *counts.entry(entry.state.as_str()).or_insert(0) += 1;
    }
    if counts.is_empty() {
        return;
    }
    let summary = counts
        .into_iter()
        .map(|(state, count)| format!("`{count}` {state}"))
        .collect::<Vec<_>>()
        .join(", ");
    lines.push(format!("- **Baseline comparison:** {summary}"));
}

fn append_analyze_coverage_table(
    lines: &mut Vec<String>,
    coverage: &BTreeMap<String, AnalysisCoverage>,
) {
    if coverage.is_empty() {
        return;
    }
    lines.extend([
        "### Coverage receipts".to_string(),
        String::new(),
        "| Analysis | Status | Scanned files | Languages | Limitations |".to_string(),
        "| --- | --- | --- | --- | --- |".to_string(),
    ]);
    for (name, cov) in coverage {
        let mut lims = BTreeMap::<String, usize>::new();
        merge_limitation_counts(&mut lims, &cov.limitations);
        for rule in cov.rules.values() {
            merge_limitation_counts(&mut lims, &rule.limitations);
        }
        let lang_str = format_language_cells(&cov.languages, &mut lims);
        lines.push(format!(
            "| `{}` | `{}` | {} | {} | {} |",
            md_cell(name),
            md_cell(cov.status.as_str()),
            cov.scanned_files,
            lang_str,
            format_limitation_map(&lims)
        ));
    }
    lines.push(String::new());
}

fn format_language_cells(
    languages: &BTreeMap<String, LanguageCoverage>,
    lims: &mut BTreeMap<String, usize>,
) -> String {
    if languages.is_empty() {
        return "none".to_string();
    }
    let mut lang_totals = BTreeMap::<String, usize>::new();
    let rendered = languages
        .iter()
        .map(|(lang, lcov)| {
            for lim in &lcov.limitations {
                if !lim.code.is_empty() {
                    lang_totals
                        .entry(lim.code.clone())
                        .and_modify(|existing| {
                            *existing = existing.saturating_add(lim.count);
                        })
                        .or_insert(lim.count);
                }
            }
            format!(
                "`{}` ({}, {})",
                md_cell(lang),
                md_cell(lcov.status.as_str()),
                lcov.files
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    for (code, count) in lang_totals {
        lims.entry(code)
            .and_modify(|existing| *existing = (*existing).max(count))
            .or_insert(count);
    }
    rendered
}

fn append_analyze_findings_table(lines: &mut Vec<String>, issues: &[Issue]) {
    if issues.is_empty() {
        return;
    }
    lines.extend([
        "### Top findings".to_string(),
        String::new(),
        "| Rule | Kind | Location | Message |".to_string(),
        "| --- | --- | --- | --- |".to_string(),
    ]);
    for issue in issues.iter().take(MAX_TABLE_ITEMS) {
        let rule = issue
            .evidence
            .first()
            .map(|ev| ev.rule.as_str())
            .filter(|r| !r.is_empty())
            .unwrap_or(non_empty_or(&issue.family, "-"));
        let msg = if !issue.title.is_empty() {
            issue.title.as_str()
        } else {
            issue
                .evidence
                .first()
                .map(|ev| ev.message.as_str())
                .unwrap_or_default()
        };
        lines.push(format!(
            "| `{}` | `{}` | `{}` | {} |",
            md_cell(rule),
            md_cell(issue.kind.as_str()),
            md_cell(&issue_location(issue)),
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

fn append_generated_reports(lines: &mut Vec<String>, cmd: &SummaryCommand) {
    lines.extend([
        "### Generated reports".to_string(),
        String::new(),
        format!("- JSON: `{}`", md_cell(&cmd.input.display().to_string())),
    ]);
    if let Some(sarif) = &cmd.sarif_file {
        lines.push(format!(
            "- SARIF: `{}`",
            md_cell(&sarif.display().to_string())
        ));
    }
    lines.push(String::new());
}

fn non_empty_or<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    if value.is_empty() { fallback } else { value }
}

fn issue_location(issue: &Issue) -> String {
    for ev in &issue.evidence {
        if let Some(loc) = ev.locations.first() {
            return Location::display(loc);
        }
    }
    subject_location(&issue.subject)
}

fn subject_location(subject: &Subject) -> String {
    match subject {
        Subject::Repository => "repository".to_string(),
        Subject::Directory { entity } | Subject::File { entity } | Subject::Symbol { entity } => {
            entity.path.clone()
        }
        Subject::Group { members } => match members.first() {
            Some(first) if members.len() > 1 => {
                format!("{} (+{})", first.path, members.len() - 1)
            }
            Some(first) => first.path.clone(),
            None => "-".to_string(),
        },
    }
}
