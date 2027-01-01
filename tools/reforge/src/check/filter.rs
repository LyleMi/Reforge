use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use anyhow::Result;
use reforge_engine::api::syntax::ParsedSource;
use reforge_schema::{BaselineState, Evidence, Issue, Report, Subject};

use crate::dir_of_path;

use super::git_diff::{DiffScope, read_text_file};
use super::hints::{MatchedIssue, UnknownBaselineEntry};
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
) -> Result<FilteredIssues<'a>> {
    let mut matched = Vec::new();
    let mut skipped_preexisting = 0;
    let mut unknown = BTreeSet::<UnknownBaselineEntry>::new();

    let baseline_issues: HashMap<&str, &Issue> = baseline
        .map(|base| {
            for (issue_id, reason) in report.baseline_comparability_unknowns(base) {
                unknown.insert(UnknownBaselineEntry { issue_id, reason });
            }
            if let Some(cmp) = report.baseline_comparison.as_ref() {
                for issue in base.issues.iter().filter(|i| issue_touches_scope(i, scope)) {
                    if let Some(e) = cmp
                        .issues
                        .get(&issue.id)
                        .filter(|e| e.state == BaselineState::Unknown)
                    {
                        unknown.insert(UnknownBaselineEntry {
                            issue_id: issue.id.clone(),
                            reason: e
                                .reason
                                .clone()
                                .unwrap_or_else(|| "baseline_state_unknown".into()),
                        });
                    }
                }
            }
            base.issues.iter().map(|i| (i.id.as_str(), i)).collect()
        })
        .unwrap_or_default();

    let mut source_cache = HashMap::<String, Option<ParsedSource>>::new();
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
        } else if let Some(entry) =
            match_issue_diff_semantics(issue, scope, root, &mut source_cache)?
        {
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
    let entry = report
        .baseline_comparison
        .as_ref()
        .and_then(|c| c.issues.get(&issue.id));
    match entry {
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
        other => {
            let reason = other
                .map(|i| i.reason.as_deref().unwrap_or("baseline_state_unknown"))
                .unwrap_or("missing_baseline_comparison");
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

fn match_issue_diff_semantics<'a>(
    issue: &'a Issue,
    scope: &DiffScope,
    root: &Path,
    source_cache: &mut HashMap<String, Option<ParsedSource>>,
) -> Result<Option<MatchedIssue<'a>>> {
    if issue.evidence.is_empty() {
        let matches = match &issue.subject {
            Subject::Group { .. } => true,
            Subject::Repository => scope.files.values().any(|f| f.is_new || !f.has_hunk_data),
            Subject::Directory { entity } => {
                scope.has_file_in_dir(&entity.path, |f| f.is_new || !f.has_hunk_data)
            }
            Subject::File { entity } | Subject::Symbol { entity } => {
                scope.contains_path(&entity.path)
            }
        };
        return Ok(matches.then_some(MatchedIssue {
            issue,
            evidence: Vec::new(),
        }));
    }

    let mut evidence = Vec::new();
    for ev in &issue.evidence {
        if evidence_matches_diff_semantics(issue, ev, scope, root, source_cache)? {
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
    source_cache: &mut HashMap<String, Option<ParsedSource>>,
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
    match &issue.subject {
        Subject::Repository => Ok(scope.files.values().any(|f| f.is_new || !f.has_hunk_data)),
        Subject::Directory { entity } => {
            Ok(scope.has_file_in_dir(&entity.path, |f| f.is_new || !f.has_hunk_data))
        }
        Subject::File { entity } if FILE_GROWTH_RULES.contains(&evidence.rule.as_str()) => {
            let changed = scope
                .get(&entity.path)
                .or_else(|| evidence.locations.iter().find_map(|l| scope.get(&l.path)));
            Ok(changed.is_some_and(|c| c.is_new || !c.has_hunk_data || c.net_lines > 0))
        }
        Subject::File { .. } | Subject::Symbol { .. } => {
            single_evidence_overlaps_hunks(issue, evidence, scope, root, source_cache)
        }
        Subject::Group { .. } => Ok(true),
    }
}

fn single_evidence_overlaps_hunks(
    issue: &Issue,
    evidence: &Evidence,
    scope: &DiffScope,
    root: &Path,
    source_cache: &mut HashMap<String, Option<ParsedSource>>,
) -> Result<bool> {
    if evidence.locations.is_empty() {
        return Ok(subject_touches_scope(&issue.subject, scope));
    }
    let is_symbol_issue = matches!(issue.subject, Subject::Symbol { .. });
    let explicit_span = evidence
        .measurements
        .iter()
        .find(|m| {
            matches!(m.name.as_str(), "function.loc" | "type.loc")
                && m.value.is_finite()
                && m.value > 1.0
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
                    infer_source_symbol_span(scope, root, &location.path, start, source_cache)?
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
    source_cache: &mut HashMap<String, Option<ParsedSource>>,
) -> Result<Option<usize>> {
    if !source_cache.contains_key(rel_path) {
        let source = if scope.scan_root.is_some() {
            scope.read_target_file(rel_path)?
        } else {
            read_text_file(&dir_of_path(root).join(rel_path))?
        };
        let parsed = source.and_then(|src| ParsedSource::parse(Path::new(rel_path), &src));
        source_cache.insert(rel_path.to_string(), parsed);
    }
    Ok(source_cache
        .get(rel_path)
        .and_then(Option::as_ref)
        .and_then(|parsed| parsed.symbol_line_span(start_line)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::git_diff::{ChangedFile, DiffScope, DiffSource, LineRange, TestGitRepo};
    use crate::tests::test_report;
    use reforge_schema::{
        CoverageLimitation, CoverageStatus, EntityRef, IssueInput, IssueKind, Location,
        Measurement, ThresholdComparison,
    };
    use std::collections::BTreeMap;

    fn changed_file(path: &str, net_lines: isize, ranges: &[(usize, usize)]) -> ChangedFile {
        ChangedFile {
            path: path.into(),
            renamed_from: None,
            renamed_from_outside_scan: None,
            is_new: false,
            is_deleted: false,
            net_lines,
            ranges: ranges
                .iter()
                .map(|&(start, end)| LineRange { start, end })
                .collect(),
            added_lines: Vec::new(),
            removed_lines: Vec::new(),
            has_hunk_data: true,
        }
    }

    fn make_scope(entries: Vec<ChangedFile>) -> DiffScope {
        DiffScope {
            source_label: "working-tree".into(),
            files: entries
                .into_iter()
                .map(|f| (f.path.clone(), f))
                .collect::<BTreeMap<_, _>>(),
            ..Default::default()
        }
    }

    fn ev_at(
        rule: &str,
        id: &str,
        msg: &str,
        path: &str,
        line: usize,
        sym: Option<&str>,
    ) -> Evidence {
        let mut ev = Evidence::new(rule, id, msg);
        ev.locations.push(Location {
            path: path.into(),
            line: Some(line),
            symbol: sym.map(Into::into),
        });
        ev
    }

    fn make_issue(subject: Subject, family: &str, evidence: Vec<Evidence>) -> Issue {
        Issue::new(IssueInput {
            kind: IssueKind::Advisory,
            analysis: "codebase".into(),
            family: family.into(),
            subject,
            title: "Issue".into(),
            guidance: "Fix".into(),
            evidence,
        })
    }

    #[test]
    fn large_file_ratchet_and_per_evidence_filtering_without_span_inflation() {
        let mut old_type = ev_at(
            "reforge.codebase.large_type",
            "t",
            "old type",
            "src/app.py",
            10,
            Some("Old"),
        );
        old_type.measurements.push(Measurement {
            name: "type.loc".into(),
            value: 400.0,
            threshold: Some(300.0),
            comparison: Some(ThresholdComparison::Gt),
            unit: "lines".into(),
        });
        let issue = make_issue(
            Subject::File {
                entity: EntityRef::new("file", "src/app.py", None),
            },
            "reforge.codebase.responsibility_decomposition",
            vec![
                ev_at(
                    "reforge.codebase.large_file",
                    "lg",
                    "large",
                    "src/app.py",
                    1,
                    None,
                ),
                old_type,
                ev_at(
                    "reforge.codebase.anti_gaming",
                    "ag50",
                    "waiver 50",
                    "src/app.py",
                    50,
                    None,
                ),
                ev_at(
                    "reforge.codebase.anti_gaming",
                    "ag500",
                    "waiver 500",
                    "src/app.py",
                    500,
                    None,
                ),
            ],
        );

        let report = test_report(vec![issue.clone()]);
        let shrinking = make_scope(vec![changed_file("src/app.py", -5, &[(500, 502)])]);
        let filtered = filter_report(&report, &shrinking, None, Path::new(".")).unwrap();
        let emitted: Vec<&str> = filtered.matched[0]
            .evidence
            .iter()
            .map(|e| e.message.as_str())
            .collect();
        assert_eq!(emitted, vec!["waiver 500"]);

        let growing = make_scope(vec![changed_file("src/app.py", 25, &[(500, 525)])]);
        let grown = filter_report(&report, &growing, None, Path::new(".")).unwrap();
        assert!(
            grown.matched[0]
                .evidence
                .iter()
                .any(|e| e.rule == "reforge.codebase.large_file")
        );
    }

    #[test]
    fn symbol_span_inference_catches_body_edits_and_propagates_read_errors() {
        let root = TestGitRepo::temp_dir("filter-span");
        std::fs::create_dir_all(root.join("src")).unwrap();
        let mut rs = String::from("pub fn process(x: i32) -> i32 {\n");
        for i in 0..30 {
            rs.push_str(&format!("    let v{i} = x + {i};\n"));
        }
        rs.push_str("    if x > 0 { return 1; }\n    0\n}\npub fn other() -> i32 { 1 }\n");
        std::fs::write(root.join("src/lib.rs"), rs).unwrap();

        let issue = make_issue(
            Subject::Symbol {
                entity: EntityRef::new("symbol", "src/lib.rs", Some("process".into())),
            },
            "function_readability",
            vec![ev_at(
                "reforge.codebase.complex_function",
                "c",
                "complex",
                "src/lib.rs",
                1,
                Some("process"),
            )],
        );
        let mut cache = HashMap::new();
        assert!(
            match_issue_diff_semantics(
                &issue,
                &make_scope(vec![changed_file("src/lib.rs", 1, &[(32, 32)])]),
                &root,
                &mut cache
            )
            .unwrap()
            .is_some()
        );
        assert!(
            match_issue_diff_semantics(
                &issue,
                &make_scope(vec![changed_file("src/lib.rs", 1, &[(42, 42)])]),
                &root,
                &mut cache
            )
            .unwrap()
            .is_none()
        );

        let report = test_report(vec![issue]);
        let bad_scope = DiffScope {
            source_label: "staged".into(),
            diff_source: DiffSource::Staged {
                git_root: root.clone(),
                has_head: true,
            },
            scan_root: Some(root.clone()),
            files: BTreeMap::from([(
                "src/lib.rs".into(),
                changed_file("src/lib.rs", 1, &[(10, 10)]),
            )]),
            ..Default::default()
        };
        assert!(filter_report(&report, &bad_scope, None, &root).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn baseline_updated_evidence_and_comparability_unknowns() {
        let old_ev = ev_at(
            "reforge.codebase.anti_gaming",
            "old",
            "preexisting",
            "src/app.py",
            10,
            None,
        );
        let new_ev = ev_at(
            "reforge.codebase.anti_gaming",
            "new",
            "added",
            "src/app.py",
            40,
            None,
        );
        let subj = Subject::File {
            entity: EntityRef::new("file", "src/app.py", None),
        };
        let baseline = test_report(vec![make_issue(
            subj.clone(),
            "reforge.codebase.anti_gaming",
            vec![old_ev.clone()],
        )]);
        let mut current = test_report(vec![make_issue(
            subj,
            "reforge.codebase.anti_gaming",
            vec![old_ev, new_ev],
        )]);
        current.baseline_comparison = Some(current.compare_to(&baseline).unwrap());

        let scope = make_scope(vec![changed_file("src/app.py", 1, &[(40, 40)])]);
        let filtered = filter_report(&current, &scope, Some(&baseline), Path::new(".")).unwrap();
        assert_eq!(
            filtered.matched[0]
                .evidence
                .iter()
                .map(|e| e.message.as_str())
                .collect::<Vec<_>>(),
            vec!["added"]
        );

        let mut degraded = baseline.clone();
        let cov = degraded.coverage.get_mut("codebase").unwrap();
        cov.status = CoverageStatus::Partial;
        cov.limitations.push(CoverageLimitation {
            code: "parse_failure".into(),
            count: 1,
            message: "err".into(),
        });
        let deg_out = filter_report(
            &degraded,
            &DiffScope::default(),
            Some(&baseline),
            Path::new("."),
        )
        .unwrap();
        assert_eq!(
            deg_out.unknown_baseline,
            vec![UnknownBaselineEntry {
                issue_id: "coverage:codebase".into(),
                reason: "coverage_changed".into()
            }]
        );
    }
}
