use std::collections::BTreeSet;
use std::path::Path;

use reforge_engine::api::syntax::{AssertionHit, ParsedSource, collect_snippet_assertions};

use crate::check::diff_lines::group_contiguous_added;
use crate::check::git_diff::RemovedLine;

pub(super) fn collect_added_assertions(
    parsed: Option<&ParsedSource>,
    rel_path: &str,
    added_lines: &[(usize, String)],
    allowed_spans: Option<&[(usize, usize)]>,
) -> Vec<AssertionHit> {
    if added_lines.is_empty() {
        return Vec::new();
    }
    if let Some(parsed) = parsed {
        let stripped = parsed.strip_comments();
        let stripped_lines: Vec<&str> = stripped.lines().collect();
        let added_set: BTreeSet<usize> = added_lines
            .iter()
            .filter(|(line_no, _)| {
                stripped_lines
                    .get(line_no.saturating_sub(1))
                    .is_some_and(|text| !text.trim().is_empty())
            })
            .map(|(line_no, _)| *line_no)
            .collect();
        return parsed
            .collect_assertions()
            .into_iter()
            .filter(|hit| {
                allowed_spans.is_none_or(|spans| span_overlaps_any(hit.line, hit.end_line, spans))
                    && added_set.range(hit.line..=hit.end_line).next().is_some()
            })
            .collect();
    }

    let path = Path::new(rel_path);
    let mut hits = Vec::new();
    for (start_line, chunk) in group_contiguous_added(added_lines) {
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

pub(super) fn collect_removed_assertions(
    old_parsed: Option<&ParsedSource>,
    rel_path: &str,
    removed_lines: &[RemovedLine],
    allowed_spans: Option<&[(usize, usize)]>,
) -> Vec<AssertionHit> {
    if removed_lines.is_empty() {
        return Vec::new();
    }
    if let Some(parsed) = old_parsed {
        let removed_set: BTreeSet<usize> = removed_lines.iter().map(|rem| rem.old_line).collect();
        return parsed
            .collect_assertions()
            .into_iter()
            .filter(|hit| {
                allowed_spans.is_none_or(|spans| span_overlaps_any(hit.line, hit.end_line, spans))
                    && removed_set.range(hit.line..=hit.end_line).next().is_some()
            })
            .collect();
    }

    let path = Path::new(rel_path);
    let mut hits = Vec::new();
    for (start_old_line, chunk) in group_removed_hunks_with_start(removed_lines) {
        for hit in collect_snippet_assertions(path, &chunk) {
            hits.push(AssertionHit {
                line: start_old_line + hit.line.saturating_sub(1),
                end_line: start_old_line + hit.end_line.saturating_sub(1),
                is_vacuous: hit.is_vacuous,
            });
        }
    }
    hits
}

pub(super) fn count_real_assertions_in_spans(
    parsed: &ParsedSource,
    allowed_spans: Option<&[(usize, usize)]>,
) -> usize {
    parsed
        .collect_assertions()
        .into_iter()
        .filter(|hit| {
            !hit.is_vacuous
                && allowed_spans
                    .is_none_or(|spans| span_overlaps_any(hit.line, hit.end_line, spans))
        })
        .count()
}

fn span_overlaps_any(start: usize, end: usize, spans: &[(usize, usize)]) -> bool {
    spans.iter().any(|&(s, e)| start <= e && end >= s)
}

pub(super) fn group_removed_hunks_with_start(lines: &[RemovedLine]) -> Vec<(usize, String)> {
    let mut groups: Vec<(usize, String)> = Vec::new();
    let mut prev: Option<(usize, usize)> = None;
    for line in lines {
        let same_hunk = prev.is_some_and(|(hunk_idx, old_line)| {
            line.hunk_index == hunk_idx && line.old_line == old_line + 1
        });
        if same_hunk && let Some((_, chunk)) = groups.last_mut() {
            chunk.push('\n');
            chunk.push_str(&line.text);
        } else {
            groups.push((line.old_line, line.text.clone()));
        }
        prev = Some((line.hunk_index, line.old_line));
    }
    groups
}
