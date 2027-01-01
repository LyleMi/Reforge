use std::collections::{BTreeMap, BTreeSet};

use reforge_schema::{Evidence, Issue, Location, Subject};

use super::git_diff::{DiffScope, normalize_rel_path};
use super::output::{CheckFinding, MatchedIssue};
use super::rules::{
    ANTI_GAMING_RULE, COMPLEX_FUNCTION_RULE, DEPENDENCY_CYCLE_RULE, FILE_GROWTH_RULES,
    LONG_FUNCTION_RULE, SHARED_REUSE_RULES,
};

const SHARED_PATH_TOKENS: &[&str] = &[
    "shared", "common", "core", "lib", "domain", "service", "services", "adapter", "adapters",
    "boundary", "gateway", "internal", "kernel", "base",
];

const PERIPHERAL_PATH_TOKENS: &[&str] = &[
    "legacy",
    "compat",
    "tmp",
    "temp",
    "deprecated",
    "old",
    "scripts",
    "forms",
    "routes",
    "handlers",
    "views",
    "pages",
];

pub(super) fn build_findings(matched: &[MatchedIssue<'_>], scope: &DiffScope) -> Vec<CheckFinding> {
    let mut findings = Vec::new();
    for entry in matched {
        if entry.issue.evidence.is_empty() {
            findings.push(build_finding(entry.issue, None, scope));
        } else {
            for evidence in &entry.evidence {
                findings.push(build_finding(entry.issue, Some(evidence), scope));
            }
        }
    }
    findings
}

fn build_finding(issue: &Issue, evidence: Option<&Evidence>, scope: &DiffScope) -> CheckFinding {
    let rule = evidence
        .map(|ev| ev.rule.clone())
        .unwrap_or_else(|| issue.family.clone());
    let message = evidence
        .map(|ev| ev.message.clone())
        .unwrap_or_else(|| issue.title.clone());
    let measurements = evidence
        .map(|ev| ev.measurements.clone())
        .unwrap_or_default();
    let evidence_id = evidence.map(|ev| ev.id.clone());

    let all_locations = collect_locations(issue, evidence);
    let mut changed_locations = Vec::new();
    let mut existing_locations = Vec::new();
    for loc in all_locations {
        if scope.contains_path(&loc.path) {
            changed_locations.push(loc);
        } else {
            existing_locations.push(loc);
        }
    }
    if changed_locations.is_empty()
        && let Subject::Directory { entity } = &issue.subject
    {
        changed_locations.push(Location {
            path: normalize_rel_path(&entity.path),
            line: None,
            symbol: None,
        });
    }

    let reuse_candidates = if SHARED_REUSE_RULES.contains(&rule.as_str()) {
        rank_reuse_candidates(existing_locations)
    } else {
        Vec::new()
    };

    let action_hint = build_action_hint(&rule, issue, scope, &changed_locations, &reuse_candidates);

    CheckFinding {
        issue_id: issue.id.clone(),
        evidence_id,
        rule,
        family: issue.family.clone(),
        title: issue.title.clone(),
        message,
        changed_locations,
        reuse_candidates,
        action_hint,
        guidance: issue.guidance.clone(),
        measurements,
    }
}

type LocationKey = (String, Option<usize>, Option<String>);

fn collect_locations(issue: &Issue, evidence: Option<&Evidence>) -> Vec<Location> {
    let mut index = BTreeMap::<LocationKey, usize>::new();
    let mut out = Vec::new();

    if let Some(ev) = evidence {
        append_evidence_locations(ev, &mut index, &mut out);
    }

    if out.is_empty() && !matches!(issue.subject, Subject::Directory { .. }) {
        for entity in issue.subject.entities() {
            push_unique_location(
                &mut index,
                &mut out,
                Location {
                    path: normalize_rel_path(&entity.path),
                    line: None,
                    symbol: entity.symbol.clone(),
                },
            );
        }
    }
    out
}

fn append_evidence_locations(
    evidence: &Evidence,
    index: &mut BTreeMap<LocationKey, usize>,
    out: &mut Vec<Location>,
) {
    for location in &evidence.locations {
        push_unique_location(index, out, normalized_location(location));
    }
}

fn push_unique_location(
    index: &mut BTreeMap<LocationKey, usize>,
    out: &mut Vec<Location>,
    loc: Location,
) {
    if loc.symbol.is_none() {
        if out
            .iter()
            .any(|existing| existing.path == loc.path && existing.line == loc.line)
        {
            return;
        }
        let key = (loc.path.clone(), loc.line, None);
        index.insert(key, out.len());
        out.push(loc);
        return;
    }
    let key = (loc.path.clone(), loc.line, loc.symbol.clone());
    if index.contains_key(&key) {
        return;
    }
    if let Some(none_idx) = index.remove(&(loc.path.clone(), loc.line, None)) {
        out[none_idx].symbol = loc.symbol;
        index.insert(key, none_idx);
        return;
    }
    index.insert(key, out.len());
    out.push(loc);
}

fn normalized_location(location: &Location) -> Location {
    Location {
        path: normalize_rel_path(&location.path),
        line: location.line,
        symbol: location.symbol.clone(),
    }
}

fn rank_reuse_candidates(mut locations: Vec<Location>) -> Vec<Location> {
    locations.sort_by(|left, right| {
        canonical_path_priority(&left.path)
            .cmp(&canonical_path_priority(&right.path))
            .then_with(|| left.path.cmp(&right.path))
            .then_with(|| left.line.cmp(&right.line))
    });
    locations
}

fn canonical_path_priority(path: &str) -> u8 {
    let lower = path.to_ascii_lowercase();
    let segments = lower
        .split(['/', '\\', '.', '-', '_'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    if segments
        .iter()
        .any(|part| PERIPHERAL_PATH_TOKENS.contains(part))
    {
        return 2;
    }
    if segments
        .iter()
        .any(|part| SHARED_PATH_TOKENS.contains(part))
    {
        return 0;
    }
    1
}

fn build_action_hint(
    rule: &str,
    issue: &Issue,
    scope: &DiffScope,
    changed_locations: &[Location],
    reuse_candidates: &[Location],
) -> String {
    let changed_summary = changed_locations
        .first()
        .map(|loc| loc.display())
        .unwrap_or_else(|| issue.subject.display_name());

    if let Some(candidate) = reuse_candidates.first() {
        return format!(
            "Reuse existing {} instead of duplicating logic in {changed_summary}; do not dodge detection by renaming symbols.",
            candidate.display()
        );
    }
    if rule == DEPENDENCY_CYCLE_RULE {
        return cycle_hint(changed_locations);
    }
    if let Some(hint) = file_growth_hint(rule, scope, changed_locations) {
        return hint;
    }
    if let Some(hint) = anti_pattern_hint(rule, &changed_summary) {
        return hint;
    }
    issue.guidance.clone()
}

fn cycle_hint(changed_locations: &[Location]) -> String {
    let changed_paths = changed_locations
        .iter()
        .map(|loc| loc.path.as_str())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "Break dependency cycle involving {changed_paths}; move the shared dependency down one layer."
    )
}

fn file_growth_hint(
    rule: &str,
    scope: &DiffScope,
    changed_locations: &[Location],
) -> Option<String> {
    if !FILE_GROWTH_RULES.contains(&rule) {
        return None;
    }
    let loc = changed_locations.first()?;
    let changed = scope.get(&loc.path)?;
    if changed.is_new {
        return Some(format!(
            "New file {} already exceeds threshold; split cohesive modules before committing instead of compressing formatting or moving code into test/generic buckets.",
            loc.path
        ));
    }
    if changed.net_lines > 0 {
        return Some(format!(
            "{} grew by +{} lines while over threshold; extract a cohesive module or shrink it instead of appending or line-golfing.",
            loc.path, changed.net_lines
        ));
    }
    None
}

fn anti_pattern_hint(rule: &str, changed_summary: &str) -> Option<String> {
    let hint = match rule {
        r if r == LONG_FUNCTION_RULE => format!(
            "Split {changed_summary} along cohesive responsibilities; do not line-golf multiple statements onto one line or extract single-caller pass-through wrappers."
        ),
        r if r == COMPLEX_FUNCTION_RULE => format!(
            "Simplify control flow in {changed_summary} using named domain predicates or lookup tables; do not delete validation checks or swallow errors."
        ),
        r if r == ANTI_GAMING_RULE => format!(
            "Address the underlying readability or error-handling issue at {changed_summary} directly instead of using bare waivers, empty catches, line-golfing, or fragmented helpers."
        ),
        _ => return None,
    };
    Some(hint)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::git_diff::ChangedFile;
    use crate::check::output::CheckOutput;
    use crate::check::render::render_human;
    use reforge_schema::{EntityRef, Evidence, IssueInput, IssueKind};
    use std::collections::{BTreeMap, BTreeSet};

    fn loc(path: &str, line: Option<usize>, sym: Option<&str>) -> Location {
        Location {
            path: path.into(),
            line,
            symbol: sym.map(Into::into),
        }
    }

    #[test]
    fn ranks_shared_reuse_candidates_and_emits_all_evidence_items() {
        let mut dup_ev = Evidence::new("reforge.codebase.duplicate_file", "dup:v", "3 items");
        dup_ev.locations = vec![
            loc("forms/legacy_email.py", Some(1), Some("v")),
            loc("forms/signup_email.py", Some(1), Some("v")),
            loc("shared/email.py", Some(1), Some("v")),
        ];
        let dup_issue = Issue::new(IssueInput {
            kind: IssueKind::Advisory,
            analysis: "codebase".into(),
            family: "implementation_duplication".into(),
            subject: Subject::Group {
                members: vec![EntityRef::new(
                    "symbol",
                    "forms/signup_email.py",
                    Some("v".into()),
                )],
            },
            title: "Duplication".into(),
            guidance: "Consolidate.".into(),
            evidence: vec![dup_ev],
        });
        let scope = DiffScope::for_test_files(BTreeMap::from([
            (
                "forms/signup_email.py".into(),
                ChangedFile::empty("forms/signup_email.py".into(), true),
            ),
            (
                "src/app.py".into(),
                ChangedFile::empty("src/app.py".into(), true),
            ),
        ]));
        let dup_findings = build_findings(
            &[MatchedIssue {
                issue: &dup_issue,
                evidence: dup_issue.evidence.iter().collect(),
            }],
            &scope,
        );
        assert_eq!(dup_findings[0].reuse_candidates[0].path, "shared/email.py");
        assert!(
            dup_findings[0]
                .action_hint
                .contains("Reuse existing shared/email.py:1 (v)")
        );

        let mut ev1 = Evidence::new("reforge.codebase.long_function", "l", "long");
        ev1.locations.push(loc("src/app.py", Some(10), Some("p")));
        let mut ev2 = Evidence::new("reforge.codebase.complex_function", "c", "complex");
        ev2.locations.push(loc("src/app.py", Some(10), Some("p")));
        let multi = Issue::new(IssueInput {
            kind: IssueKind::Advisory,
            analysis: "codebase".into(),
            family: "reforge.codebase.function_readability".into(),
            subject: Subject::Symbol {
                entity: EntityRef::new("symbol", "src/app.py", Some("p".into())),
            },
            title: "Readability".into(),
            guidance: "Split".into(),
            evidence: vec![ev1, ev2],
        });
        let multi_findings = build_findings(
            &[MatchedIssue {
                issue: &multi,
                evidence: multi.evidence.iter().collect(),
            }],
            &scope,
        );
        let rules: BTreeSet<&str> = multi_findings.iter().map(|f| f.rule.as_str()).collect();
        assert_eq!(
            rules,
            BTreeSet::from([
                "reforge.codebase.long_function",
                "reforge.codebase.complex_function"
            ])
        );
    }

    #[test]
    fn render_human_shows_detail_and_push_unique_location_preserves_distinct_symbols() {
        use super::super::output::{LocalFinding, LocalTarget};
        let finding = CheckFinding::local(LocalFinding {
            prefix: "guard",
            rule: "reforge.anti_gaming.config_tampering",
            family: "reforge.check.anti_gaming",
            title_prefix: "Anti-gaming guard",
            kind: "threshold_relaxed",
            target: LocalTarget::File {
                path: "reforge.toml",
                line: 5,
            },
            message: "Config diff relaxes threshold".into(),
            action: "Revert.",
        });
        let output = CheckOutput::new(
            "working-tree".into(),
            vec!["reforge.toml".into()],
            vec![finding],
            Vec::new(),
            false,
        );
        assert!(render_human(&output).contains("Detail:  Config diff relaxes threshold"));

        let (mut index, mut out) = (BTreeMap::new(), Vec::new());
        for item in [
            loc("src/lib.rs", None, Some("alpha")),
            loc("src/lib.rs", None, Some("beta")),
            loc("src/lib.rs", Some(10), None),
            loc("src/lib.rs", Some(10), Some("first")),
            loc("src/lib.rs", Some(10), Some("second")),
            loc("src/lib.rs", Some(10), Some("first")),
        ] {
            push_unique_location(&mut index, &mut out, item);
        }
        assert_eq!(
            out.iter().map(|l| l.symbol.as_deref()).collect::<Vec<_>>(),
            vec![Some("alpha"), Some("beta"), Some("first"), Some("second")]
        );
    }
}
