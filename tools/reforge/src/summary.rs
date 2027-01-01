use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{Args, ValueEnum};
use reforge_schema::{CoverageLimitation, SuppressionSummary};

use super::{ensure_parent_dir, write_stdout_bytes};

mod analyze_md;
mod check_md;

const MAX_CELL_LEN: usize = 180;
const MAX_TABLE_ITEMS: usize = 20;
const MAX_LIST_ITEMS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum SummaryMode {
    Check,
    Analyze,
}

#[derive(Debug, Args)]
pub(super) struct SummaryCommand {
    /// Path to JSON output emitted by `reforge check` or `reforge analyze`.
    #[arg(long)]
    input: PathBuf,
    /// Report mode of the JSON input.
    #[arg(long, value_enum)]
    mode: SummaryMode,
    /// Write Markdown summary to a file (defaults to stdout).
    #[arg(long)]
    output_file: Option<PathBuf>,
    /// Append to `--output-file` instead of overwriting (useful for `$GITHUB_STEP_SUMMARY`).
    #[arg(long, requires = "output_file")]
    append: bool,
    /// Write the extracted findings count (`<N>\n`) to a file for CI output wiring.
    #[arg(long)]
    findings_count_file: Option<PathBuf>,
    /// Raw exit code from the preceding `reforge check` or `reforge analyze` command.
    #[arg(long)]
    exit_code: Option<i32>,
    /// Mark non-zero status as `FAIL (advisory)`.
    #[arg(long)]
    advisory: bool,
    /// Optional analysis label (e.g. `codebase`).
    #[arg(long)]
    analysis: Option<String>,
    /// Optional SARIF report path to list under Generated reports.
    #[arg(long)]
    sarif_file: Option<PathBuf>,
}

pub(super) fn run(command: SummaryCommand) -> Result<()> {
    let raw = std::fs::read_to_string(&command.input)
        .with_context(|| format!("failed to read JSON report {}", command.input.display()))?;
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let (findings_count, markdown) = match command.mode {
        SummaryMode::Check => check_md::render_check_summary(trimmed, &command)?,
        SummaryMode::Analyze => analyze_md::render_analyze_summary(trimmed, &command)?,
    };

    if let Some(meta_path) = command.findings_count_file.as_deref() {
        ensure_parent_dir(meta_path)?;
        std::fs::write(meta_path, format!("{findings_count}\n")).with_context(|| {
            format!("failed to write findings count to {}", meta_path.display())
        })?;
    }

    write_summary_markdown(command.output_file.as_deref(), command.append, &markdown)
}

fn write_summary_markdown(path: Option<&Path>, append: bool, markdown: &str) -> Result<()> {
    if let Some(path) = path {
        ensure_parent_dir(path)?;
        if append {
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .with_context(|| format!("failed to open {} for append", path.display()))?;
            file.write_all(markdown.as_bytes())?;
        } else {
            std::fs::write(path, markdown)
                .with_context(|| format!("failed to write summary to {}", path.display()))?;
        }
    } else {
        write_stdout_bytes(markdown.as_bytes())?;
    }
    Ok(())
}

fn append_suppression_bullets(lines: &mut Vec<String>, supp: Option<&SuppressionSummary>) {
    let Some(supp) = supp else {
        lines.push("- **Suppressions:** `0` evidence item(s)".to_string());
        return;
    };
    let by_rule = if supp.by_rule.is_empty() {
        String::new()
    } else {
        let parts = supp
            .by_rule
            .iter()
            .map(|(rule, count)| format!("`{}`: {count}", md_code_cell(rule)))
            .collect::<Vec<_>>()
            .join(", ");
        format!(" ({parts})")
    };
    lines.push(format!(
        "- **Suppressions:** `{}` evidence item(s){by_rule}",
        supp.evidence_count
    ));
    if !supp.unused_config_suppressions.is_empty() {
        lines.push(format!(
            "- **Stale suppressions:** `{}` unused `[[suppressions]]` entries in `reforge.toml`",
            supp.unused_config_suppressions.len()
        ));
    }
}

fn append_stale_suppressions_section(lines: &mut Vec<String>, supp: Option<&SuppressionSummary>) {
    let Some(supp) = supp.filter(|s| !s.unused_config_suppressions.is_empty()) else {
        return;
    };
    lines.extend(["### Stale suppressions".to_string(), String::new()]);
    for stale in supp.unused_config_suppressions.iter().take(MAX_LIST_ITEMS) {
        lines.push(format!("- `{}`", md_code_cell(stale)));
    }
    if supp.unused_config_suppressions.len() > MAX_LIST_ITEMS {
        lines.push(format!(
            "- _and {} more stale suppression(s)_",
            supp.unused_config_suppressions.len() - MAX_LIST_ITEMS
        ));
    }
    lines.push(String::new());
}

fn status_label(exit_code: i32, report_failed: bool, advisory: bool) -> &'static str {
    if !(0..=1).contains(&exit_code) {
        "ERROR"
    } else if exit_code == 1 {
        if advisory { "FAIL (advisory)" } else { "FAIL" }
    } else if report_failed {
        "FAIL (advisory)"
    } else {
        "PASS"
    }
}

fn merge_limitation_counts(totals: &mut BTreeMap<String, usize>, items: &[CoverageLimitation]) {
    for lim in items {
        if lim.code.is_empty() {
            continue;
        }
        totals
            .entry(lim.code.clone())
            .and_modify(|existing| *existing = (*existing).max(lim.count))
            .or_insert(lim.count);
    }
}

fn format_limitation_map(lims: &BTreeMap<String, usize>) -> String {
    if lims.is_empty() {
        "none".to_string()
    } else {
        lims.iter()
            .map(|(code, count)| format!("`{}` ({count})", md_code_cell(code)))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn truncate_cell(cleaned: String) -> String {
    if cleaned.chars().count() > MAX_CELL_LEN {
        let prefix: String = cleaned.chars().take(MAX_CELL_LEN - 3).collect();
        format!("{prefix}...")
    } else {
        cleaned
    }
}

fn md_code_cell(text: &str) -> String {
    let cleaned = text
        .replace("\r\n", " ")
        .replace(['\n', '\r'], " ")
        .replace('|', "\\|")
        .replace('`', "'");
    truncate_cell(cleaned)
}

fn md_cell(text: &str) -> String {
    let cleaned = text
        .replace("\r\n", " ")
        .replace(['\n', '\r'], " ")
        .replace('|', "\\|");
    truncate_cell(cleaned)
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md_code_cell_preserves_angle_brackets_while_md_cell_escapes_after_truncation() {
        assert_eq!(md_code_cell("work<Vec<String>>"), "work<Vec<String>>");
        assert_eq!(
            md_cell("work<Vec<String>>"),
            "work&lt;Vec&lt;String&gt;&gt;"
        );

        let long_angles = "<>".repeat(MAX_CELL_LEN);
        let escaped = md_cell(&long_angles);
        assert!(escaped.ends_with("..."), "expected ellipsis: {escaped}");
        let without_ellipsis = escaped.strip_suffix("...").unwrap();
        assert!(
            !without_ellipsis.ends_with('&')
                && !without_ellipsis.ends_with("&l")
                && !without_ellipsis.ends_with("&lt")
                && !without_ellipsis.ends_with("&g")
                && !without_ellipsis.ends_with("&gt"),
            "truncation must happen before HTML entity escaping so entities are never split: {escaped}"
        );
    }

    #[test]
    fn status_label_distinguishes_runtime_error_from_advisory_and_gate_failures() {
        assert_eq!(status_label(0, false, false), "PASS");
        assert_eq!(status_label(0, false, true), "PASS");
        assert_eq!(status_label(0, true, false), "FAIL (advisory)");
        assert_eq!(status_label(0, true, true), "FAIL (advisory)");
        assert_eq!(status_label(1, true, false), "FAIL");
        assert_eq!(status_label(1, true, true), "FAIL (advisory)");
        assert_eq!(status_label(2, false, false), "ERROR");
        assert_eq!(status_label(2, true, true), "ERROR");
        assert_eq!(status_label(-1, false, true), "ERROR");
    }
}
