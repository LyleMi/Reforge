use std::path::Path;

use anyhow::{Context, Result, bail};
use reforge_schema::{REPORT_SCHEMA_VERSION, Report};

pub fn load_report(path: &Path) -> Result<Report> {
    let bytes =
        std::fs::read(path).with_context(|| format!("failed to open report {}", path.display()))?;
    let is_yaml = path
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml"));
    let parsed: Result<Report> = if is_yaml {
        serde_yaml::from_slice(&bytes).map_err(Into::into)
    } else {
        serde_json::from_slice(&bytes).map_err(Into::into)
    };
    let report = parsed.map_err(|error| unsupported_schema_error(&bytes, is_yaml, error))?;
    report.validate()?;
    Ok(report)
}

fn unsupported_schema_error(bytes: &[u8], is_yaml: bool, original: anyhow::Error) -> anyhow::Error {
    let parsed = if is_yaml {
        serde_yaml::from_slice::<serde_json::Value>(bytes).ok()
    } else {
        serde_json::from_slice::<serde_json::Value>(bytes).ok()
    };
    let version = parsed.and_then(|value| {
        value
            .get("schema_version")
            .and_then(serde_json::Value::as_u64)
    });
    match version {
        Some(v) if v < u64::from(REPORT_SCHEMA_VERSION) => anyhow::anyhow!(
            "older Reforge report schema {v} is unsupported; expected schema {REPORT_SCHEMA_VERSION}; regenerate the report with this version of Reforge"
        ),
        Some(v) if v > u64::from(REPORT_SCHEMA_VERSION) => anyhow::anyhow!(
            "newer Reforge report schema {v} is unsupported; expected schema {REPORT_SCHEMA_VERSION}; upgrade Reforge to read this report"
        ),
        _ => original,
    }
}

pub fn ensure_schema_27(value: &serde_json::Value) -> Result<()> {
    match value
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
    {
        Some(v) if v == u64::from(REPORT_SCHEMA_VERSION) => Ok(()),
        Some(v) if v < u64::from(REPORT_SCHEMA_VERSION) => bail!(
            "older Reforge report schema {v} is unsupported; expected schema {REPORT_SCHEMA_VERSION}; regenerate the report with this version of Reforge"
        ),
        Some(v) => bail!(
            "newer Reforge report schema {v} is unsupported; expected schema {REPORT_SCHEMA_VERSION}; upgrade Reforge to read this report"
        ),
        None => bail!("report has no schema_version"),
    }
}
