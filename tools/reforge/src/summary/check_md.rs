use std::collections::BTreeMap;

use anyhow::{Context, Result};
use serde::Deserialize;

use super::{
    LimitationJson, LocationJson, MAX_LIST_ITEMS, MAX_TABLE_ITEMS, SummaryCommand, SuppressionJson,
    append_stale_suppressions_section, append_suppression_bullets, fmt_location,
    format_limitation_map, md_cell, merge_limitation_counts, status_label,
};

#[derive(Debug, Deserialize)]
struct CheckReportJson {
    status: String,
    scope: String,
    changed_files: Vec<String>,
    finding_count: usize,
    #[serde(default)]
    skipped_preexisting: usize,
    #[serde(default)]
    config_changes_allowed: bool,
    #[serde(default)]
    unknown_baseline: Vec<UnknownBaselineJson>,
    #[serde(default)]
    coverage: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    suppression: Option<SuppressionJson>,
    findings: Vec<CheckFindingJson>,
}

#[derive(Debug, Deserialize)]
struct UnknownBaselineJson {
    issue_id: String,
    reason: String,
}

#[derive(Debug, Deserialize)]
struct CheckFindingJson {
    rule: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    changed_locations: Vec<LocationJson>,
}

pub(super) fn render_check_summary(
    raw_json: &str,
    cmd: &SummaryCommand,
) -> Result<(usize, String)> {
    let report: CheckReportJson = serde_json::from_str(raw_json)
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
    append_check_coverage_section(&mut lines, &report.coverage);
    append_stale_suppressions_section(&mut lines, report.suppression.as_ref());

    Ok((report.finding_count, format!("{}\n", lines.join("\n"))))
}

fn append_check_findings_table(lines: &mut Vec<String>, findings: &[CheckFindingJson]) {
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
            .map(fmt_location)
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

fn append_unknown_baseline_section(lines: &mut Vec<String>, entries: &[UnknownBaselineJson]) {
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
    lines.push(String::new());
}

fn append_check_coverage_section(
    lines: &mut Vec<String>,
    coverage: &BTreeMap<String, serde_json::Value>,
) {
    lines.extend(["### Coverage receipts".to_string(), String::new()]);
    if coverage.is_empty() {
        lines.push(
            "No source files required full analysis for this diff scope (0 changed files; anti-gaming config guards still evaluated)."
                .to_string(),
        );
        lines.push(String::new());
        return;
    }
    lines.extend([
        "| Analysis | Status | Scanned files | Languages | Limitations |".to_string(),
        "| --- | --- | --- | --- | --- |".to_string(),
    ]);
    for (analysis, cov) in coverage {
        let status = cov
            .get("status")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("unknown");
        let scanned_files = cov
            .get("scanned_files")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let lang_entries = cov
            .get("languages")
            .and_then(serde_json::Value::as_object)
            .map(|langs| {
                langs
                    .iter()
                    .map(|(lang, st)| {
                        format!(
                            "`{}` ({})",
                            md_cell(lang),
                            md_cell(st.as_str().unwrap_or("unknown"))
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "none".to_string());
        let mut lims = BTreeMap::<String, usize>::new();
        if let Some(arr) = cov.get("limitations")
            && let Ok(parsed) = serde_json::from_value::<Vec<LimitationJson>>(arr.clone())
        {
            merge_limitation_counts(&mut lims, &parsed);
        }
        lines.push(format!(
            "| `{}` | `{}` | {} | {} | {} |",
            md_cell(analysis),
            md_cell(status),
            scanned_files,
            lang_entries,
            format_limitation_map(&lims)
        ));
    }
    lines.push(String::new());
}
