use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use anyhow::Result;
use reforge_engine::api::SPAN_METRIC_NAMES;
use reforge_schema::{BaselineState, Evidence, Issue, Report, Subject};

use super::ParsedSourceCache;
use super::git_diff::{ChangedFile, DiffScope};
use super::output::{MatchedIssue, UnknownBaselineEntry};
use super::rules::{
    EXTRA_CROSS_FILE_RULES, FILE_GROWTH_RULES, SHARED_REUSE_RULES, SYMBOL_BODY_RULES,
};

const LINE_PROXIMITY_MARGIN: usize = 5;

pub(super) struct FilteredIssues<'a> {
    pub(super) matched: Vec<MatchedIssue<'a>>,
    pub(super) skipped_preexisting: usize,
    pub(super) unknown_baseline: Vec<UnknownBaselineEntry>,
}

pub(super) fn filter_report<'a>(
    report: &'a Report,
    scope: &DiffScope,
    baseline: Option<&Report>,
    root: &Path,
    parsed_cache: &ParsedSourceCache,
) -> Result<FilteredIssues<'a>> {
    let mut matched = Vec::new();
    let mut skipped_preexisting = 0;
    let mut unknown = BTreeSet::<UnknownBaselineEntry>::new();

    let baseline_issues: HashMap<&str, &Issue> = baseline
        .map(|base| {
            for (issue_id, reason) in report.baseline_comparability_unknowns(base) {
                unknown.insert(UnknownBaselineEntry { issue_id, reason });
            }
            for issue in base.issues.iter().filter(|i| issue_touches_scope(i, scope)) {
                if let Some(e) = report
                    .baseline_entry(&issue.id)
                    .filter(|e| e.state == BaselineState::Unknown)
                {
                    unknown.insert(UnknownBaselineEntry {
                        issue_id: issue.id.clone(),
                        reason: e.unknown_reason().to_owned(),
                    });
                }
            }
            base.issues.iter().map(|i| (i.id.as_str(), i)).collect()
        })
        .unwrap_or_default();

    for issue in &report.issues {
        if !issue_touches_scope(issue, scope) {
            skipped_preexisting += 1;
            continue;
        }
        if baseline.is_some() {
            classify_baseline_issue(
                report,
                issue,
                &baseline_issues,
                &mut matched,
                &mut skipped_preexisting,
                &mut unknown,
            );
        } else if let Some(entry) = match_issue_diff_semantics(issue, scope, root, parsed_cache)? {
            matched.push(entry);
        } else {
            skipped_preexisting += 1;
        }
    }

    Ok(FilteredIssues {
        matched,
        skipped_preexisting,
        unknown_baseline: unknown.into_iter().collect(),
    })
}

fn classify_baseline_issue<'a>(
    report: &Report,
    issue: &'a Issue,
    baseline_issues: &HashMap<&str, &Issue>,
    matched: &mut Vec<MatchedIssue<'a>>,
    skipped_preexisting: &mut usize,
    unknown: &mut BTreeSet<UnknownBaselineEntry>,
) {
    match report.baseline_entry(&issue.id) {
        Some(item) if item.state == BaselineState::New => matched.push(MatchedIssue {
            issue,
            evidence: issue.evidence.iter().collect(),
        }),
        Some(item) if item.state == BaselineState::Updated => {
            let changed =
                diff_updated_evidence(issue, baseline_issues.get(issue.id.as_str()).copied());
            if changed.is_empty() && !issue.evidence.is_empty() {
                *skipped_preexisting += 1;
            } else {
                matched.push(MatchedIssue {
                    issue,
                    evidence: changed,
                });
            }
        }
        Some(item) if item.state == BaselineState::Unchanged => *skipped_preexisting += 1,
        _ => {
            let reason = report
                .unknown_baseline_reason(&issue.id)
                .unwrap_or("baseline_state_unknown");
            unknown.insert(UnknownBaselineEntry {
                issue_id: issue.id.clone(),
                reason: reason.to_string(),
            });
        }
    }
}

fn diff_updated_evidence<'a>(issue: &'a Issue, baseline: Option<&Issue>) -> Vec<&'a Evidence> {
    let Some(base) = baseline.filter(|b| !issue.evidence.is_empty() && issue.kind == b.kind) else {
        return issue.evidence.iter().collect();
    };
    let mut used = vec![false; base.evidence.len()];
    let mut changed = Vec::new();
    for ev in &issue.evidence {
        if let Some(idx) = base
            .evidence
            .iter()
            .enumerate()
            .position(|(i, base_ev)| !used[i] && ev.is_canonically_equivalent(base_ev))
        {
            used[idx] = true;
        } else {
            changed.push(ev);
        }
    }
    changed
}

pub(super) fn issue_touches_scope(issue: &Issue, scope: &DiffScope) -> bool {
    subject_touches_scope(&issue.subject, scope)
        || issue
            .evidence
            .iter()
            .any(|ev| evidence_touches_scope(ev, scope))
}

fn subject_touches_scope(subject: &Subject, scope: &DiffScope) -> bool {
    match subject {
        Subject::Repository => !scope.is_empty(),
        Subject::Directory { entity } => scope.has_file_in_dir(&entity.path, |_| true),
        Subject::File { entity } | Subject::Symbol { entity } => scope.contains_path(&entity.path),
        Subject::Group { members } => members.iter().any(|m| scope.contains_path(&m.path)),
    }
}

fn evidence_touches_scope(evidence: &Evidence, scope: &DiffScope) -> bool {
    evidence
        .locations
        .iter()
        .any(|loc| scope.contains_path(&loc.path))
}

fn is_new_or_hunkless(file: &ChangedFile) -> bool {
    file.is_new || !file.has_hunk_data
}

fn container_subject_matches_diff(subject: &Subject, scope: &DiffScope) -> Option<bool> {
    match subject {
        Subject::Repository => Some(scope.files.values().any(is_new_or_hunkless)),
        Subject::Directory { entity } => {
            Some(scope.has_file_in_dir(&entity.path, is_new_or_hunkless))
        }
        _ => None,
    }
}

fn match_issue_diff_semantics<'a>(
    issue: &'a Issue,
    scope: &DiffScope,
    root: &Path,
    parsed_cache: &ParsedSourceCache,
) -> Result<Option<MatchedIssue<'a>>> {
    if issue.evidence.is_empty() {
        let matches = container_subject_matches_diff(&issue.subject, scope).unwrap_or_else(|| {
            match &issue.subject {
                Subject::Group { .. } => true,
                Subject::File { entity } | Subject::Symbol { entity } => {
                    scope.contains_path(&entity.path)
                }
                Subject::Repository | Subject::Directory { .. } => unreachable!(),
            }
        });
        return Ok(matches.then_some(MatchedIssue {
            issue,
            evidence: Vec::new(),
        }));
    }

    let mut evidence = Vec::new();
    for ev in &issue.evidence {
        if evidence_matches_diff_semantics(issue, ev, scope, root, parsed_cache)? {
            evidence.push(ev);
        }
    }
    Ok((!evidence.is_empty()).then_some(MatchedIssue { issue, evidence }))
}

fn evidence_matches_diff_semantics(
    issue: &Issue,
    evidence: &Evidence,
    scope: &DiffScope,
    root: &Path,
    parsed_cache: &ParsedSourceCache,
) -> Result<bool> {
    let is_cross_file = matches!(issue.subject, Subject::Group { .. })
        || SHARED_REUSE_RULES.contains(&evidence.rule.as_str())
        || EXTRA_CROSS_FILE_RULES.contains(&evidence.rule.as_str());
    if is_cross_file {
        return Ok(matches!(issue.subject, Subject::Group { .. })
            || evidence.locations.is_empty()
            || evidence_touches_scope(evidence, scope)
            || subject_touches_scope(&issue.subject, scope));
    }
    if let Some(matches) = container_subject_matches_diff(&issue.subject, scope) {
        return Ok(matches);
    }
    match &issue.subject {
        Subject::File { entity } if FILE_GROWTH_RULES.contains(&evidence.rule.as_str()) => {
            let changed = scope
                .get(&entity.path)
                .or_else(|| evidence.locations.iter().find_map(|l| scope.get(&l.path)));
            Ok(changed.is_some_and(|c| is_new_or_hunkless(c) || c.net_lines > 0))
        }
        Subject::File { .. } | Subject::Symbol { .. } => {
            single_evidence_overlaps_hunks(issue, evidence, scope, root, parsed_cache)
        }
        Subject::Group { .. } | Subject::Repository | Subject::Directory { .. } => Ok(true),
    }
}

fn single_evidence_overlaps_hunks(
    issue: &Issue,
    evidence: &Evidence,
    scope: &DiffScope,
    root: &Path,
    parsed_cache: &ParsedSourceCache,
) -> Result<bool> {
    if evidence.locations.is_empty() {
        return Ok(subject_touches_scope(&issue.subject, scope));
    }
    let is_symbol_issue = matches!(issue.subject, Subject::Symbol { .. });
    let explicit_span = evidence
        .measurements
        .iter()
        .find(|m| {
            SPAN_METRIC_NAMES.contains(&m.name.as_str()) && m.value.is_finite() && m.value > 1.0
        })
        .map(|m| m.value.ceil() as usize);

    for location in &evidence.locations {
        let Some(changed) = scope.get(&location.path) else {
            continue;
        };
        let span = match explicit_span {
            Some(span) => span,
            None => match location.line {
                Some(start)
                    if is_symbol_issue
                        || location.symbol.is_some()
                        || SYMBOL_BODY_RULES.contains(&evidence.rule.as_str()) =>
                {
                    infer_source_symbol_span(scope, root, &location.path, start, parsed_cache)?
                        .unwrap_or(1)
                }
                _ => 1,
            },
        };
        let overlaps = match location.line {
            None => true,
            Some(start) => changed.touches_span(
                start,
                start.saturating_add(span.saturating_sub(1)),
                LINE_PROXIMITY_MARGIN,
            ),
        };
        if overlaps {
            return Ok(true);
        }
    }
    Ok(false)
}

fn infer_source_symbol_span(
    scope: &DiffScope,
    root: &Path,
    rel_path: &str,
    start_line: usize,
    parsed_cache: &ParsedSourceCache,
) -> Result<Option<usize>> {
    Ok(parsed_cache
        .target(scope, root, rel_path)?
        .and_then(|parsed| parsed.symbol_line_span(start_line)))
}

#[cfg(test)]
mod tests;
