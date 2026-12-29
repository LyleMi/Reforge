use std::collections::BTreeMap;

use anyhow::{Context, Result};

use crate::check::{CheckCoverageSummary, CheckFinding, CheckOutput, UnknownBaselineEntry};

use super::{
    MAX_LIST_ITEMS, MAX_TABLE_ITEMS, SummaryCommand, append_stale_suppressions_section,
    append_suppression_bullets, format_limitation_map, md_cell, merge_limitation_counts,
    status_label,
};

pub(super) fn render_check_summary(
    raw_json: &str,
    cmd: &SummaryCommand,
) -> Result<(usize, String)> {
    let report: CheckOutput = serde_json::from_str(raw_json)
        .context("input JSON is not a valid `reforge check` report")?;
    let exit_code = cmd.exit_code.unwrap_or_else(|| {
        if report.status == "pass"
            && report.finding_count == 0
            && report.unknown_baseline.is_empty()
        {
            0
        } else {
            1
        }
    });

    let mut lines = vec![
        "## Reforge (`check`)".to_string(),
        String::new(),
        format!(
            "- **Status:** `{}` (report status: `{}`)",
            status_label(exit_code, cmd.advisory),
            md_cell(&report.status)
        ),
        format!("- **Exit code:** `{exit_code}`"),
        format!(
            "- **Scope:** `{}` ({} changed file(s), {} preexisting skipped)",
            md_cell(&report.scope),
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
            md_cell(&finding.rule),
            md_cell(&loc),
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
            md_cell(&entry.issue_id),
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
                .map(|(lang, status)| format!("`{}` ({})", md_cell(lang), md_cell(status.as_str())))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut lims = BTreeMap::<String, usize>::new();
        merge_limitation_counts(&mut lims, &cov.limitations);
        lines.push(format!(
            "| `{}` | `{}` | {} | {} | {} |",
            md_cell(analysis),
            md_cell(cov.status.as_str()),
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

    #[test]
    fn deserializes_minimal_check_output_without_optional_fields() {
        let minimal_json = r#"{
            "status": "fail",
            "scope": "working-tree",
            "changed_files": ["src/app.py"],
            "finding_count": 1,
            "findings": [
                {
                    "rule": "reforge.codebase.redefined_name",
                    "message": "duplicate definition",
                    "changed_locations": [{ "path": "src/app.py", "line": 4 }]
                }
            ]
        }"#;
        let cmd = SummaryCommand {
            input: PathBuf::from("check.json"),
            mode: SummaryMode::Check,
            output_file: None,
            append: false,
            findings_count_file: None,
            exit_code: None,
            advisory: false,
            analysis: None,
            sarif_file: None,
        };
        let (count, md) = render_check_summary(minimal_json, &cmd).unwrap();
        assert_eq!(count, 1);
        assert!(md.contains("## Reforge (`check`)"));
        assert!(md.contains("`reforge.codebase.redefined_name`"));
        assert!(md.contains("`src/app.py:4`"));
        assert!(md.contains("duplicate definition"));
    }
}
