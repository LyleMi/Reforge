use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{Args, ValueEnum};
use serde::Deserialize;

use super::{ensure_parent_dir, write_stdout_bytes};

mod analyze_md;
mod check_md;

const MAX_CELL_LEN: usize = 180;
pub(self) const MAX_TABLE_ITEMS: usize = 20;
pub(self) const MAX_LIST_ITEMS: usize = 10;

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
    /// Optional analysis label (e.g. `codebase`, `dataflow`, `both`).
    #[arg(long)]
    analysis: Option<String>,
    /// Optional SARIF report path to list under Generated reports.
    #[arg(long)]
    sarif_file: Option<PathBuf>,
    /// Optional HTML report path to list under Generated reports.
    #[arg(long)]
    html_file: Option<PathBuf>,
}

#[derive(Debug, Deserialize)]
pub(self) struct LocationJson {
    pub(self) path: String,
    #[serde(default)]
    pub(self) line: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub(self) struct LimitationJson {
    pub(self) code: String,
    #[serde(default)]
    pub(self) count: usize,
}

#[derive(Debug, Default, Deserialize)]
pub(self) struct SuppressionJson {
    #[serde(default)]
    pub(self) evidence_count: usize,
    #[serde(default)]
    pub(self) by_rule: BTreeMap<String, usize>,
    #[serde(default)]
    pub(self) unused_config_suppressions: Vec<String>,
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
        std::fs::write(meta_path, format!("{findings_count}\n"))
            .with_context(|| format!("failed to write findings count to {}", meta_path.display()))?;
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

pub(self) fn append_suppression_bullets(lines: &mut Vec<String>, supp: Option<&SuppressionJson>) {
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
            .map(|(rule, count)| format!("`{}`: {count}", md_cell(rule)))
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

pub(self) fn append_stale_suppressions_section(
    lines: &mut Vec<String>,
    supp: Option<&SuppressionJson>,
) {
    let Some(supp) = supp.filter(|s| !s.unused_config_suppressions.is_empty()) else {
        return;
    };
    lines.extend(["### Stale suppressions".to_string(), String::new()]);
    for stale in supp.unused_config_suppressions.iter().take(MAX_LIST_ITEMS) {
        lines.push(format!("- `{}`", md_cell(stale)));
    }
    if supp.unused_config_suppressions.len() > MAX_LIST_ITEMS {
        lines.push(format!(
            "- _and {} more stale suppression(s)_",
            supp.unused_config_suppressions.len() - MAX_LIST_ITEMS
        ));
    }
    lines.push(String::new());
}

pub(self) fn status_label(exit_code: i32, advisory: bool) -> &'static str {
    if exit_code == 0 {
        "PASS"
    } else if advisory {
        "FAIL (advisory)"
    } else {
        "FAIL"
    }
}

pub(self) fn merge_limitation_counts(
    totals: &mut BTreeMap<String, usize>,
    items: &[LimitationJson],
) {
    for lim in items {
        if lim.code.is_empty() {
            continue;
        }
        let code = if lim.code == "language_unsupported" {
            "unsupported_language".to_string()
        } else {
            lim.code.clone()
        };
        totals
            .entry(code)
            .and_modify(|existing| *existing = (*existing).max(lim.count))
            .or_insert(lim.count);
    }
}

pub(self) fn format_limitation_map(lims: &BTreeMap<String, usize>) -> String {
    if lims.is_empty() {
        "none".to_string()
    } else {
        lims.iter()
            .map(|(code, count)| format!("`{}` ({count})", md_cell(code)))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

pub(self) fn fmt_location(loc: &LocationJson) -> String {
    match loc.line {
        Some(line) => format!("{}:{line}", loc.path),
        None => loc.path.clone(),
    }
}

pub(self) fn md_cell(text: &str) -> String {
    let cleaned = text
        .replace("\r\n", " ")
        .replace(['\n', '\r'], " ")
        .replace('|', "\\|")
        .replace('`', "'");
    if cleaned.chars().count() > MAX_CELL_LEN {
        let prefix: String = cleaned.chars().take(MAX_CELL_LEN - 3).collect();
        format!("{prefix}...")
    } else {
        cleaned
    }
}
