use std::collections::BTreeSet;
use std::path::Path;

use anyhow::Result;
use reforge_engine::api::is_test_path;
use reforge_engine::api::syntax::{
    AssertionHit, ParsedSource, RustTestItemKind, RustTestSummary, find_test_skip_lines_for_path,
    strip_comments_and_strings_for_path,
};

use super::super::CheckEvalContext;
#[cfg(test)]
use super::super::git_diff::LineRange;
use super::super::git_diff::{
    ChangedFile, RemovedLine, group_contiguous_added, line_in_spans, slice_added_lines_from_source,
};
use super::super::output::CheckFinding;
use super::super::rules::TEST_WEAKENING_RULE;
use super::guard_finding;

mod assertions;
mod rust_attrs;

use assertions::{
    collect_added_assertions, collect_removed_assertions, count_real_assertions_in_spans,
};
use rust_attrs::{check_rust_test_attribute_weakening, test_module_count};

pub(super) fn evaluate_test_weakening(
    ctx: &CheckEvalContext<'_>,
    out: &mut Vec<CheckFinding>,
) -> Result<()> {
    for file in ctx.scope.files.values() {
        if ctx.is_excluded(&file.path) {
            check_renamed_away_tests(ctx, file, true, out)?;
            continue;
        }
        let is_test = is_test_path(Path::new(&file.path));
        if !is_test {
            check_renamed_away_tests(ctx, file, false, out)?;
            if !file.path.ends_with(".rs") {
                continue;
            }
        }
        let old_parsed = ctx.existing_base_parsed(file)?;
        let new_parsed = ctx.existing_target_parsed(file)?;
        if is_test {
            check_test_file_weakening(old_parsed.as_deref(), new_parsed.as_deref(), file, out);
        } else {
            check_rust_inline_test_weakening(
                old_parsed.as_deref(),
                new_parsed.as_deref(),
                file,
                out,
            );
        }
    }
    Ok(())
}

fn check_renamed_away_tests(
    ctx: &CheckEvalContext<'_>,
    file: &ChangedFile,
    dest_is_excluded: bool,
    out: &mut Vec<CheckFinding>,
) -> Result<()> {
    let Some(old_path) = file.rename_source_path() else {
        return Ok(());
    };
    if ctx.is_excluded(old_path) {
        return Ok(());
    }
    if is_test_path(Path::new(old_path)) {
        let target_desc = if dest_is_excluded {
            "excluded/non-test"
        } else {
            "non-test"
        };
        out.push(guard_finding(
            TEST_WEAKENING_RULE,
            "test_file_deleted",
            &file.path,
            1,
            format!("Diff renames test file `{old_path}` to {target_desc} path `{}`", file.path),
            "Do not rename test files out of test scope to bypass test checks; keep tests discoverable and fix the implementation or update assertions honestly.",
        ));
    } else if (dest_is_excluded || !file.path.ends_with(".rs")) && old_path.ends_with(".rs") {
        let has_inline = ctx
            .existing_base_parsed(file)?
            .is_some_and(|parsed| has_inline_rust_tests(parsed.rust_test_summary()));
        if has_inline {
            let target_desc = if dest_is_excluded {
                "excluded"
            } else {
                "non-Rust"
            };
            out.push(guard_finding(
                TEST_WEAKENING_RULE,
                "test_file_deleted",
                &file.path,
                1,
                format!(
                    "Diff renames Rust file `{old_path}` containing inline tests to {target_desc} path `{}`",
                    file.path
                ),
                "Do not rename Rust files containing inline tests into excluded or non-Rust paths to bypass test checks.",
            ));
        }
    }
    Ok(())
}

fn push_deleted_test_finding(
    path: &str,
    subject: &str,
    removed_real: usize,
    action: &str,
    out: &mut Vec<CheckFinding>,
) {
    let message = if removed_real > 0 {
        format!("Diff deletes {subject} (removing {removed_real} test assertion(s))")
    } else {
        format!("Diff deletes {subject}")
    };
    out.push(guard_finding(
        TEST_WEAKENING_RULE,
        "test_file_deleted",
        path,
        1,
        message,
        action,
    ));
}

fn count_removed_real_assertions(
    old_parsed: Option<&ParsedSource>,
    path: &str,
    removed_lines: &[RemovedLine],
    allowed_spans: Option<&[(usize, usize)]>,
) -> usize {
    collect_removed_assertions(old_parsed, path, removed_lines, allowed_spans)
        .into_iter()
        .filter(|h| !h.is_vacuous)
        .count()
}

fn has_inline_rust_tests(summary: &RustTestSummary) -> bool {
    !summary.functions.is_empty()
        || summary.items.iter().any(|i| {
            matches!(
                i.kind,
                RustTestItemKind::TestModule | RustTestItemKind::TestFunction
            )
        })
}

enum TestHunkScope<'a> {
    WholeFile,
    InlineRust {
        skip_added: &'a [(usize, String)],
        assertion_added: &'a [(usize, String)],
        removed: &'a [RemovedLine],
        spans: SpanPair<'a>,
    },
}

fn evaluate_test_hunks(
    old_parsed: Option<&ParsedSource>,
    new_parsed: Option<&ParsedSource>,
    file: &ChangedFile,
    scope: TestHunkScope<'_>,
    out: &mut Vec<CheckFinding>,
) {
    let (skip_added, assertion_added, removed_lines, spans, is_whole_file) = match scope {
        TestHunkScope::WholeFile => (
            file.added_lines.as_slice(),
            file.added_lines.as_slice(),
            file.removed_lines.as_slice(),
            None,
            true,
        ),
        TestHunkScope::InlineRust {
            skip_added,
            assertion_added,
            removed,
            spans,
        } => (skip_added, assertion_added, removed, Some(spans), false),
    };
    let findings_before = out.len();
    let stripped = new_parsed.map(ParsedSource::strip_comments_and_strings);
    let skip_lines = check_test_skip_directives(stripped, &file.path, skip_added, out);
    let assertions_deleted = check_assertions(
        old_parsed,
        new_parsed,
        file,
        assertion_added,
        removed_lines,
        spans,
        out,
    );
    if !file.is_deleted
        && file.path.ends_with(".rs")
        && let (Some(old_p), Some(new_p)) = (old_parsed, new_parsed)
    {
        let had_prior_findings = out.len() > findings_before;
        let flag_outer_deletions = if is_whole_file {
            !had_prior_findings
        } else {
            !assertions_deleted
        };
        check_rust_test_attribute_weakening(
            file,
            old_p,
            new_p,
            &skip_lines,
            had_prior_findings,
            flag_outer_deletions,
            out,
        );
    }
}

fn check_test_file_weakening(
    old_parsed: Option<&ParsedSource>,
    new_parsed: Option<&ParsedSource>,
    file: &ChangedFile,
    out: &mut Vec<CheckFinding>,
) {
    if file.is_deleted {
        let removed_real =
            count_removed_real_assertions(old_parsed, &file.path, &file.removed_lines, None);
        push_deleted_test_finding(
            &file.path,
            &format!("test file {}", file.path),
            removed_real,
            "Do not delete test files to bypass failing tests; fix the implementation or update assertions honestly.",
            out,
        );
        return;
    }
    if !file.has_hunk_data {
        return;
    }
    evaluate_test_hunks(old_parsed, new_parsed, file, TestHunkScope::WholeFile, out);
}

fn check_rust_inline_test_weakening(
    old_parsed: Option<&ParsedSource>,
    new_parsed: Option<&ParsedSource>,
    file: &ChangedFile,
    out: &mut Vec<CheckFinding>,
) {
    if !file.has_hunk_data && !file.is_deleted {
        return;
    }
    let new_parsed = (!file.is_deleted).then_some(new_parsed).flatten();
    let old_summary = old_parsed.map(ParsedSource::rust_test_summary);
    let new_summary = new_parsed.map(ParsedSource::rust_test_summary);
    let old_items = old_summary.map_or(&[][..], |s| s.items.as_slice());
    let new_items = new_summary.map_or(&[][..], |s| s.items.as_slice());
    let old_fns = old_summary.map_or(&[][..], |s| s.functions.as_slice());
    let new_fns = new_summary.map_or(&[][..], |s| s.functions.as_slice());
    let old_spans = old_summary.map(|s| s.combined_spans()).unwrap_or_default();
    let new_spans = new_summary.map(|s| s.combined_spans()).unwrap_or_default();

    let inline_removed: Vec<RemovedLine> = if old_parsed.is_some() {
        file.removed_lines
            .iter()
            .filter(|r| line_in_spans(r.old_line, &old_spans))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };

    if file.is_deleted && old_summary.is_some_and(has_inline_rust_tests) {
        let removed_real = count_removed_real_assertions(
            old_parsed,
            &file.path,
            &inline_removed,
            Some(&old_spans),
        );
        push_deleted_test_finding(
            &file.path,
            &format!("Rust file {} containing inline tests", file.path),
            removed_real,
            "Do not delete files containing inline tests to bypass failing tests; keep tests and fix the implementation or update assertions honestly.",
            out,
        );
        return;
    }

    let old_test_hunks: BTreeSet<usize> = inline_removed.iter().map(|r| r.hunk_index).collect();
    let inline_assertion_added: Vec<(usize, String)> = file
        .added_lines
        .iter()
        .filter(|(l, _)| line_in_spans(*l, &new_spans))
        .cloned()
        .collect();
    let inline_skip_added: Vec<(usize, String)> = file
        .added_lines
        .iter()
        .filter(|(l, _)| {
            line_in_spans(*l, &new_spans)
                || old_test_hunks
                    .iter()
                    .any(|&idx| file.ranges.get(idx).is_some_and(|r| r.contains(*l)))
        })
        .cloned()
        .collect();

    let active_shrank = new_fns.len() < old_fns.len()
        || test_module_count(new_items) < test_module_count(old_items);
    if inline_skip_added.is_empty()
        && inline_assertion_added.is_empty()
        && inline_removed.is_empty()
        && !active_shrank
        && (old_fns.is_empty() || file.added_lines.is_empty())
    {
        return;
    }

    evaluate_test_hunks(
        old_parsed,
        new_parsed,
        file,
        TestHunkScope::InlineRust {
            skip_added: &inline_skip_added,
            assertion_added: &inline_assertion_added,
            removed: &inline_removed,
            spans: (&old_spans, &new_spans),
        },
        out,
    );
}

fn extract_sanitized_added_lines(
    stripped_source: Option<&str>,
    rel_path: &str,
    added_lines: &[(usize, String)],
) -> Vec<(usize, String)> {
    if let Some(stripped) = stripped_source {
        return slice_added_lines_from_source(stripped, added_lines);
    }

    let path = Path::new(rel_path);
    let mut out = Vec::with_capacity(added_lines.len());
    for (start_line, chunk) in group_contiguous_added(added_lines) {
        let stripped = strip_comments_and_strings_for_path(path, &chunk);
        for (offset, line) in stripped.split('\n').enumerate() {
            out.push((start_line + offset, line.to_string()));
        }
    }
    out
}

fn check_test_skip_directives(
    stripped_source: Option<&str>,
    path: &str,
    added_lines: &[(usize, String)],
    out: &mut Vec<CheckFinding>,
) -> BTreeSet<usize> {
    if added_lines.is_empty() {
        return BTreeSet::new();
    }
    let sanitized = extract_sanitized_added_lines(stripped_source, path, added_lines);
    let reported = find_test_skip_lines_for_path(Path::new(path), &sanitized);
    for &line_no in &reported {
        out.push(guard_finding(
            TEST_WEAKENING_RULE,
            "test_skip_added",
            path,
            line_no,
            format!("Diff adds a skipped/ignored test directive in {path}:{line_no}"),
            "Fix the failing behavior or test expectation instead of skipping tests.",
        ));
    }
    reported
}

type SpanPair<'a> = (&'a [(usize, usize)], &'a [(usize, usize)]);

fn check_assertions(
    old_parsed: Option<&ParsedSource>,
    new_parsed: Option<&ParsedSource>,
    file: &ChangedFile,
    added_lines: &[(usize, String)],
    removed_lines: &[RemovedLine],
    spans: Option<SpanPair<'_>>,
    out: &mut Vec<CheckFinding>,
) -> bool {
    let (old_spans, new_spans) = match spans {
        Some((old, new)) => (Some(old), Some(new)),
        None => (None, None),
    };
    let (mut added_real, mut added_vacuous) = (0usize, 0usize);
    for hit in collect_added_assertions(new_parsed, &file.path, added_lines, new_spans) {
        if hit.is_vacuous {
            added_vacuous += 1;
            out.push(guard_finding(
                TEST_WEAKENING_RULE,
                "vacuous_assertion",
                &file.path,
                hit.line,
                format!(
                    "Diff adds a tautological assertion in {}:{}",
                    file.path, hit.line
                ),
                "Assert real behavioral postconditions instead of constant tautologies.",
            ));
        } else {
            added_real += 1;
        }
    }
    if file.is_new || removed_lines.is_empty() {
        return false;
    }

    let removed_real_hits: Vec<AssertionHit> =
        collect_removed_assertions(old_parsed, &file.path, removed_lines, old_spans)
            .into_iter()
            .filter(|h| !h.is_vacuous)
            .collect();
    let removed_real = removed_real_hits.len();
    let actual_net_loss = count_real_assertions_in_spans(old_parsed, old_spans)
        .zip(count_real_assertions_in_spans(new_parsed, new_spans))
        .map(|(old_count, new_count)| old_count.saturating_sub(new_count));
    let anchor_line = removed_real_hits
        .first()
        .map(|hit| {
            removed_lines
                .iter()
                .find(|r| r.old_line >= hit.line && r.old_line <= hit.end_line)
                .map_or(hit.line, |r| r.new_anchor)
                .max(1)
        })
        .unwrap_or(1);

    let effective_loss = actual_net_loss.map_or(removed_real.saturating_sub(added_real), |loss| {
        removed_real.min(loss)
    });
    if removed_real >= 1
        && added_real == 0
        && added_vacuous > 0
        && actual_net_loss.is_none_or(|loss| loss >= 1)
    {
        out.push(guard_finding(
            TEST_WEAKENING_RULE,
            "assertions_deleted",
            &file.path,
            anchor_line,
            format!(
                "Diff replaces {effective_loss} real test assertion(s) with vacuous assertion(s) in {}",
                file.path
            ),
            "Preserve or replace behavioral assertions instead of substituting tautologies.",
        ));
        return true;
    }
    if effective_loss >= 2 {
        let message = if added_real == 0 {
            format!(
                "Diff removes {effective_loss} test assertions in {} without adding replacements",
                file.path
            )
        } else {
            format!(
                "Diff removes {removed_real} test assertions while adding only {added_real} real replacement(s) in {} (net loss: {effective_loss})",
                file.path
            )
        };
        out.push(guard_finding(
            TEST_WEAKENING_RULE,
            "assertions_deleted",
            &file.path,
            anchor_line,
            message,
            "Preserve or replace behavioral assertions instead of deleting test checks.",
        ));
        return true;
    }
    false
}

#[cfg(test)]
mod tests;
