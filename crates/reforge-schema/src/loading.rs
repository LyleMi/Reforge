use std::path::Path;

use anyhow::{Context, Result};

use crate::{REPORT_SCHEMA_VERSION, Report};

pub fn load_report(path: &Path) -> Result<Report> {
    let contents = std::fs::read_to_string(path)
        .with_context(|| format!("failed to open report {}", path.display()))?;
    load_report_str(&contents)
}

pub fn load_report_str(json: &str) -> Result<Report> {
    let trimmed = json.strip_prefix('\u{feff}').unwrap_or(json);
    let report = serde_json::from_str::<Report>(trimmed)
        .map_err(|error| unsupported_schema_error(trimmed, error.into()))?;
    report.validate()?;
    Ok(report)
}

pub(crate) fn check_schema_version(version: u64) -> Result<()> {
    let expected = u64::from(REPORT_SCHEMA_VERSION);
    if version < expected {
        anyhow::bail!(
            "older Reforge report schema {version} is unsupported; expected schema {REPORT_SCHEMA_VERSION}; regenerate the report with this version of Reforge"
        );
    }
    if version > expected {
        anyhow::bail!(
            "newer Reforge report schema {version} is unsupported; expected schema {REPORT_SCHEMA_VERSION}; upgrade Reforge to read this report"
        );
    }
    Ok(())
}

fn unsupported_schema_error(json: &str, original: anyhow::Error) -> anyhow::Error {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return original;
    };
    let Some(object) = value.as_object() else {
        return original;
    };
    match object.get("schema_version") {
        Some(version) => match version.as_u64() {
            Some(v) => check_schema_version(v).err().unwrap_or(original),
            None => original,
        },
        None => anyhow::anyhow!(
            "report is missing schema_version; expected schema {REPORT_SCHEMA_VERSION}"
        ),
    }
}
