use std::collections::BTreeSet;
use std::io::Write;

use anyhow::Result;
use reforge_schema::{BaselineEntry, BaselineState, Measurement, Report, ThresholdComparison};

use crate::sorted_evidence;

pub(super) fn write_human(mut writer: impl Write, report: &Report) -> Result<()> {
    writeln!(
        writer,
        "{} {} report (schema {})",
        report.producer.name, report.producer.version, report.schema_version
    )?;
    writeln!(writer, "Target: {}", report.target.root)?;
    writeln!(
        writer,
        "Issues: {}  Evidence: {}  Suppressed: {}",
        report.summary.issue_count,
        report.summary.evidence_count,
        report.suppression.evidence_count
    )?;
    if report.issues.is_empty() {
        writeln!(writer, "No issues reported.")?;
    }
    let mut issues = report.issues.iter().collect::<Vec<_>>();
    issues.sort_by_cached_key(|issue| issue_sort_key(report, issue));
    for issue in issues {
        let baseline = report
            .baseline_comparison
            .as_ref()
            .and_then(|comparison| comparison.issues.get(&issue.id));
        write_human_issue(&mut writer, issue, baseline)?;
    }
    write_human_baseline_summary(&mut writer, report)?;
    write_human_suppressions(&mut writer, report)?;
    writeln!(writer, "\nCoverage:")?;
    for (analysis, coverage) in &report.coverage {
        write_human_coverage(&mut writer, analysis, coverage)?;
    }
    Ok(())
}

fn issue_sort_key<'a>(
    report: &Report,
    issue: &'a reforge_schema::Issue,
) -> (u8, u8, &'a str, &'a str, String, &'a str) {
    let kind = match issue.kind {
        reforge_schema::IssueKind::Policy => 0,
        reforge_schema::IssueKind::Advisory => 1,
    };
    let baseline = report
        .baseline_comparison
        .as_ref()
        .and_then(|comparison| comparison.issues.get(&issue.id))
        .map(|entry| match entry.state {
            BaselineState::New => 0,
            BaselineState::Updated => 1,
            BaselineState::Unknown => 2,
            BaselineState::Unchanged => 3,
            BaselineState::Absent => 4,
        })
        .unwrap_or(5);
    (
        kind,
        baseline,
        issue.analysis.as_str(),
        issue.family.as_str(),
        issue.subject.identity(),
        issue.id.as_str(),
    )
}

fn write_human_issue(
    writer: &mut impl Write,
    issue: &reforge_schema::Issue,
    baseline: Option<&BaselineEntry>,
) -> Result<()> {
    writeln!(writer, "\n{}  {}", issue.id, issue.title)?;
    writeln!(writer, "  kind: {}", issue.kind)?;
    if let Some(entry) = baseline {
        writeln!(writer, "  baseline: {}", format_baseline_entry(entry))?;
    }
    writeln!(writer, "  family: {}", issue.family)?;
    writeln!(writer, "  subject: {}", issue.subject.display_name())?;
    writeln!(writer, "  guidance: {}", issue.guidance)?;
    for evidence in sorted_evidence(issue) {
        writeln!(writer, "  - {}: {}", evidence.rule, evidence.message)?;
        if !evidence.locations.is_empty() {
            let mut ordered_locations = evidence.locations.iter().collect::<Vec<_>>();
            ordered_locations.sort();
            let locations = ordered_locations
                .into_iter()
                .map(reforge_schema::Location::display)
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(writer, "    locations: {locations}")?;
        }
        if !evidence.measurements.is_empty() {
            let mut ordered = evidence.measurements.iter().collect::<Vec<_>>();
            ordered.sort_by(|left, right| left.cmp_canonical(right));
            let measurements = ordered
                .into_iter()
                .map(format_measurement)
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(writer, "    measurements: {measurements}")?;
        }
    }
    Ok(())
}

fn format_baseline_entry(entry: &BaselineEntry) -> String {
    let state = entry.state.as_str();
    match entry.reason.as_deref() {
        Some(reason) if !reason.is_empty() => format!("{state} ({reason})"),
        _ => state.to_owned(),
    }
}

fn write_human_baseline_summary(writer: &mut impl Write, report: &Report) -> Result<()> {
    let Some(comparison) = &report.baseline_comparison else {
        return Ok(());
    };
    let present: BTreeSet<&str> = report.issues.iter().map(|i| i.id.as_str()).collect();
    let (mut absent, mut missing_unknown) = (Vec::new(), Vec::new());
    for (id, entry) in &comparison.issues {
        if present.contains(id.as_str()) {
            continue;
        }
        match entry.state {
            BaselineState::Absent => absent.push(id.as_str()),
            BaselineState::Unknown => missing_unknown.push((id.as_str(), entry)),
            _ => {}
        }
    }
    if absent.is_empty() && missing_unknown.is_empty() {
        return Ok(());
    }
    writeln!(writer, "\nBaseline:")?;
    if !absent.is_empty() {
        writeln!(writer, "  Absent ({}): {}", absent.len(), absent.join(", "))?;
    }
    if !missing_unknown.is_empty() {
        writeln!(
            writer,
            "  Unknown (not in current report, {}):",
            missing_unknown.len()
        )?;
        for (id, entry) in missing_unknown {
            writeln!(writer, "    - {id}: {}", format_baseline_entry(entry))?;
        }
    }
    Ok(())
}

fn write_human_suppressions(writer: &mut impl Write, report: &Report) -> Result<()> {
    if report.suppression.by_rule.is_empty()
        && report.suppression.unused_config_suppressions.is_empty()
    {
        return Ok(());
    }
    writeln!(writer, "\nSuppressions:")?;
    for (rule, count) in &report.suppression.by_rule {
        writeln!(writer, "  {rule}: {count}")?;
    }
    if !report.suppression.unused_config_suppressions.is_empty() {
        writeln!(
            writer,
            "  unused config suppressions ({}):",
            report.suppression.unused_config_suppressions.len()
        )?;
        let mut unused = report
            .suppression
            .unused_config_suppressions
            .iter()
            .collect::<Vec<_>>();
        unused.sort();
        for entry in unused {
            writeln!(writer, "    - {entry}")?;
        }
    }
    Ok(())
}

fn format_measurement(measurement: &Measurement) -> String {
    let value = format_number(measurement.value);
    match measurement.threshold {
        Some(threshold) => {
            let formatted = format_number(threshold);
            let limit = match measurement.comparison {
                Some(ThresholdComparison::Gt) => format!("> {formatted}"),
                Some(ThresholdComparison::Gte) => format!(">= {formatted}"),
                Some(ThresholdComparison::Lt) => format!("< {formatted}"),
                None => formatted,
            };
            format!(
                "{}={value} {} (threshold: {limit})",
                measurement.name, measurement.unit,
            )
        }
        None => format!("{}={value} {}", measurement.name, measurement.unit),
    }
}

fn format_number(value: f64) -> String {
    let normalized = if value == 0.0 { 0.0 } else { value };
    if normalized.fract() == 0.0 && normalized.abs() < 1e15 {
        format!("{normalized:.0}")
    } else {
        format!("{normalized}")
    }
}

fn write_human_coverage(
    writer: &mut impl Write,
    analysis: &str,
    coverage: &reforge_schema::AnalysisCoverage,
) -> Result<()> {
    writeln!(
        writer,
        "  {}: {} ({} files)",
        analysis, coverage.status, coverage.scanned_files
    )?;
    write_human_limitations(writer, "    ", &coverage.limitations)?;
    for (language, receipt) in &coverage.languages {
        writeln!(
            writer,
            "    language {language}: {} ({} files, {} functions)",
            receipt.status, receipt.files, receipt.functions
        )?;
        write_human_limitations(writer, "      ", &receipt.limitations)?;
        for (capability, capability_receipt) in &receipt.capabilities {
            writeln!(
                writer,
                "      capability {capability}: {}",
                capability_receipt.status
            )?;
            write_human_limitations(writer, "        ", &capability_receipt.limitations)?;
        }
    }
    write_human_rules(writer, coverage)
}

fn write_human_rules(
    writer: &mut impl Write,
    coverage: &reforge_schema::AnalysisCoverage,
) -> Result<()> {
    let mut disabled = 0;
    for (rule, execution) in &coverage.rules {
        if execution.enabled_source == reforge_schema::RuleActivation::Disabled {
            disabled += 1;
        } else {
            write_human_rule(writer, rule, execution)?;
        }
    }
    if disabled > 0 {
        writeln!(
            writer,
            "    {disabled} disabled rule(s) omitted; JSON retains full coverage"
        )?;
    }
    Ok(())
}

fn write_human_rule(
    writer: &mut impl Write,
    rule: &str,
    execution: &reforge_schema::RuleExecution,
) -> Result<()> {
    writeln!(
        writer,
        "    rule {rule}: maturity={} source={} status={}",
        execution.maturity, execution.enabled_source, execution.status
    )?;
    let mut observations = execution.observations.iter().collect::<Vec<_>>();
    observations.sort_by_key(|obs| (obs.name.as_str(), obs.count, obs.unit.as_str()));
    for observation in observations {
        writeln!(
            writer,
            "      {}: {} {}",
            observation.name, observation.count, observation.unit
        )?;
    }
    write_human_limitations(writer, "      ", &execution.limitations)
}

fn write_human_limitations(
    writer: &mut impl Write,
    indent: &str,
    limitations: &[reforge_schema::CoverageLimitation],
) -> Result<()> {
    let mut ordered = limitations.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|lim| (lim.code.as_str(), lim.count, lim.message.as_str()));
    for limitation in ordered {
        writeln!(
            writer,
            "{indent}{} ({}): {}",
            limitation.code, limitation.count, limitation.message
        )?;
    }
    Ok(())
}
