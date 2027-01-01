use std::collections::BTreeMap;

use anyhow::{Context, Result};

use crate::check::{
    CheckCoverageSummary, CheckFinding, CheckOutput, CheckStatus, UnknownBaselineEntry,
};

use super::{
    MAX_LIST_ITEMS, MAX_TABLE_ITEMS, SummaryCommand, append_stale_suppressions_section,
    append_suppression_bullets, format_limitation_map, md_cell, md_code_cell,
    merge_limitation_counts, status_label,
};

pub(super) fn render_check_summary(
    raw_json: &str,
    cmd: &SummaryCommand,
) -> Result<(usize, String)> {
    let report: CheckOutput = serde_json::from_str(raw_json)
        .context("input JSON is not a valid `reforge check` report")?;
    let report_failed = report.status == CheckStatus::Fail
        || report.finding_count > 0
        || !report.unknown_baseline.is_empty();
    let exit_code = cmd.exit_code.unwrap_or(if report_failed { 1 } else { 0 });

    let mut lines = vec![
        "## Reforge (`check`)".to_string(),
        String::new(),
        format!(
            "- **Status:** `{}` (report status: `{}`)",
            status_label(exit_code, report_failed, cmd.advisory),
            md_code_cell(report.status.as_str())
        ),
        format!("- **Exit code:** `{exit_code}`"),
        format!(
            "- **Scope:** `{}` ({} changed file(s), {} preexisting skipped)",
            md_code_cell(&report.scope),
            report.changed_files.len(),
            report.skipped_preexisting
        ),
        format!("- **Findings:** `{}`", report.finding_count),
    ];
    if report.config_changes_allowed {
        lines.push(
            "- **Config changes allowed:** `true` (`config_tampering` guard bypassed)".to_string(),
        );
    }
    if !report.unknown_baseline.is_empty() {
        lines.push(format!(
            "- **Unknown baseline states:** `{}` (fail-closed)",
            report.unknown_baseline.len()
        ));
    }
    append_suppression_bullets(&mut lines, report.suppression.as_ref());
    lines.push(String::new());

    append_check_findings_table(&mut lines, &report.findings);
    append_unknown_baseline_section(&mut lines, &report.unknown_baseline);
    append_check_coverage_section(&mut lines, &report.coverage, report.changed_files.len());
    append_stale_suppressions_section(&mut lines, report.suppression.as_ref());

    Ok((report.finding_count, format!("{}\n", lines.join("\n"))))
}

fn append_check_findings_table(lines: &mut Vec<String>, findings: &[CheckFinding]) {
    if findings.is_empty() {
        return;
    }
    lines.extend([
        "### Top findings".to_string(),
        String::new(),
        "| Rule | Location | Message |".to_string(),
        "| --- | --- | --- |".to_string(),
    ]);
    for finding in findings.iter().take(MAX_TABLE_ITEMS) {
        let loc = finding
            .changed_locations
            .first()
            .map(|loc| loc.display())
            .unwrap_or_else(|| "-".to_string());
        let msg = if finding.message.is_empty() {
            finding.title.as_str()
        } else {
            finding.message.as_str()
        };
        lines.push(format!(
            "| `{}` | `{}` | {} |",
            md_code_cell(&finding.rule),
            md_code_cell(&loc),
            md_cell(msg)
        ));
    }
    if findings.len() > MAX_TABLE_ITEMS {
        lines.push(String::new());
        lines.push(format!(
            "_Showing top {MAX_TABLE_ITEMS} of {} findings._",
            findings.len()
        ));
    }
    lines.push(String::new());
}

fn append_unknown_baseline_section(lines: &mut Vec<String>, entries: &[UnknownBaselineEntry]) {
    if entries.is_empty() {
        return;
    }
    lines.extend(["### Unknown baseline states".to_string(), String::new()]);
    for entry in entries.iter().take(MAX_LIST_ITEMS) {
        lines.push(format!(
            "- `{}`: {}",
            md_code_cell(&entry.issue_id),
            md_cell(&entry.reason)
        ));
    }
    if entries.len() > MAX_LIST_ITEMS {
        lines.push(format!(
            "- _and {} more unknown baseline state(s)_",
            entries.len() - MAX_LIST_ITEMS
        ));
    }
    lines.push(String::new());
}

fn append_check_coverage_section(
    lines: &mut Vec<String>,
    coverage: &BTreeMap<String, CheckCoverageSummary>,
    changed_files: usize,
) {
    lines.extend(["### Coverage receipts".to_string(), String::new()]);
    if coverage.is_empty() {
        if changed_files == 0 {
            lines.push(
                "No source files required full analysis for this diff scope (0 changed files; anti-gaming config guards still evaluated)."
                    .to_string(),
            );
        } else {
            lines.push(format!(
                "No coverage receipt was included in this check report ({changed_files} changed file(s))."
            ));
        }
        lines.push(String::new());
        return;
    }
    lines.extend([
        "| Analysis | Status | Scanned files | Languages | Limitations |".to_string(),
        "| --- | --- | --- | --- | --- |".to_string(),
    ]);
    for (analysis, cov) in coverage {
        let lang_entries = if cov.languages.is_empty() {
            "none".to_string()
        } else {
            cov.languages
                .iter()
                .map(|(lang, status)| {
                    format!("`{}` ({})", md_code_cell(lang), md_cell(status.as_str()))
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut lims = BTreeMap::<String, usize>::new();
        merge_limitation_counts(&mut lims, &cov.limitations);
        lines.push(format!(
            "| `{}` | `{}` | {} | {} | {} |",
            md_code_cell(analysis),
            md_code_cell(cov.status.as_str()),
            cov.scanned_files,
            lang_entries,
            format_limitation_map(&lims)
        ));
    }
    lines.push(String::new());
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::summary::SummaryMode;

    fn cmd(exit_code: Option<i32>, advisory: bool) -> SummaryCommand {
        SummaryCommand {
            input: PathBuf::from("check.json"),
            mode: SummaryMode::Check,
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
    fn renders_minimal_advisory_and_error_check_summaries_with_split_angle_escaping() {
        let json = r#"{
            "status": "fail",
            "scope": "working-tree",
            "changed_files": ["src/app.rs"],
            "finding_count": 1,
            "findings": [{
                "rule": "reforge.codebase.long_function",
                "message": "Refactor work<Vec<String>> helper",
                "changed_locations": [{ "path": "src/app.rs", "line": 9, "symbol": "work<Vec<String>>" }]
            }]
        }"#;
        let (count, md) = render_check_summary(json, &cmd(Some(0), true)).unwrap();
        assert_eq!(count, 1);
        assert!(md.contains("- **Status:** `FAIL (advisory)` (report status: `fail`)"));
        assert!(md.contains("`src/app.rs:9 (work<Vec<String>>)`"));
        assert!(md.contains("| Refactor work&lt;Vec&lt;String&gt;&gt; helper |"));
        assert!(
            render_check_summary(json, &cmd(Some(0), false))
                .unwrap()
                .1
                .contains("`FAIL (advisory)`")
        );
        assert!(
            render_check_summary(json, &cmd(Some(2), true))
                .unwrap()
                .1
                .contains("`ERROR`")
        );
    }
}
