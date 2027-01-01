use reforge_schema::{CoverageStatus, Location};

use super::output::CheckOutput;

const TRUNCATION_NOTICE: &str = "... (truncated; run `reforge check` for full output)";

pub(crate) fn render_human(output: &CheckOutput) -> String {
    let (mut body, notices) = render_human_parts(output);
    if !notices.is_empty() {
        body.push(String::new());
        body.extend(notices);
    }
    body.join("\n")
}

/// Render human-readable check output bounded to at most `max_lines` lines while
/// structurally preserving footer notices (coverage, suppressions, stale suppressions).
pub(crate) fn render_human_bounded(output: &CheckOutput, max_lines: usize) -> String {
    let (body, notices) = render_human_parts(output);
    truncate_rendered_parts(&body, &notices, max_lines)
}

fn render_human_parts(output: &CheckOutput) -> (Vec<String>, Vec<String>) {
    let mut body = Vec::new();
    if output.is_clean() {
        body.push(format!(
            "reforge check: PASS ({} changed file(s), 0 findings, {} preexisting skipped)",
            output.changed_files.len(),
            output.skipped_preexisting
        ));
        return (body, collect_audit_and_metadata_notices(output));
    }

    body.push(format!(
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
        body.push(String::new());
        body.push("Baseline comparison unknown (fail-closed):".to_string());
        for entry in &output.unknown_baseline {
            body.push(format!("  - {} ({})", entry.issue_id, entry.reason));
        }
    }
    for (index, finding) in output.findings.iter().enumerate() {
        body.push(String::new());
        body.push(format!(
            "{}. [{}] {}",
            index + 1,
            finding.rule,
            finding.title
        ));
        let detail = finding.message.trim();
        if !detail.is_empty() && detail != finding.title.trim() {
            body.push(format!("   Detail:  {detail}"));
        }
        if !finding.changed_locations.is_empty() {
            body.push(format!(
                "   Changed: {}",
                format_locations(&finding.changed_locations, 4)
            ));
        }
        if !finding.reuse_candidates.is_empty() {
            body.push(format!(
                "   Reuse:   {}",
                format_locations(&finding.reuse_candidates, 3)
            ));
        }
        body.push(format!("   Action:  {}", finding.action_hint));
    }
    (body, collect_audit_and_metadata_notices(output))
}

fn collect_audit_and_metadata_notices(output: &CheckOutput) -> Vec<String> {
    let mut blocks: Vec<Vec<String>> = Vec::new();
    if output.config_changes_allowed {
        blocks.push(vec![
            "Notice: --allow-config-changes is active (config_tampering guard bypassed)"
                .to_string(),
        ]);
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
        let mut block = vec!["Coverage notice:".to_string()];
        block.extend(cov_notices);
        blocks.push(block);
    }

    if let Some(suppression) = output.suppression.as_ref() {
        if suppression.evidence_count > 0 {
            let details = suppression
                .by_rule
                .iter()
                .map(|(rule, count)| format!("{rule}: {count}"))
                .collect::<Vec<_>>()
                .join(", ");
            let line = if details.is_empty() {
                format!(
                    "Suppressions active: {} suppressed evidence item(s)",
                    suppression.evidence_count
                )
            } else {
                format!(
                    "Suppressions active: {} suppressed evidence item(s) ({details})",
                    suppression.evidence_count
                )
            };
            blocks.push(vec![line]);
        }
        if !suppression.unused_config_suppressions.is_empty() {
            let unused = suppression.sorted_unused_config_suppressions();
            let mut block = vec![format!(
                "Stale suppressions ({} unused [[suppressions]] entry/entries in reforge.toml):",
                unused.len()
            )];
            for entry in unused {
                block.push(format!("  - {entry}"));
            }
            blocks.push(block);
        }
    }

    let mut lines = Vec::new();
    for (idx, block) in blocks.into_iter().enumerate() {
        if idx > 0 {
            lines.push(String::new());
        }
        lines.extend(block);
    }
    lines
}

fn truncate_rendered_parts(body: &[String], notices: &[String], max_lines: usize) -> String {
    let total_lines = body.len()
        + if notices.is_empty() {
            0
        } else {
            1 + notices.len()
        };
    if total_lines <= max_lines {
        let mut all = body.to_vec();
        if !notices.is_empty() {
            all.push(String::new());
            all.extend_from_slice(notices);
        }
        return all.join("\n");
    }
    if max_lines == 0 {
        return String::new();
    }
    let mut out = Vec::with_capacity(max_lines);
    if !notices.is_empty() && !body.is_empty() && max_lines >= 4 {
        let head = max_lines
            .saturating_sub(notices.len() + 2)
            .max(5.min(body.len()).min(max_lines / 2).max(1))
            .min(body.len());
        out.extend_from_slice(&body[..head]);
        out.push(TRUNCATION_NOTICE.to_string());
        if head + 2 + notices.len() <= max_lines {
            out.push(String::new());
            out.extend_from_slice(notices);
        } else {
            let rem = max_lines - out.len();
            if notices.len() <= rem {
                out.extend_from_slice(notices);
            } else {
                out.extend_from_slice(&notices[..rem.saturating_sub(1)]);
                out.push(TRUNCATION_NOTICE.to_string());
            }
        }
    } else {
        out.extend_from_slice(&body[..body.len().min(max_lines - 1)]);
        out.push(TRUNCATION_NOTICE.to_string());
    }
    out.join("\n")
}

fn format_locations(locations: &[Location], limit: usize) -> String {
    locations
        .iter()
        .take(limit)
        .map(|loc| loc.display())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_rendered_parts_preserves_footer_and_respects_bounds() {
        let body: Vec<String> = (1..=30)
            .map(|i| format!("{i}. [rule] finding {i}"))
            .collect();
        let mut notices = vec![
            "Coverage notice:".into(),
            "  - codebase: partial".into(),
            "Stale suppressions (1 unused):".into(),
            "  - src/old.rs".into(),
        ];
        let truncated = truncate_rendered_parts(&body, &notices, 15);
        assert!(truncated.lines().count() <= 15);
        assert!(
            truncated.contains(TRUNCATION_NOTICE)
                && truncated.contains("Coverage notice:")
                && truncated.contains("src/old.rs")
        );

        notices.extend((1..=25).map(|i| format!("  - stale_{i}.rs")));
        for limit in [0, 1, 3, 4, 12, 25] {
            assert!(
                truncate_rendered_parts(&body, &notices, limit)
                    .lines()
                    .count()
                    <= limit
            );
        }
    }
}
