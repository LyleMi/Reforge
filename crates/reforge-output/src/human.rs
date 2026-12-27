use std::collections::BTreeSet;
use std::io::Write;

use anyhow::Result;
use reforge_schema::{BaselineEntry, BaselineState, Report};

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
    writeln!(writer, "  kind: {:?}", issue.kind)?;
    if let Some(entry) = baseline {
        writeln!(writer, "  baseline: {}", format_baseline_entry(entry))?;
    }
    writeln!(writer, "  family: {}", issue.family)?;
    writeln!(writer, "  subject: {}", issue.subject.display_name())?;
    writeln!(writer, "  guidance: {}", issue.guidance)?;
    for evidence in &issue.evidence {
        writeln!(writer, "  - {}: {}", evidence.rule, evidence.message)?;
        if !evidence.locations.is_empty() {
            let locations = evidence
                .locations
                .iter()
                .map(format_location)
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(writer, "    locations: {locations}")?;
        }
        if !evidence.measurements.is_empty() {
            let measurements = evidence
                .measurements
                .iter()
                .map(format_measurement)
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(writer, "    measurements: {measurements}")?;
        }
        if let Some(witness) = &evidence.witness {
            writeln!(
                writer,
                "    witness: {} ({}) -> {} ({}) [{} steps, {} function hops, {} module hops, {:?}]",
                format_endpoint(&witness.source),
                witness.source.language,
                format_endpoint(&witness.sink),
                witness.sink.language,
                witness.ordered_steps.len(),
                witness.function_hops,
                witness.module_hops,
                witness.resolution,
            )?;
        }
    }
    Ok(())
}

fn format_baseline_entry(entry: &BaselineEntry) -> String {
    let state = match entry.state {
        BaselineState::New => "new",
        BaselineState::Updated => "updated",
        BaselineState::Unchanged => "unchanged",
        BaselineState::Absent => "absent",
        BaselineState::Unknown => "unknown",
    };
    match entry.reason.as_deref() {
        Some(reason) if !reason.is_empty() => format!("{state} ({reason})"),
        _ => state.to_owned(),
    }
}

fn write_human_baseline_summary(writer: &mut impl Write, report: &Report) -> Result<()> {
    let Some(comparison) = &report.baseline_comparison else {
        return Ok(());
    };
    let present = report
        .issues
        .iter()
        .map(|issue| issue.id.as_str())
        .collect::<BTreeSet<_>>();
    let absent = comparison
        .issues
        .iter()
        .filter(|(id, entry)| {
            !present.contains(id.as_str()) && entry.state == BaselineState::Absent
        })
        .map(|(id, _)| id.as_str())
        .collect::<Vec<_>>();
    let missing_unknown = comparison
        .issues
        .iter()
        .filter(|(id, entry)| {
            !present.contains(id.as_str()) && entry.state == BaselineState::Unknown
        })
        .collect::<Vec<_>>();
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
        for unused in &report.suppression.unused_config_suppressions {
            writeln!(writer, "    - {unused}")?;
        }
    }
    Ok(())
}

fn format_location(location: &reforge_schema::Location) -> String {
    let base = match location.line {
        Some(line) => format!("{}:{line}", location.path),
        None => location.path.clone(),
    };
    match &location.symbol {
        Some(symbol) if !symbol.is_empty() => format!("{base} ({symbol})"),
        _ => base,
    }
}

fn format_measurement(measurement: &reforge_schema::Measurement) -> String {
    let value = format_number(measurement.value);
    match measurement.threshold {
        Some(threshold) => format!(
            "{}={value} {} (threshold: {})",
            measurement.name,
            measurement.unit,
            format_number(threshold)
        ),
        None => format!("{}={value} {}", measurement.name, measurement.unit),
    }
}

fn format_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{value:.0}")
    } else {
        format!("{value}")
    }
}

fn format_endpoint(endpoint: &reforge_schema::FlowEndpoint) -> String {
    match endpoint.line {
        Some(line) => format!("{}:{line}::{}", endpoint.path, endpoint.symbol),
        None => format!("{}::{}", endpoint.path, endpoint.symbol),
    }
}

fn write_human_coverage(
    writer: &mut impl Write,
    analysis: &str,
    coverage: &reforge_schema::AnalysisCoverage,
) -> Result<()> {
    writeln!(
        writer,
        "  {}: {:?} ({})",
        analysis, coverage.status, coverage.scanned_files
    )?;
    write_human_limitations(writer, "    ", &coverage.limitations)?;
    for (language, receipt) in &coverage.languages {
        writeln!(
            writer,
            "    language {language}: {:?} ({} files, {} functions)",
            receipt.status, receipt.files, receipt.functions
        )?;
        write_human_limitations(writer, "      ", &receipt.limitations)?;
        for (capability, capability_receipt) in &receipt.capabilities {
            writeln!(
                writer,
                "      capability {capability}: {:?}",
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
        "    rule {rule}: maturity={} source={:?} status={:?}",
        execution.maturity, execution.enabled_source, execution.status
    )?;
    for observation in &execution.observations {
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
    for limitation in limitations {
        writeln!(
            writer,
            "{indent}{} ({}): {}",
            limitation.code, limitation.count, limitation.message
        )?;
    }
    Ok(())
}
