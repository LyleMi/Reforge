use std::collections::BTreeMap;

use reforge_schema::{
    AnalysisCoverage, AnalysisProvenance, CoverageLimitation, CoverageStatus, Report,
    SuppressionSummary,
};
use serde::Serialize;

use super::{CheckLocation, CheckOutput};

#[derive(Debug, Clone, Serialize)]
pub(crate) struct CheckCoverageSummary {
    pub(in crate::check) status: CoverageStatus,
    pub(in crate::check) scanned_files: usize,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(in crate::check) languages: BTreeMap<String, CoverageStatus>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(in crate::check) limitations: Vec<CoverageLimitation>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct CheckProvenanceSummary {
    pub(in crate::check) identity_scheme: String,
    pub(in crate::check) scope_digest: String,
    pub(in crate::check) analyses: BTreeMap<String, AnalysisProvenance>,
}

pub(in crate::check) fn summarize_report_metadata(
    report: &Report,
) -> (
    BTreeMap<String, CheckCoverageSummary>,
    CheckProvenanceSummary,
    SuppressionSummary,
) {
    let coverage = report
        .coverage
        .iter()
        .map(|(name, cov)| (name.clone(), summarize_analysis_coverage(cov)))
        .collect();
    let provenance = CheckProvenanceSummary {
        identity_scheme: report.provenance.identity_scheme.clone(),
        scope_digest: report.provenance.scope_digest.clone(),
        analyses: report.provenance.analyses.clone(),
    };
    (coverage, provenance, report.suppression.clone())
}

fn summarize_analysis_coverage(cov: &AnalysisCoverage) -> CheckCoverageSummary {
    let languages = cov
        .languages
        .iter()
        .map(|(language, receipt)| (language.clone(), receipt.status))
        .collect();
    let limitations = collect_summary_limitations(cov);
    CheckCoverageSummary {
        status: cov.status,
        scanned_files: cov.scanned_files,
        languages,
        limitations,
    }
}

fn collect_summary_limitations(cov: &AnalysisCoverage) -> Vec<CoverageLimitation> {
    let mut by_code = BTreeMap::<String, CoverageLimitation>::new();
    for lim in &cov.limitations {
        merge_limitation_max(&mut by_code, lim);
    }
    let mut unsupported_langs = Vec::new();
    let mut unsupported_files = 0usize;
    for (lang, receipt) in &cov.languages {
        for lim in &receipt.limitations {
            if matches!(
                lim.code.as_str(),
                "unsupported_language" | "language_unsupported"
            ) {
                unsupported_langs.push(lang.as_str());
                unsupported_files += lim.count;
            } else {
                merge_limitation_max(&mut by_code, lim);
            }
        }
    }
    if unsupported_files > 0 {
        by_code.insert(
            "unsupported_language".to_string(),
            CoverageLimitation {
                code: "unsupported_language".to_string(),
                count: unsupported_files,
                message: format!(
                    "unsupported language(s) skipped: {}",
                    unsupported_langs.join(", ")
                ),
            },
        );
    }
    for rule in cov.rules.values() {
        for lim in &rule.limitations {
            merge_limitation_max(&mut by_code, lim);
        }
    }
    by_code.into_values().collect()
}

fn merge_limitation_max(
    by_code: &mut BTreeMap<String, CoverageLimitation>,
    lim: &CoverageLimitation,
) {
    let code = if lim.code == "language_unsupported" {
        "unsupported_language".to_string()
    } else {
        lim.code.clone()
    };
    by_code
        .entry(code.clone())
        .and_modify(|existing| existing.count = existing.count.max(lim.count))
        .or_insert_with(|| CoverageLimitation {
            code,
            count: lim.count,
            message: lim.message.clone(),
        });
}

pub(crate) fn render_human(output: &CheckOutput) -> String {
    let mut lines = Vec::new();
    if output.findings.is_empty() && output.unknown_baseline.is_empty() {
        lines.push(format!(
            "reforge check: PASS ({} changed file(s), 0 findings, {} preexisting skipped)",
            output.changed_files.len(),
            output.skipped_preexisting
        ));
        append_audit_and_metadata_notices(output, &mut lines);
        return lines.join("\n");
    }

    lines.push(format!(
        "reforge check: FAIL ({} finding(s) across {} changed file(s); {} preexisting skipped{})",
        output.finding_count,
        output.changed_files.len(),
        output.skipped_preexisting,
        if output.unknown_baseline.is_empty() {
            String::new()
        } else {
            format!(
                "; {} unknown baseline state(s)",
                output.unknown_baseline.len()
            )
        }
    ));
    if !output.unknown_baseline.is_empty() {
        lines.push(String::new());
        lines.push("Baseline comparison unknown (fail-closed):".to_string());
        for entry in &output.unknown_baseline {
            lines.push(format!("  - {} ({})", entry.issue_id, entry.reason));
        }
    }
    for (index, finding) in output.findings.iter().enumerate() {
        lines.push(String::new());
        lines.push(format!(
            "{}. [{}] {}",
            index + 1,
            finding.rule,
            finding.title
        ));
        if !finding.changed_locations.is_empty() {
            lines.push(format!(
                "   Changed: {}",
                format_locations(&finding.changed_locations, 4)
            ));
        }
        if !finding.reuse_candidates.is_empty() {
            lines.push(format!(
                "   Reuse:   {}",
                format_locations(&finding.reuse_candidates, 3)
            ));
        }
        lines.push(format!("   Action:  {}", finding.action_hint));
    }
    append_audit_and_metadata_notices(output, &mut lines);
    lines.join("\n")
}

fn append_audit_and_metadata_notices(output: &CheckOutput, lines: &mut Vec<String>) {
    if output.config_changes_allowed {
        lines.push(String::new());
        lines.push(
            "Notice: --allow-config-changes is active (config_tampering guard bypassed)"
                .to_string(),
        );
    }

    let mut cov_notices = Vec::new();
    for (analysis, summary) in &output.coverage {
        if summary.status == CoverageStatus::Observed && summary.limitations.is_empty() {
            continue;
        }
        let status_label = coverage_status_label(summary.status);
        if summary.limitations.is_empty() {
            cov_notices.push(format!("  - {analysis}: {status_label}"));
        } else {
            let details = summary
                .limitations
                .iter()
                .map(|lim| format!("{}: {} ({})", lim.code, lim.count, lim.message))
                .collect::<Vec<_>>()
                .join("; ");
            cov_notices.push(format!("  - {analysis}: {status_label} [{details}]"));
        }
    }
    if !cov_notices.is_empty() {
        lines.push(String::new());
        lines.push("Coverage notice:".to_string());
        lines.extend(cov_notices);
    }

    if let Some(suppression) = output.suppression.as_ref() {
        if suppression.evidence_count > 0 {
            let details = suppression
                .by_rule
                .iter()
                .map(|(rule, count)| format!("{rule}: {count}"))
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(String::new());
            if details.is_empty() {
                lines.push(format!(
                    "Suppressions active: {} suppressed evidence item(s)",
                    suppression.evidence_count
                ));
            } else {
                lines.push(format!(
                    "Suppressions active: {} suppressed evidence item(s) ({details})",
                    suppression.evidence_count
                ));
            }
        }
        if !suppression.unused_config_suppressions.is_empty() {
            lines.push(String::new());
            lines.push(format!(
                "Stale suppressions ({} unused [[suppressions]] entry/entries in reforge.toml):",
                suppression.unused_config_suppressions.len()
            ));
            for entry in &suppression.unused_config_suppressions {
                lines.push(format!("  - {entry}"));
            }
        }
    }
}

fn coverage_status_label(status: CoverageStatus) -> &'static str {
    match status {
        CoverageStatus::Observed => "observed",
        CoverageStatus::Partial => "partial",
        CoverageStatus::Unsupported => "unsupported",
        CoverageStatus::NotApplicable => "not_applicable",
    }
}

fn format_locations(locations: &[CheckLocation], limit: usize) -> String {
    locations
        .iter()
        .take(limit)
        .map(CheckLocation::display)
        .collect::<Vec<_>>()
        .join(", ")
}
