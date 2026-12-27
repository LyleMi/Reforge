use std::io::Write;
use std::path::Path;

use anyhow::Result;
use reforge_schema::Report;
pub use reforge_schema::{load_report, load_report_str};

mod html;
mod human;
mod sarif;

use html::write_html;
use human::write_human;
use sarif::sarif;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Human,
    Html,
    Json,
    Sarif,
}

impl OutputFormat {
    pub fn infer(explicit: Option<Self>, path: Option<&Path>) -> Self {
        explicit.unwrap_or_else(|| {
            match path
                .and_then(Path::extension)
                .and_then(|value| value.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("json") => Self::Json,
                Some("html" | "htm") => Self::Html,
                Some("sarif") => Self::Sarif,
                _ => Self::Human,
            }
        })
    }
}

pub fn write_report(mut writer: impl Write, report: &Report, format: OutputFormat) -> Result<()> {
    report.validate()?;
    match format {
        OutputFormat::Json => serde_json::to_writer_pretty(&mut writer, report)?,
        OutputFormat::Human => write_human(&mut writer, report)?,
        OutputFormat::Sarif => serde_json::to_writer_pretty(&mut writer, &sarif(report))?,
        OutputFormat::Html => write_html(&mut writer, report)?,
    }
    if matches!(
        format,
        OutputFormat::Json | OutputFormat::Human | OutputFormat::Sarif
    ) {
        writeln!(writer)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
