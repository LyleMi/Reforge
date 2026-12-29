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
            let source = (!file.is_deleted)
                .then(|| ctx.scope.read_target_file(&file.path))
                .flatten();
            check_test_file_weakening(source.as_deref(), file, out);
        } else {
            if let Some(old_path) = file.renamed_from.as_deref()
                && is_test_path(Path::new(old_path))
            {
                out.push(guard_finding(
                    TEST_WEAKENING_RULE,
                    "test_file_deleted",
                    &file.path,
                    1,
                    format!(
                        "Diff renames test file `{old_path}` to non-test path `{}`",
                        file.path
                    ),
                    "Do not rename test files out of test scope to bypass test checks; keep tests discoverable and fix the implementation or update assertions honestly.",
                ));
            }
            if file.path.ends_with(".rs") {
                let source = (!file.is_deleted)
                    .then(|| ctx.scope.read_target_file(&file.path))
                    .flatten();
                check_rust_inline_test_weakening(source.as_deref(), file, out);
            }
        }
    }
    Ok(())
}

#[derive(Default)]
struct AddedAssertionCounts {
    real: usize,
    vacuous: usize,
}

fn check_test_file_weakening(
    source: Option<&str>,
    file: &ChangedFile,
    out: &mut Vec<CheckFinding>,
) {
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
        source,
        &file.path,
        file.is_new,
        &file.added_lines,
        &file.removed_lines,
        out,
    );
}

fn check_rust_inline_test_weakening(
    source: Option<&str>,
    file: &ChangedFile,
    out: &mut Vec<CheckFinding>,
) {
    if !file.has_hunk_data {
        return;
    }
    let test_spans = if file.is_deleted {
        Vec::new()
    } else {
        source.map(inline_rust_test_spans).unwrap_or_default()
    };

    let inline_added: Vec<(usize, String)> = file
        .added_lines
        .iter()
        .filter(|(line_no, _)| line_in_spans(*line_no, &test_spans))
        .cloned()
        .collect();

    let inline_removed = collect_inline_rust_removed_lines(&file.removed_lines, &test_spans);

    if inline_added.is_empty() && inline_removed.is_empty() {
        return;
    }

    check_test_hunk_weakening(
        source,
        &file.path,
        file.is_new,
        &inline_added,
        &inline_removed,
        out,
    );
}

fn collect_inline_rust_removed_lines(
    removed_lines: &[(usize, String)],
    test_spans: &[(usize, usize)],
) -> Vec<(usize, String)> {
    let mut inline_removed = Vec::new();
    let mut hunk_start = 0usize;
    while hunk_start < removed_lines.len() {
        let mut hunk_end = hunk_start + 1;
        while hunk_end < removed_lines.len()
            && removed_lines[hunk_end].0 <= removed_lines[hunk_end - 1].0 + 1
        {
            hunk_end += 1;
        }
        let hunk = &removed_lines[hunk_start..hunk_end];
        let near_existing = hunk
            .iter()
            .any(|(anchor, _)| line_near_spans(*anchor, test_spans));
        if near_existing {
            inline_removed.extend(
                hunk.iter()
                    .filter(|(anchor, _)| line_near_spans(*anchor, test_spans))
                    .cloned(),
            );
        } else if let Some(first_attr) = hunk
            .iter()
            .position(|(_, text)| is_rust_test_attribute_line(text.trim()))
        {
            inline_removed.extend_from_slice(&hunk[first_attr..]);
        }
        hunk_start = hunk_end;
    }
    inline_removed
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
    source: Option<&str>,
    path: &str,
    is_new: bool,
    added_lines: &[(usize, String)],
    removed_lines: &[(usize, String)],
    out: &mut Vec<CheckFinding>,
) {
    for (line_no, sanitized) in
        sanitize_added_lines(source, path, added_lines, strip_comments_and_strings_for_path)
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
    for hit in collect_added_assertions(source, path, added_lines) {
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
