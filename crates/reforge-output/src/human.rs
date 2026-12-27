use std::io::Write;

use anyhow::Result;
use reforge_schema::Report;

pub(super) fn write_human(mut writer: impl Write, report: &Report) -> Result<()> {
    writeln!(
        writer,
        "{} {} report (schema 27)",
        report.producer.name, report.producer.version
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
        write_human_issue(&mut writer, issue)?;
    }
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
            reforge_schema::BaselineState::New => 0,
            reforge_schema::BaselineState::Updated => 1,
            reforge_schema::BaselineState::Unknown => 2,
            reforge_schema::BaselineState::Unchanged => 3,
            reforge_schema::BaselineState::Absent => 4,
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

fn write_human_issue(writer: &mut impl Write, issue: &reforge_schema::Issue) -> Result<()> {
    writeln!(writer, "\n{}  {}", issue.id, issue.title)?;
    writeln!(writer, "  kind: {:?}", issue.kind)?;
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
            "    {disabled} disabled rule(s) omitted; JSON and YAML retain full coverage"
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
