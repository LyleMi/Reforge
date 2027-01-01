use std::collections::BTreeSet;
use std::path::Path;

use reforge_engine::api::syntax::{AssertionHit, ParsedSource, collect_snippet_assertions};

use crate::check::git_diff::{
    RemovedLine, group_contiguous_added, group_removed_hunks_with_start,
    slice_added_lines_from_source, span_overlaps_any,
};

pub(super) fn collect_added_assertions(
    source: Option<&ParsedSource>,
    rel_path: &str,
    added_lines: &[(usize, String)],
    allowed_spans: Option<&[(usize, usize)]>,
) -> Vec<AssertionHit> {
    if added_lines.is_empty() {
        return Vec::new();
    }
    collect_assertions_for_lines(
        source,
        rel_path,
        allowed_spans,
        |parsed| {
            slice_added_lines_from_source(parsed.strip_comments(), added_lines)
                .into_iter()
                .filter(|(_, text)| !text.trim().is_empty())
                .map(|(line_no, _)| line_no)
                .collect()
        },
        || group_contiguous_added(added_lines),
    )
}

pub(super) fn collect_removed_assertions(
    source: Option<&ParsedSource>,
    rel_path: &str,
    removed_lines: &[RemovedLine],
    allowed_spans: Option<&[(usize, usize)]>,
) -> Vec<AssertionHit> {
    if removed_lines.is_empty() {
        return Vec::new();
    }
    collect_assertions_for_lines(
        source,
        rel_path,
        allowed_spans,
        |_| removed_lines.iter().map(|rem| rem.old_line).collect(),
        || group_removed_hunks_with_start(removed_lines),
    )
}

fn collect_assertions_for_lines(
    source: Option<&ParsedSource>,
    rel_path: &str,
    allowed_spans: Option<&[(usize, usize)]>,
    build_line_set: impl FnOnce(&ParsedSource) -> BTreeSet<usize>,
    build_chunks: impl FnOnce() -> Vec<(usize, String)>,
) -> Vec<AssertionHit> {
    if let Some(parsed) = source {
        let assertions = parsed.collect_assertions();
        let target_lines = build_line_set(parsed);
        return assertions
            .iter()
            .filter(|hit| {
                allowed_spans.is_none_or(|spans| span_overlaps_any(hit.line, hit.end_line, spans))
                    && target_lines.range(hit.line..=hit.end_line).next().is_some()
            })
            .cloned()
            .collect();
    }

    let path = Path::new(rel_path);
    let mut hits = Vec::new();
    for (start_line, chunk) in build_chunks() {
        for hit in collect_snippet_assertions(path, &chunk) {
            hits.push(AssertionHit {
                line: start_line + hit.line.saturating_sub(1),
                end_line: start_line + hit.end_line.saturating_sub(1),
                is_vacuous: hit.is_vacuous,
            });
        }
    }
    hits
}

pub(super) fn count_real_assertions_in_spans(
    source: Option<&ParsedSource>,
    allowed_spans: Option<&[(usize, usize)]>,
) -> Option<usize> {
    Some(
        source?
            .collect_assertions()
            .iter()
            .filter(|hit| {
                !hit.is_vacuous
                    && allowed_spans
                        .is_none_or(|spans| span_overlaps_any(hit.line, hit.end_line, spans))
            })
            .count(),
    )
}
