use std::collections::BTreeSet;
use std::path::Path;

use reforge_engine::api::syntax::{AssertionHit, collect_assertions, collect_snippet_assertions};

use crate::check::diff_lines::group_contiguous_added;

pub(super) fn collect_added_assertions(
    root: Option<&Path>,
    rel_path: &str,
    added_lines: &[(usize, String)],
) -> Vec<AssertionHit> {
    if added_lines.is_empty() {
        return Vec::new();
    }
    let path = Path::new(rel_path);
    if let Some(source) = root.and_then(|base| std::fs::read_to_string(base.join(path)).ok()) {
        let added_set: BTreeSet<usize> = added_lines.iter().map(|(line_no, _)| *line_no).collect();
        return collect_assertions(path, &source)
            .into_iter()
            .filter(|hit| added_set.range(hit.line..=hit.end_line).next().is_some())
            .collect();
    }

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
    rel_path: &str,
    removed_lines: &[(usize, String)],
) -> Vec<AssertionHit> {
    if removed_lines.is_empty() {
        return Vec::new();
    }
    let path = Path::new(rel_path);
    let mut hits = Vec::new();
    for chunk in group_removed_hunks(removed_lines) {
        hits.extend(collect_snippet_assertions(path, &chunk));
    }
    hits
}

#[cfg(test)]
pub(super) fn is_vacuous_assertion(path: &str, snippet: &str) -> bool {
    collect_snippet_assertions(Path::new(path), snippet)
        .iter()
        .any(|hit| hit.is_vacuous)
}

fn group_removed_hunks(lines: &[(usize, String)]) -> Vec<String> {
    let mut groups: Vec<String> = Vec::new();
    let mut prev_anchor: Option<usize> = None;
    for (anchor, text) in lines {
        let same_hunk = prev_anchor.is_some_and(|prev| *anchor <= prev + 1);
        if same_hunk && let Some(chunk) = groups.last_mut() {
            chunk.push('\n');
            chunk.push_str(text);
        } else {
            groups.push(text.clone());
        }
        prev_anchor = Some(*anchor);
    }
    groups
}
