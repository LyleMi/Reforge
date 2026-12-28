use std::collections::BTreeMap;

use reforge_schema::{Evidence, Issue, Location, Measurement, Subject, SuppressionSummary};
use serde::Serialize;

use super::git_diff::{DiffScope, normalize_rel_path};
use super::rules::SHARED_REUSE_RULES;

mod actions;
mod render;
use actions::{build_action_hint, rank_reuse_candidates};
pub(super) use render::summarize_report_metadata;
pub(crate) use render::{CheckCoverageSummary, CheckProvenanceSummary, render_human};

const EXTRA_REUSE_HINT_RULES: &[&str] = &[
    "reforge.codebase.repeated_error_pattern",
    "reforge.codebase.repeated_literal",
];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub(super) struct CheckLocation(pub(super) Location);

impl std::ops::Deref for CheckLocation {
    type Target = Location;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for CheckLocation {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl CheckLocation {
    pub(super) fn new(path: String, line: Option<usize>, symbol: Option<String>) -> Self {
        Self(Location { path, line, symbol })
    }

    pub(super) fn display(&self) -> String {
        let base = match self.line {
            Some(line) => format!("{}:{line}", self.path),
            None => self.path.clone(),
        };
        match &self.symbol {
            Some(symbol) if !symbol.is_empty() => format!("{base} ({symbol})"),
            _ => base,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct CheckFinding {
    pub(super) issue_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) evidence_id: Option<String>,
    pub(super) rule: String,
    pub(super) family: String,
    pub(super) title: String,
    pub(super) message: String,
    pub(super) changed_locations: Vec<CheckLocation>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) reuse_candidates: Vec<CheckLocation>,
    pub(super) action_hint: String,
    pub(super) guidance: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) measurements: Vec<Measurement>,
}

pub(super) struct LocalFinding<'a> {
    pub(super) prefix: &'a str,
    pub(super) rule: &'a str,
    pub(super) family: &'a str,
    pub(super) title_prefix: &'a str,
    pub(super) kind: &'a str,
    pub(super) path: &'a str,
    pub(super) line: usize,
    pub(super) message: String,
    pub(super) action: &'a str,
}

impl CheckFinding {
    pub(super) fn local(spec: LocalFinding<'_>) -> Self {
        Self {
            issue_id: format!("{}:{}:{}:{}", spec.prefix, spec.kind, spec.path, spec.line),
            evidence_id: None,
            rule: spec.rule.to_string(),
            family: spec.family.to_string(),
            title: format!("{}: {}", spec.title_prefix, spec.kind),
            message: spec.message,
            changed_locations: vec![CheckLocation::new(
                spec.path.to_string(),
                Some(spec.line),
                Some(spec.kind.to_string()),
            )],
            reuse_candidates: Vec::new(),
            action_hint: spec.action.to_string(),
            guidance: spec.action.to_string(),
            measurements: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub(super) struct UnknownBaselineEntry {
    pub(super) issue_id: String,
    pub(super) reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct CheckOutput {
    pub(super) status: &'static str,
    pub(super) scope: String,
    pub(super) changed_files: Vec<String>,
    pub(super) finding_count: usize,
    pub(super) skipped_preexisting: usize,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) config_changes_allowed: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) unknown_baseline: Vec<UnknownBaselineEntry>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) coverage: BTreeMap<String, CheckCoverageSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) provenance: Option<CheckProvenanceSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) suppression: Option<SuppressionSummary>,
    pub(super) findings: Vec<CheckFinding>,
}

impl CheckOutput {
    pub(crate) fn is_clean(&self) -> bool {
        self.finding_count == 0 && self.unknown_baseline.is_empty()
    }
}

pub(super) fn build_findings(issues: &[&Issue], scope: &DiffScope) -> Vec<CheckFinding> {
    let mut findings = Vec::new();
    for issue in issues {
        if issue.evidence.is_empty() {
            findings.push(build_finding(issue, None, scope));
        } else {
            for evidence in &issue.evidence {
                findings.push(build_finding(issue, Some(evidence), scope));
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
        changed_locations.push(CheckLocation::new(
            normalize_rel_path(&entity.path),
            None,
            None,
        ));
    }

    let reuse_candidates = if SHARED_REUSE_RULES.contains(&rule.as_str())
        || EXTRA_REUSE_HINT_RULES.contains(&rule.as_str())
    {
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

fn collect_locations(issue: &Issue, evidence: Option<&Evidence>) -> Vec<CheckLocation> {
    let mut index = BTreeMap::<(String, Option<usize>), usize>::new();
    let mut out = Vec::new();

    if let Some(ev) = evidence {
        append_evidence_locations(ev, &mut index, &mut out);
    } else {
        for ev in &issue.evidence {
            append_evidence_locations(ev, &mut index, &mut out);
        }
    }

    if out.is_empty() {
        let entities: &[reforge_schema::EntityRef] = match &issue.subject {
            Subject::File { entity } | Subject::Symbol { entity } => std::slice::from_ref(entity),
            Subject::Group { members } => members,
            Subject::Repository | Subject::Directory { .. } => &[],
        };
        for entity in entities {
            push_unique_location(
                &mut index,
                &mut out,
                CheckLocation::new(
                    normalize_rel_path(&entity.path),
                    None,
                    entity.symbol.clone(),
                ),
            );
        }
    }
    out
}

fn append_evidence_locations(
    evidence: &Evidence,
    index: &mut BTreeMap<(String, Option<usize>), usize>,
    out: &mut Vec<CheckLocation>,
) {
    for location in &evidence.locations {
        push_unique_location(index, out, from_schema_location(location));
    }
    if let Some(witness) = &evidence.witness {
        for (path, line, symbol) in std::iter::once((
            &witness.source.path,
            witness.source.line,
            &witness.source.symbol,
        ))
        .chain(
            witness
                .ordered_steps
                .iter()
                .map(|step| (&step.path, step.line, &step.symbol)),
        )
        .chain(std::iter::once((
            &witness.sink.path,
            witness.sink.line,
            &witness.sink.symbol,
        ))) {
            push_unique_location(
                index,
                out,
                CheckLocation::new(normalize_rel_path(path), line, Some(symbol.clone())),
            );
        }
    }
}

fn push_unique_location(
    index: &mut BTreeMap<(String, Option<usize>), usize>,
    out: &mut Vec<CheckLocation>,
    loc: CheckLocation,
) {
    let key = (loc.path.clone(), loc.line);
    if let Some(&existing_idx) = index.get(&key) {
        if out[existing_idx].symbol.is_none() && loc.symbol.is_some() {
            out[existing_idx].symbol = loc.0.symbol;
        }
        return;
    }
    index.insert(key, out.len());
    out.push(loc);
}

fn from_schema_location(location: &Location) -> CheckLocation {
    CheckLocation::new(
        normalize_rel_path(&location.path),
        location.line,
        location.symbol.clone(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::git_diff::ChangedFile;
    use reforge_schema::{EntityRef, Evidence, IssueInput, IssueKind};
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn ranks_shared_module_ahead_of_legacy_copy_in_reuse_hints() {
        let mut ev = Evidence::new(
            "reforge.codebase.shadowed_abstraction",
            "shadow:validate_email",
            "3 related items",
        );
        ev.locations = vec![
            Location {
                path: "forms/legacy_email_validator.py".into(),
                line: Some(1),
                symbol: Some("validate_email".into()),
            },
            Location {
                path: "forms/signup_email_validator.py".into(),
                line: Some(1),
                symbol: Some("validate_email".into()),
            },
            Location {
                path: "shared/email_validator.py".into(),
                line: Some(1),
                symbol: Some("validate_email".into()),
            },
        ];
        let issue = Issue::new(IssueInput {
            kind: IssueKind::Advisory,
            analysis: "codebase".into(),
            family: "implementation_duplication".into(),
            subject: Subject::Group {
                members: vec![
                    EntityRef::new(
                        "symbol",
                        "forms/legacy_email_validator.py",
                        Some("validate_email".into()),
                    ),
                    EntityRef::new(
                        "symbol",
                        "forms/signup_email_validator.py",
                        Some("validate_email".into()),
                    ),
                    EntityRef::new(
                        "symbol",
                        "shared/email_validator.py",
                        Some("validate_email".into()),
                    ),
                ],
            },
            title: "Implementation duplication: 3 related items".into(),
            guidance: "Consolidate shared behavior.".into(),
            evidence: vec![ev],
        });

        let mut files = BTreeMap::new();
        files.insert(
            "forms/signup_email_validator.py".into(),
            ChangedFile {
                path: "forms/signup_email_validator.py".into(),
                is_new: true,
                is_deleted: false,
                net_lines: 10,
                ranges: Vec::new(),
                added_lines: Vec::new(),
                removed_lines: Vec::new(),
                has_hunk_data: true,
            },
        );
        let scope = DiffScope {
            source_label: "working-tree".into(),
            files,
            ..Default::default()
        };

        let findings = build_findings(&[&issue], &scope);
        assert_eq!(findings.len(), 1);
        assert_eq!(
            findings[0].reuse_candidates[0].path,
            "shared/email_validator.py"
        );
        assert!(
            findings[0]
                .action_hint
                .contains("Reuse existing shared/email_validator.py:1 (validate_email)")
        );
    }

    #[test]
    fn emits_all_evidence_items_from_aggregated_issue() {
        let mut long_ev = Evidence::new(
            "reforge.codebase.long_function",
            "long:src/app.py:process",
            "function exceeds 80 lines",
        );
        long_ev.locations.push(Location {
            path: "src/app.py".into(),
            line: Some(10),
            symbol: Some("process".into()),
        });
        let mut complex_ev = Evidence::new(
            "reforge.codebase.complex_function",
            "complex:src/app.py:process",
            "function exceeds 15 branches",
        );
        complex_ev.locations.push(Location {
            path: "src/app.py".into(),
            line: Some(10),
            symbol: Some("process".into()),
        });
        let issue = Issue::new(IssueInput {
            kind: IssueKind::Advisory,
            analysis: "codebase".into(),
            family: "reforge.codebase.function_readability".into(),
            subject: Subject::Symbol {
                entity: EntityRef::new("symbol", "src/app.py", Some("process".into())),
            },
            title: "Function readability".into(),
            guidance: "Split function".into(),
            evidence: vec![long_ev, complex_ev],
        });
        let mut files = BTreeMap::new();
        files.insert(
            "src/app.py".into(),
            ChangedFile {
                path: "src/app.py".into(),
                is_new: true,
                is_deleted: false,
                net_lines: 100,
                ranges: Vec::new(),
                added_lines: Vec::new(),
                removed_lines: Vec::new(),
                has_hunk_data: true,
            },
        );
        let scope = DiffScope {
            source_label: "working-tree".into(),
            files,
            ..Default::default()
        };

        let findings = build_findings(&[&issue], &scope);
        assert_eq!(findings.len(), 2);
        let rules: BTreeSet<&str> = findings.iter().map(|f| f.rule.as_str()).collect();
        assert!(rules.contains("reforge.codebase.long_function"));
        assert!(rules.contains("reforge.codebase.complex_function"));
        assert!(findings.iter().all(|f| f.evidence_id.is_some()));
    }
}
