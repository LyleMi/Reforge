use std::collections::BTreeMap;

use anyhow::{Context, Result};

use crate::check::{
    CheckCoverageSummary, CheckFinding, CheckOutput, CheckStatus, UnknownBaselineEntry,
};

use super::{
    SummaryCommand, append_capped_bullet_section, append_coverage_table, append_findings_table,
    append_stale_suppressions_section, append_suppression_bullets, format_coverage_row,
    format_language_list, md_cell, md_code_cell, status_label,
};

pub(super) fn render_check_summary(
    raw_json: &str,
    cmd: &SummaryCommand,
) -> Result<(usize, String)> {
    let report: CheckOutput = serde_json::from_str(raw_json)
        .context("input JSON is not a valid `reforge check` report")?;
    let report_failed = report.status == CheckStatus::Fail || !report.is_clean();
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
    append_findings_table(
        lines,
        findings,
        "| Rule | Location | Message |",
        "| --- | --- | --- |",
        |finding| {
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
            format!(
                "| `{}` | `{}` | {} |",
                md_code_cell(&finding.rule),
                md_code_cell(&loc),
                md_cell(msg)
            )
        },
    );
}

fn append_unknown_baseline_section(lines: &mut Vec<String>, entries: &[UnknownBaselineEntry]) {
    append_capped_bullet_section(
        lines,
        "### Unknown baseline states",
        entries,
        "unknown baseline state(s)",
        |entry| {
            format!(
                "- `{}`: {}",
                md_code_cell(&entry.issue_id),
                md_cell(&entry.reason)
            )
        },
    );
}

fn append_check_coverage_section(
    lines: &mut Vec<String>,
    coverage: &BTreeMap<String, CheckCoverageSummary>,
    changed_files: usize,
) {
    let empty_note = if changed_files == 0 {
        "No source files required full analysis for this diff scope (0 changed files; anti-gaming config guards still evaluated)."
            .to_string()
    } else {
        format!(
            "No coverage receipt was included in this check report ({changed_files} changed file(s))."
        )
    };
    let rows = coverage.iter().map(|(analysis, cov)| {
        let languages = format_language_list(&cov.languages, |lang, status| {
            format!("`{}` ({})", md_code_cell(lang), md_cell(status.as_str()))
        });
        format_coverage_row(
            analysis,
            cov.status.as_str(),
            cov.scanned_files,
            &languages,
            &cov.limitations,
        )
    });
    append_coverage_table(lines, rows, Some(empty_note));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::summary::{SummaryMode, test_summary_cmd};

    fn cmd(exit_code: Option<i32>, advisory: bool) -> SummaryCommand {
        test_summary_cmd(SummaryMode::Check, exit_code, advisory)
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
