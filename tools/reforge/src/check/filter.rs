use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use reforge_schema::{BaselineState, Evidence, Issue, Report, Subject};

use super::git_diff::{ChangedFile, DiffScope};
use super::hints::UnknownBaselineEntry;
use super::rules::{
    EXTRA_CROSS_FILE_RULES, FILE_GROWTH_RULES, SHARED_REUSE_RULES, SYMBOL_BODY_RULES,
};

const LINE_PROXIMITY_MARGIN: usize = 5;

pub(super) struct FilteredIssues<'a> {
    pub(super) matched: Vec<&'a Issue>,
    pub(super) skipped_preexisting: usize,
    pub(super) unknown_baseline: Vec<UnknownBaselineEntry>,
}

pub(super) fn filter_report<'a>(
    report: &'a Report,
    scope: &DiffScope,
    baseline: Option<&Report>,
    root: &Path,
) -> FilteredIssues<'a> {
    let mut matched = Vec::new();
    let mut skipped_preexisting = 0;
    let mut unknown = BTreeSet::<UnknownBaselineEntry>::new();

    if let Some(base) = baseline {
        collect_provenance_unknowns(report, base, &mut unknown);
        collect_absent_scope_unknowns(report, base, scope, &mut unknown);
    }

    let mut source_cache = HashMap::<String, Option<String>>::new();

    for issue in &report.issues {
        if !issue_touches_scope(issue, scope) {
            skipped_preexisting += 1;
            continue;
        }
        if baseline.is_some() {
            classify_baseline_issue(
                report,
                issue,
                &mut matched,
                &mut skipped_preexisting,
                &mut unknown,
            );
        } else if issue_matches_diff_semantics(issue, scope, root, &mut source_cache) {
            matched.push(issue);
        } else {
            skipped_preexisting += 1;
        }
    }

    FilteredIssues {
        matched,
        skipped_preexisting,
        unknown_baseline: unknown.into_iter().collect(),
    }
}

fn classify_baseline_issue<'a>(
    report: &Report,
    issue: &'a Issue,
    matched: &mut Vec<&'a Issue>,
    skipped_preexisting: &mut usize,
    unknown: &mut BTreeSet<UnknownBaselineEntry>,
) {
    let entry = report
        .baseline_comparison
        .as_ref()
        .and_then(|comparison| comparison.issues.get(&issue.id));
    match entry {
        Some(item) if matches!(item.state, BaselineState::New | BaselineState::Updated) => {
            matched.push(issue);
        }
        Some(item) if item.state == BaselineState::Unchanged => {
            *skipped_preexisting += 1;
        }
        Some(item) => {
            unknown.insert(unknown_baseline_entry(
                &issue.id,
                item.reason.as_deref().unwrap_or("baseline_state_unknown"),
            ));
        }
        None => {
            unknown.insert(unknown_baseline_entry(
                &issue.id,
                "missing_baseline_comparison",
            ));
        }
    }
}

fn unknown_baseline_entry(issue_id: &str, reason: &str) -> UnknownBaselineEntry {
    UnknownBaselineEntry {
        issue_id: issue_id.to_string(),
        reason: reason.to_string(),
    }
}

fn collect_provenance_unknowns(
    report: &Report,
    baseline: &Report,
    unknown: &mut BTreeSet<UnknownBaselineEntry>,
) {
    if report.provenance.scope_digest != baseline.provenance.scope_digest {
        unknown.insert(UnknownBaselineEntry {
            issue_id: "provenance:scope".into(),
            reason: "scope_changed".into(),
        });
    }
    for (analysis, current) in &report.provenance.analyses {
        let reason = match baseline.provenance.analyses.get(analysis) {
            None => Some("analysis_not_evaluated"),
            Some(prev) if current.config_digest != prev.config_digest => {
                Some("analysis_config_changed")
            }
            Some(prev) if current.policy_digest != prev.policy_digest => {
                Some("analysis_policy_changed")
            }
            Some(_) => None,
        };
        if let Some(reason) = reason {
            unknown.insert(UnknownBaselineEntry {
                issue_id: format!("provenance:{analysis}"),
                reason: reason.into(),
            });
        }
    }
}

fn collect_absent_scope_unknowns(
    report: &Report,
    baseline: &Report,
    scope: &DiffScope,
    unknown: &mut BTreeSet<UnknownBaselineEntry>,
) {
    let Some(comparison) = report.baseline_comparison.as_ref() else {
        return;
    };
    for issue in &baseline.issues {
        if !issue_touches_scope(issue, scope) {
            continue;
        }
        if let Some(entry) = comparison.issues.get(&issue.id)
            && entry.state == BaselineState::Unknown
        {
            unknown.insert(unknown_baseline_entry(
                &issue.id,
                entry.reason.as_deref().unwrap_or("baseline_state_unknown"),
            ));
        }
    }
}

pub(super) fn issue_touches_scope(issue: &Issue, scope: &DiffScope) -> bool {
    let subject_match = match &issue.subject {
        Subject::Repository => !scope.is_empty(),
        Subject::Directory { entity } => scope.has_file_in_dir(&entity.path, false),
        Subject::File { entity } | Subject::Symbol { entity } => scope.contains_path(&entity.path),
        Subject::Group { members } => members
            .iter()
            .any(|member| scope.contains_path(&member.path)),
    };
    if subject_match {
        return true;
    }
    issue
        .evidence
        .iter()
        .any(|evidence| evidence_touches_scope(evidence, scope))
}

fn evidence_touches_scope(evidence: &Evidence, scope: &DiffScope) -> bool {
    evidence
        .locations
        .iter()
        .any(|location| scope.contains_path(&location.path))
}

fn issue_matches_diff_semantics(
    issue: &Issue,
    scope: &DiffScope,
    root: &Path,
    source_cache: &mut HashMap<String, Option<String>>,
) -> bool {
    if is_cross_file_issue(issue) {
        return true;
    }
    match &issue.subject {
        Subject::Repository => scope.files.values().any(|f| f.is_new || !f.has_hunk_data),
        Subject::Directory { entity } => {
            scope.has_new_file_in_dir(&entity.path) || scope.has_unhunked_file_in_dir(&entity.path)
        }
        Subject::File { entity } => {
            let Some(changed) = scope.get(&entity.path) else {
                return false;
            };
            if is_file_growth_issue(issue) {
                changed.is_new || !changed.has_hunk_data || changed.net_lines > 0
            } else {
                evidence_overlaps_hunks(issue, scope, root, source_cache)
            }
        }
        Subject::Symbol { .. } => evidence_overlaps_hunks(issue, scope, root, source_cache),
        Subject::Group { .. } => true,
    }
}

fn is_cross_file_issue(issue: &Issue) -> bool {
    matches!(issue.subject, Subject::Group { .. })
        || issue.evidence.iter().any(|ev| {
            SHARED_REUSE_RULES.contains(&ev.rule.as_str())
                || EXTRA_CROSS_FILE_RULES.contains(&ev.rule.as_str())
        })
}

fn is_file_growth_issue(issue: &Issue) -> bool {
    issue
        .evidence
        .iter()
        .any(|ev| FILE_GROWTH_RULES.contains(&ev.rule.as_str()))
}

fn evidence_overlaps_hunks(
    issue: &Issue,
    scope: &DiffScope,
    root: &Path,
    source_cache: &mut HashMap<String, Option<String>>,
) -> bool {
    let shared_span = issue.evidence.iter().filter_map(measured_loc_span).max();
    let is_symbol_issue = matches!(issue.subject, Subject::Symbol { .. });
    let mut saw_changed_location = false;
    for evidence in &issue.evidence {
        let explicit_span = measured_loc_span(evidence).or(shared_span);
        for location in &evidence.locations {
            let Some(changed) = scope.get(&location.path) else {
                continue;
            };
            saw_changed_location = true;
            let span = explicit_span
                .or_else(|| {
                    let start = location.line?;
                    let needs_source_span = is_symbol_issue
                        || location.symbol.is_some()
                        || SYMBOL_BODY_RULES.contains(&evidence.rule.as_str());
                    needs_source_span
                        .then(|| {
                            infer_source_symbol_span(
                                scope,
                                root,
                                &location.path,
                                start,
                                source_cache,
                            )
                        })
                        .flatten()
                })
                .unwrap_or(1);
            if location_overlaps_changed(location.line, span, changed) {
                return true;
            }
        }
    }
    !saw_changed_location
}

fn infer_source_symbol_span(
    scope: &DiffScope,
    root: &Path,
    rel_path: &str,
    start_line: usize,
    source_cache: &mut HashMap<String, Option<String>>,
) -> Option<usize> {
    let source = source_cache
        .entry(rel_path.to_string())
        .or_insert_with(|| {
            if scope.scan_root.is_some() {
                scope.read_target_file(rel_path)
            } else {
                let base = if root.is_file() {
                    root.parent().unwrap_or(root)
                } else {
                    root
                };
                std::fs::read_to_string(base.join(rel_path)).ok()
            }
        })
        .as_deref()?;
    reforge_engine::api::syntax::symbol_line_span(Path::new(rel_path), source, start_line)
}

fn measured_loc_span(evidence: &Evidence) -> Option<usize> {
    for measurement in &evidence.measurements {
        if matches!(measurement.name.as_str(), "function.loc" | "type.loc")
            && measurement.value.is_finite()
            && measurement.value > 1.0
        {
            return Some(measurement.value.ceil() as usize);
        }
    }
    None
}

fn location_overlaps_changed(
    start_line: Option<usize>,
    span_lines: usize,
    changed: &ChangedFile,
) -> bool {
    let Some(start) = start_line else {
        return true;
    };
    let end = start.saturating_add(span_lines.saturating_sub(1));
    changed.touches_span(start, end, LINE_PROXIMITY_MARGIN)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::git_diff::{ChangedFile, DiffScope, LineRange};
    use reforge_schema::{
        EntityRef, IssueInput, IssueKind, Location, Measurement, ThresholdComparison,
    };
    use std::collections::BTreeMap;

    fn make_scope(entries: Vec<ChangedFile>) -> DiffScope {
        DiffScope {
            source_label: "working-tree".into(),
            files: entries
                .into_iter()
                .map(|file| (file.path.clone(), file))
                .collect::<BTreeMap<_, _>>(),
            ..Default::default()
        }
    }

    fn large_file_issue(path: &str) -> Issue {
        let mut ev = Evidence::new(
            "reforge.codebase.large_file",
            &format!("large:{path}"),
            "file exceeds 600 lines",
        );
        ev.locations.push(Location {
            path: path.into(),
            line: Some(1),
            symbol: None,
        });
        Issue::new(IssueInput {
            kind: IssueKind::Advisory,
            analysis: "codebase".into(),
            family: "responsibility_decomposition".into(),
            subject: Subject::File {
                entity: EntityRef::new("file", path, None),
            },
            title: format!("Large file: {path}"),
            guidance: "Split file".into(),
            evidence: vec![ev],
        })
    }

    #[test]
    fn large_file_ratchet_allows_shrinking_and_flags_growth() {
        let issue = large_file_issue("src/big.py");
        let root = Path::new(".");
        let mut cache = HashMap::new();

        let shrinking = make_scope(vec![ChangedFile {
            path: "src/big.py".into(),
            renamed_from: None,
            is_new: false,
            is_deleted: false,
            net_lines: -12,
            ranges: vec![LineRange { start: 10, end: 10 }],
            added_lines: Vec::new(),
            removed_lines: Vec::new(),
            has_hunk_data: true,
        }]);
        assert!(!issue_matches_diff_semantics(
            &issue,
            &shrinking,
            root,
            &mut cache
        ));

        let growing = make_scope(vec![ChangedFile {
            path: "src/big.py".into(),
            renamed_from: None,
            is_new: false,
            is_deleted: false,
            net_lines: 25,
            ranges: vec![LineRange {
                start: 500,
                end: 525,
            }],
            added_lines: Vec::new(),
            removed_lines: Vec::new(),
            has_hunk_data: true,
        }]);
        assert!(issue_matches_diff_semantics(
            &issue,
            &growing,
            root,
            &mut cache
        ));
    }

    #[test]
    fn symbol_span_overlap_catches_edits_inside_long_function_body() {
        let mut ev = Evidence::new(
            "reforge.codebase.long_function",
            "long:src/app.py:process",
            "function exceeds 80 lines",
        );
        ev.measurements.push(Measurement {
            name: "function.loc".into(),
            value: 100.0,
            threshold: Some(80.0),
            comparison: Some(ThresholdComparison::Gt),
            unit: "lines".into(),
        });
        ev.locations.push(Location {
            path: "src/app.py".into(),
            line: Some(10),
            symbol: Some("process".into()),
        });
        let issue = Issue::new(IssueInput {
            kind: IssueKind::Advisory,
            analysis: "codebase".into(),
            family: "function_readability".into(),
            subject: Subject::Symbol {
                entity: EntityRef::new("symbol", "src/app.py", Some("process".into())),
            },
            title: "Long function".into(),
            guidance: "Split function".into(),
            evidence: vec![ev],
        });
        let root = Path::new(".");
        let mut cache = HashMap::new();

        let edit_inside = make_scope(vec![ChangedFile {
            path: "src/app.py".into(),
            renamed_from: None,
            is_new: false,
            is_deleted: false,
            net_lines: 4,
            ranges: vec![LineRange { start: 85, end: 88 }],
            added_lines: Vec::new(),
            removed_lines: Vec::new(),
            has_hunk_data: true,
        }]);
        assert!(issue_matches_diff_semantics(
            &issue,
            &edit_inside,
            root,
            &mut cache
        ));

        let edit_elsewhere = make_scope(vec![ChangedFile {
            path: "src/app.py".into(),
            renamed_from: None,
            is_new: false,
            is_deleted: false,
            net_lines: 4,
            ranges: vec![LineRange {
                start: 220,
                end: 224,
            }],
            added_lines: Vec::new(),
            removed_lines: Vec::new(),
            has_hunk_data: true,
        }]);
        assert!(!issue_matches_diff_semantics(
            &issue,
            &edit_elsewhere,
            root,
            &mut cache
        ));
    }

    #[test]
    fn non_loc_symbol_findings_infer_source_span_so_body_edits_are_not_dropped() {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "reforge-filter-span-{}-{suffix}",
            std::process::id()
        ));
        std::fs::create_dir_all(root.join("src")).unwrap();
        let mut rs_body = String::from("pub fn process(x: i32) -> i32 {\n");
        for i in 0..30 {
            rs_body.push_str(&format!("    let v{i} = x + {i};\n"));
        }
        rs_body.push_str(
            "    if x > 0 { return 1; }\n    0\n}\n\npub fn other() -> i32 {\n    1\n}\n",
        );
        std::fs::write(root.join("src/lib.rs"), rs_body).unwrap();

        let mut ev = Evidence::new(
            "reforge.codebase.complex_function",
            "complex:src/lib.rs:process",
            "function exceeds complexity",
        );
        ev.measurements.push(Measurement {
            name: "function.complexity".into(),
            value: 18.0,
            threshold: Some(15.0),
            comparison: Some(ThresholdComparison::Gt),
            unit: "branches".into(),
        });
        ev.locations.push(Location {
            path: "src/lib.rs".into(),
            line: Some(1),
            symbol: Some("process".into()),
        });
        let issue = Issue::new(IssueInput {
            kind: IssueKind::Advisory,
            analysis: "codebase".into(),
            family: "function_readability".into(),
            subject: Subject::Symbol {
                entity: EntityRef::new("symbol", "src/lib.rs", Some("process".into())),
            },
            title: "Complex function".into(),
            guidance: "Simplify".into(),
            evidence: vec![ev],
        });
        let mut cache = HashMap::new();

        let deep_edit = make_scope(vec![ChangedFile {
            path: "src/lib.rs".into(),
            renamed_from: None,
            is_new: false,
            is_deleted: false,
            net_lines: 1,
            ranges: vec![LineRange { start: 32, end: 32 }],
            added_lines: Vec::new(),
            removed_lines: Vec::new(),
            has_hunk_data: true,
        }]);
        assert!(issue_matches_diff_semantics(
            &issue,
            &deep_edit,
            &root,
            &mut cache
        ));

        let other_fn_edit = make_scope(vec![ChangedFile {
            path: "src/lib.rs".into(),
            renamed_from: None,
            is_new: false,
            is_deleted: false,
            net_lines: 1,
            ranges: vec![LineRange { start: 42, end: 42 }],
            added_lines: Vec::new(),
            removed_lines: Vec::new(),
            has_hunk_data: true,
        }]);
        assert!(!issue_matches_diff_semantics(
            &issue,
            &other_fn_edit,
            &root,
            &mut cache
        ));

        let _ = std::fs::remove_dir_all(&root);
    }
}
