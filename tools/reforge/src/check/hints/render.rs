use reforge_schema::CoverageStatus;

use super::{CheckLocation, CheckOutput};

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
        let detail = finding.message.trim();
        if !detail.is_empty() && detail != finding.title.trim() {
            lines.push(format!("   Detail:  {detail}"));
        }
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
        let status_label = summary.status.as_str();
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

fn format_locations(locations: &[CheckLocation], limit: usize) -> String {
    locations
        .iter()
        .take(limit)
        .map(|loc| loc.display())
        .collect::<Vec<_>>()
        .join(", ")
}
