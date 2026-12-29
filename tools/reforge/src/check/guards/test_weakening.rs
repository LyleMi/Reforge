use std::path::Path;

use anyhow::Result;
use reforge_engine::api::is_test_path;
use reforge_engine::api::syntax::{
    inline_rust_test_spans, is_rust_test_attribute_line, is_test_skip_directive,
    strip_comments_and_strings_for_path,
};

use super::super::diff_lines::sanitize_added_lines;
use super::super::git_diff::ChangedFile;
use super::super::hints::CheckFinding;
use super::super::ratchets::unignored_changed_files;
use super::super::rules::TEST_WEAKENING_RULE;
use super::{GuardContext, guard_finding};

mod vacuous;
use vacuous::{collect_added_assertions, collect_removed_assertions};

pub(super) fn evaluate_test_weakening(
    ctx: &GuardContext<'_>,
    out: &mut Vec<CheckFinding>,
) -> Result<()> {
    for file in unignored_changed_files(ctx.config, ctx.scope)? {
        if is_test_path(Path::new(&file.path)) {
            check_test_file_weakening(Some(ctx.root), file, out);
        } else if file.path.ends_with(".rs") {
            check_rust_inline_test_weakening(ctx.root, file, out);
        }
    }
    Ok(())
}

#[derive(Default)]
struct AddedAssertionCounts {
    real: usize,
    vacuous: usize,
}

fn check_test_file_weakening(root: Option<&Path>, file: &ChangedFile, out: &mut Vec<CheckFinding>) {
    if file.is_deleted {
        let removed_real = count_real_removed_assertions(&file.path, &file.removed_lines);
        let message = if removed_real > 0 {
            format!(
                "Diff deletes test file {} (removing {removed_real} test assertion(s))",
                file.path
            )
        } else {
            format!("Diff deletes test file {}", file.path)
        };
        out.push(guard_finding(
            TEST_WEAKENING_RULE,
            "test_file_deleted",
            &file.path,
            1,
            message,
            "Do not delete test files to bypass failing tests; fix the implementation or update assertions honestly.",
        ));
        return;
    }
    if !file.has_hunk_data {
        return;
    }
    check_test_hunk_weakening(
        root,
        &file.path,
        file.is_new,
        &file.added_lines,
        &file.removed_lines,
        out,
    );
}

fn check_rust_inline_test_weakening(root: &Path, file: &ChangedFile, out: &mut Vec<CheckFinding>) {
    if !file.has_hunk_data {
        return;
    }
    let test_spans = if file.is_deleted {
        Vec::new()
    } else {
        std::fs::read_to_string(root.join(&file.path))
            .map(|src| inline_rust_test_spans(&src))
            .unwrap_or_default()
    };

    let inline_added: Vec<(usize, String)> = file
        .added_lines
        .iter()
        .filter(|(line_no, _)| line_in_spans(*line_no, &test_spans))
        .cloned()
        .collect();

    let mut inline_removed: Vec<(usize, String)> = file
        .removed_lines
        .iter()
        .filter(|(anchor, _)| line_near_spans(*anchor, &test_spans))
        .cloned()
        .collect();

    if inline_removed.is_empty()
        && let Some(first_attr) = file
            .removed_lines
            .iter()
            .position(|(_, text)| is_rust_test_attribute_line(text.trim()))
    {
        inline_removed = file.removed_lines[first_attr..].to_vec();
    }

    if inline_added.is_empty() && inline_removed.is_empty() {
        return;
    }

    check_test_hunk_weakening(
        Some(root),
        &file.path,
        file.is_new,
        &inline_added,
        &inline_removed,
        out,
    );
}

fn line_in_spans(line: usize, spans: &[(usize, usize)]) -> bool {
    spans
        .iter()
        .any(|&(start, end)| line >= start && line <= end)
}

fn line_near_spans(line: usize, spans: &[(usize, usize)]) -> bool {
    spans
        .iter()
        .any(|&(start, end)| line >= start.saturating_sub(1) && line <= end + 1)
}

fn check_test_hunk_weakening(
    root: Option<&Path>,
    path: &str,
    is_new: bool,
    added_lines: &[(usize, String)],
    removed_lines: &[(usize, String)],
    out: &mut Vec<CheckFinding>,
) {
    for (line_no, sanitized) in
        sanitize_added_lines(root, path, added_lines, strip_comments_and_strings_for_path)
    {
        let trimmed = sanitized.trim();
        if !trimmed.is_empty() && is_test_skip_directive(trimmed) {
            out.push(guard_finding(
                TEST_WEAKENING_RULE,
                "test_skip_added",
                path,
                line_no,
                format!("Diff adds a skipped/ignored test directive in {path}:{line_no}"),
                "Fix the failing behavior or test expectation instead of skipping tests.",
            ));
        }
    }

    let mut added = AddedAssertionCounts::default();
    for hit in collect_added_assertions(root, path, added_lines) {
        if hit.is_vacuous {
            added.vacuous += 1;
            out.push(guard_finding(
                TEST_WEAKENING_RULE,
                "vacuous_assertion",
                path,
                hit.line,
                format!("Diff adds a tautological assertion in {path}:{}", hit.line),
                "Assert real behavioral postconditions instead of constant tautologies.",
            ));
        } else {
            added.real += 1;
        }
    }

    check_deleted_assertions(path, is_new, removed_lines, &added, out);
}

fn count_real_removed_assertions(path: &str, removed_lines: &[(usize, String)]) -> usize {
    collect_removed_assertions(path, removed_lines)
        .into_iter()
        .filter(|hit| !hit.is_vacuous)
        .count()
}

fn check_deleted_assertions(
    path: &str,
    is_new: bool,
    removed_lines: &[(usize, String)],
    added: &AddedAssertionCounts,
    out: &mut Vec<CheckFinding>,
) {
    if is_new || removed_lines.is_empty() {
        return;
    }
    let removed_real = count_real_removed_assertions(path, removed_lines);

    if removed_real >= 1 && added.real == 0 && added.vacuous > 0 {
        out.push(guard_finding(
            TEST_WEAKENING_RULE,
            "assertions_deleted",
            path,
            1,
            format!(
                "Diff replaces {removed_real} real test assertion(s) with vacuous assertion(s) in {path}"
            ),
            "Preserve or replace behavioral assertions instead of substituting tautologies.",
        ));
        return;
    }

    let net_loss = removed_real.saturating_sub(added.real);
    if net_loss >= 2 {
        let message = if added.real == 0 {
            format!(
                "Diff removes {removed_real} test assertions in {path} without adding replacements"
            )
        } else {
            format!(
                "Diff removes {removed_real} test assertions while adding only {} real replacement(s) in {path} (net loss: {net_loss})",
                added.real
            )
        };
        out.push(guard_finding(
            TEST_WEAKENING_RULE,
            "assertions_deleted",
            path,
            1,
            message,
            "Preserve or replace behavioral assertions instead of deleting test checks.",
        ));
    }
}

#[cfg(test)]
fn is_test_skip_line(path: &str, line: &str) -> bool {
    let sanitized = strip_comments_and_strings_for_path(Path::new(path), line);
    is_test_skip_directive(sanitized.trim())
}

#[cfg(test)]
mod tests;
