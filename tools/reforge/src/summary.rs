use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{Args, ValueEnum};
use reforge_schema::{CoverageLimitation, SuppressionSummary};

use crate::fs_util::{ensure_parent_dir, strip_utf8_bom, write_text_output};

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
    let trimmed = strip_utf8_bom(&raw);
    let (findings_count, markdown) = match command.mode {
        SummaryMode::Check => check_md::render_check_summary(trimmed, &command)?,
        SummaryMode::Analyze => analyze_md::render_analyze_summary(trimmed, &command)?,
    };

    if let Some(meta_path) = command.findings_count_file.as_deref() {
        write_text_output(Some(meta_path), &format!("{findings_count}\n")).with_context(|| {
            format!("failed to write findings count to {}", meta_path.display())
        })?;
    }

    write_summary_markdown(command.output_file.as_deref(), command.append, &markdown)
}

fn write_summary_markdown(path: Option<&Path>, append: bool, markdown: &str) -> Result<()> {
    if let (Some(path), true) = (path, append) {
        ensure_parent_dir(path)?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .with_context(|| format!("failed to open {} for append", path.display()))?;
        file.write_all(markdown.as_bytes())?;
        return Ok(());
    }
    write_text_output(path, markdown).with_context(|| match path {
        Some(path) => format!("failed to write summary to {}", path.display()),
        None => "failed to write summary to stdout".to_string(),
    })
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
    let unused = supp.sorted_unused_config_suppressions();
    append_capped_bullet_section(
        lines,
        "### Stale suppressions",
        &unused,
        "stale suppression(s)",
        |stale| format!("- `{}`", md_code_cell(stale)),
    );
}

fn format_language_list<V>(
    languages: &BTreeMap<String, V>,
    format_entry: impl Fn(&str, &V) -> String,
) -> String {
    if languages.is_empty() {
        "none".to_string()
    } else {
        languages
            .iter()
            .map(|(lang, value)| format_entry(lang, value))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn append_findings_table<T>(
    lines: &mut Vec<String>,
    items: &[T],
    header: &str,
    separator: &str,
    format_row: impl Fn(&T) -> String,
) {
    if items.is_empty() {
        return;
    }
    lines.extend([
        "### Top findings".to_string(),
        String::new(),
        header.to_string(),
        separator.to_string(),
    ]);
    for item in items.iter().take(MAX_TABLE_ITEMS) {
        lines.push(format_row(item));
    }
    append_table_truncation_note(lines, items.len());
}

fn append_capped_bullet_section<T>(
    lines: &mut Vec<String>,
    heading: &str,
    items: &[T],
    overflow_noun: &str,
    format_item: impl Fn(&T) -> String,
) {
    if items.is_empty() {
        return;
    }
    lines.extend([heading.to_string(), String::new()]);
    for item in items.iter().take(MAX_LIST_ITEMS) {
        lines.push(format_item(item));
    }
    if items.len() > MAX_LIST_ITEMS {
        lines.push(format!(
            "- _and {} more {overflow_noun}_",
            items.len() - MAX_LIST_ITEMS
        ));
    }
    lines.push(String::new());
}

fn append_table_truncation_note(lines: &mut Vec<String>, total: usize) {
    if total > MAX_TABLE_ITEMS {
        lines.push(String::new());
        lines.push(format!(
            "_Showing top {MAX_TABLE_ITEMS} of {total} findings._"
        ));
    }
    lines.push(String::new());
}

fn format_coverage_row(
    analysis: &str,
    status: &str,
    scanned_files: usize,
    languages: &str,
    limitations: &[CoverageLimitation],
) -> String {
    format!(
        "| `{}` | `{}` | {} | {} | {} |",
        md_code_cell(analysis),
        md_code_cell(status),
        scanned_files,
        languages,
        format_limitations(limitations)
    )
}

fn append_coverage_table(
    lines: &mut Vec<String>,
    rows: impl IntoIterator<Item = String>,
    empty_note: Option<String>,
) {
    let mut iter = rows.into_iter().peekable();
    if iter.peek().is_none() {
        if let Some(note) = empty_note {
            lines.extend([
                "### Coverage receipts".to_string(),
                String::new(),
                note,
                String::new(),
            ]);
        }
        return;
    }
    lines.extend([
        "### Coverage receipts".to_string(),
        String::new(),
        "| Analysis | Status | Scanned files | Languages | Limitations |".to_string(),
        "| --- | --- | --- | --- | --- |".to_string(),
    ]);
    lines.extend(iter);
    lines.push(String::new());
}

#[cfg(test)]
fn test_summary_cmd(mode: SummaryMode, exit_code: Option<i32>, advisory: bool) -> SummaryCommand {
    let input = match mode {
        SummaryMode::Check => PathBuf::from("check.json"),
        SummaryMode::Analyze => PathBuf::from("analyze.json"),
    };
    SummaryCommand {
        input,
        mode,
        output_file: None,
        append: false,
        findings_count_file: None,
        exit_code,
        advisory,
        analysis: None,
        sarif_file: None,
    }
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

fn format_limitations(items: &[CoverageLimitation]) -> String {
    let mut totals = BTreeMap::<&str, usize>::new();
    for lim in items {
        if lim.code.is_empty() || lim.count == 0 {
            continue;
        }
        *totals.entry(lim.code.as_str()).or_insert(0) += lim.count;
    }
    if totals.is_empty() {
        "none".to_string()
    } else {
        totals
            .iter()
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
