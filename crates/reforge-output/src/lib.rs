use std::io::{BufWriter, Write};
use std::path::Path;

use anyhow::Result;
use reforge_schema::{Evidence, Issue, Report};
pub use reforge_schema::{load_report, load_report_str};

mod human;
mod sarif;

use human::write_human;
use sarif::sarif;

pub(crate) fn sorted_evidence(issue: &Issue) -> Vec<&Evidence> {
    let mut ordered = issue.evidence.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|evidence| {
        let first_loc = evidence
            .locations
            .iter()
            .map(|loc| {
                (
                    loc.path.as_str(),
                    loc.line.unwrap_or(0),
                    loc.symbol.as_deref().unwrap_or_default(),
                )
            })
            .min();
        (
            evidence.rule.as_str(),
            first_loc.map_or("", |(path, _, _)| path),
            first_loc.map_or(0, |(_, line, _)| line),
            first_loc.map_or("", |(_, _, sym)| sym),
            evidence.id.as_str(),
        )
    });
    ordered
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Human,
    Json,
    Sarif,
}

impl OutputFormat {
    pub fn infer(explicit: Option<Self>, path: Option<&Path>) -> Self {
        explicit.unwrap_or_else(|| {
            if path
                .and_then(Path::file_name)
                .and_then(|value| value.to_str())
                .is_some_and(|name| name.to_ascii_lowercase().ends_with(".sarif.json"))
            {
                return Self::Sarif;
            }
            match path
                .and_then(Path::extension)
                .and_then(|value| value.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("json") => Self::Json,
                Some("sarif") => Self::Sarif,
                _ => Self::Human,
            }
        })
    }
}

pub fn write_report(writer: impl Write, report: &Report, format: OutputFormat) -> Result<()> {
    report.validate()?;
    let mut buffered = BufWriter::new(writer);
    match format {
        OutputFormat::Json => {
            serde_json::to_writer_pretty(&mut buffered, report)?;
            writeln!(buffered)?;
        }
        OutputFormat::Human => write_human(&mut buffered, report)?,
        OutputFormat::Sarif => {
            serde_json::to_writer_pretty(&mut buffered, &sarif(report))?;
            writeln!(buffered)?;
        }
    }
    buffered.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests;
