use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use super::{
    LimitationJson, LocationJson, MAX_TABLE_ITEMS, SummaryCommand, SuppressionJson,
    append_stale_suppressions_section, append_suppression_bullets, fmt_location,
    format_limitation_map, md_cell, merge_limitation_counts, status_label,
};

#[derive(Debug, Deserialize)]
struct AnalyzeReportJson {
    schema_version: u16,
    #[serde(default)]
    summary: Option<AnalyzeSummaryJson>,
    #[serde(default)]
    suppression: SuppressionJson,
    #[serde(default)]
    coverage: BTreeMap<String, serde_json::Value>,
    issues: Vec<AnalyzeIssueJson>,
    #[serde(default)]
    baseline_comparison: Option<BaselineComparisonJson>,
}

#[derive(Debug, Default, Deserialize)]
struct AnalyzeSummaryJson {
    #[serde(default)]
    issue_count: usize,
    #[serde(default)]
    scanned_files: usize,
}

#[derive(Debug, Deserialize)]
struct AnalyzeIssueJson {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    family: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    subject: serde_json::Value,
    #[serde(default)]
    evidence: Vec<AnalyzeEvidenceJson>,
}

#[derive(Debug, Deserialize)]
struct AnalyzeEvidenceJson {
    #[serde(default)]
    rule: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    locations: Vec<LocationJson>,
    #[serde(default)]
    witness: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct BaselineComparisonJson {
    #[serde(default)]
    issues: BTreeMap<String, BaselineEntryJson>,
}

#[derive(Debug, Deserialize)]
struct BaselineEntryJson {
    #[serde(default)]
    state: String,
}

pub(super) fn render_analyze_summary(
    raw_json: &str,
    cmd: &SummaryCommand,
) -> Result<(usize, String)> {
    let report: AnalyzeReportJson = serde_json::from_str(raw_json)
        .context("input JSON is not a valid `reforge analyze` report")?;
    if report.schema_version != reforge_schema::REPORT_SCHEMA_VERSION {
        bail!(
            "unsupported Reforge report schema {}; expected schema {}",
            report.schema_version,
            reforge_schema::REPORT_SCHEMA_VERSION
        );
    }

    let findings_count = report
        .summary
        .as_ref()
        .map(|s| s.issue_count)
        .unwrap_or(report.issues.len());
    let scanned_files = report
        .summary
        .as_ref()
        .map(|s| s.scanned_files)
        .unwrap_or(0);
    let advisory_cnt = report
        .issues
        .iter()
        .filter(|i| i.kind == "advisory")
        .count();
    let policy_cnt = report.issues.iter().filter(|i| i.kind == "policy").count();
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
    coverage: &BTreeMap<String, serde_json::Value>,
) -> String {
    if let Some(explicit) = &cmd.analysis {
        return explicit.clone();
    }
    if coverage.is_empty() {
        return "none".to_string();
    }
    coverage.keys().cloned().collect::<Vec<_>>().join(", ")
}

fn append_baseline_summary(lines: &mut Vec<String>, cmp: Option<&BaselineComparisonJson>) {
    let Some(cmp) = cmp else {
        return;
    };
    let mut counts = BTreeMap::<&str, usize>::new();
    for entry in cmp.issues.values() {
        if !entry.state.is_empty() {
            *counts.entry(entry.state.as_str()).or_insert(0) += 1;
        }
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
    coverage: &BTreeMap<String, serde_json::Value>,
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
        merge_json_limitations(cov.get("limitations"), &mut lims);
        if let Some(rules) = cov.get("rules").and_then(serde_json::Value::as_object) {
            for rule in rules.values() {
                merge_json_limitations(rule.get("limitations"), &mut lims);
            }
        }
        let lang_str = format_language_cells(cov.get("languages"), &mut lims);
        let status = cov
            .get("status")
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown");
        let scanned_files = cov
            .get("scanned_files")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        lines.push(format!(
            "| `{}` | `{}` | {} | {} | {} |",
            md_cell(name),
            md_cell(status),
            scanned_files,
            lang_str,
            format_limitation_map(&lims)
        ));
    }
    lines.push(String::new());
}

fn merge_json_limitations(value: Option<&serde_json::Value>, lims: &mut BTreeMap<String, usize>) {
    if let Some(arr) = value
        && let Ok(parsed) = serde_json::from_value::<Vec<LimitationJson>>(arr.clone())
    {
        merge_limitation_counts(lims, &parsed);
    }
}

fn format_language_cells(
    languages: Option<&serde_json::Value>,
    lims: &mut BTreeMap<String, usize>,
) -> String {
    let Some(langs) = languages
        .and_then(serde_json::Value::as_object)
        .filter(|m| !m.is_empty())
    else {
        return "none".to_string();
    };
    langs
        .iter()
        .map(|(lang, lcov)| {
            merge_json_limitations(lcov.get("limitations"), lims);
            let status = lcov
                .get("status")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("unknown");
            let files = lcov
                .get("files")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);
            format!("`{}` ({}, {})", md_cell(lang), md_cell(status), files)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn append_analyze_findings_table(lines: &mut Vec<String>, issues: &[AnalyzeIssueJson]) {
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
            md_cell(non_empty_or(&issue.kind, "-")),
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
    if let Some(html) = &cmd.html_file {
        lines.push(format!(
            "- HTML: `{}`",
            md_cell(&html.display().to_string())
        ));
    }
    lines.push(String::new());
}

fn non_empty_or<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    if value.is_empty() { fallback } else { value }
}

fn issue_location(issue: &AnalyzeIssueJson) -> String {
    for ev in &issue.evidence {
        if let Some(loc) = ev.locations.first() {
            return fmt_location(loc);
        }
        if let Some(src) = ev.witness.as_ref().and_then(|w| w.get("source"))
            && let Some(path) = src.get("path").and_then(serde_json::Value::as_str)
        {
            return match src.get("line").and_then(serde_json::Value::as_u64) {
                Some(line) => format!("{path}:{line}"),
                None => path.to_string(),
            };
        }
    }
    subject_location(&issue.subject)
}

fn subject_location(subject: &serde_json::Value) -> String {
    if let Some(path) = subject
        .get("entity")
        .and_then(|e| e.get("path"))
        .and_then(serde_json::Value::as_str)
    {
        return path.to_string();
    }
    if let Some(members) = subject.get("members").and_then(serde_json::Value::as_array)
        && let Some(first_path) = members
            .first()
            .and_then(|m| m.get("path"))
            .and_then(serde_json::Value::as_str)
    {
        return if members.len() > 1 {
            format!("{first_path} (+{})", members.len() - 1)
        } else {
            first_path.to_string()
        };
    }
    subject
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("-")
        .to_string()
}
