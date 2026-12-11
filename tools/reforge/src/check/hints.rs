use std::collections::{BTreeMap, BTreeSet};

use reforge_schema::{Issue, Location, Measurement, Subject};
use serde::Serialize;

use super::SHARED_REUSE_RULES;
use super::git_diff::{DiffScope, normalize_rel_path};

const EXTRA_REUSE_HINT_RULES: &[&str] = &[
    "reforge.codebase.repeated_error_pattern",
    "reforge.codebase.repeated_literal",
];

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

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub(super) struct CheckLocation {
    pub(super) path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) symbol: Option<String>,
}

impl CheckLocation {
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

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub(super) struct UnknownBaselineEntry {
    pub(super) issue_id: String,
    pub(super) reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct CheckOutput {
    pub(super) status: &'static str,
    pub(super) scope: String,
    pub(super) changed_files: Vec<String>,
    pub(super) finding_count: usize,
    pub(super) skipped_preexisting: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) unknown_baseline: Vec<UnknownBaselineEntry>,
    pub(super) findings: Vec<CheckFinding>,
}

pub(super) fn build_findings(issues: &[&Issue], scope: &DiffScope) -> Vec<CheckFinding> {
    issues
        .iter()
        .map(|issue| build_finding(issue, scope))
        .collect()
}

fn build_finding(issue: &Issue, scope: &DiffScope) -> CheckFinding {
    let primary = issue.evidence.first();
    let rule = primary
        .map(|ev| ev.rule.clone())
        .unwrap_or_else(|| issue.family.clone());
    let message = primary
        .map(|ev| ev.message.clone())
        .unwrap_or_else(|| issue.title.clone());
    let measurements = primary
        .map(|ev| ev.measurements.clone())
        .unwrap_or_default();

    let all_locations = collect_locations(issue);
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
        changed_locations.push(CheckLocation {
            path: normalize_rel_path(&entity.path),
            line: None,
            symbol: None,
        });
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

fn collect_locations(issue: &Issue) -> Vec<CheckLocation> {
    let mut index = BTreeMap::<(String, Option<usize>), usize>::new();
    let mut out = Vec::new();

    for evidence in &issue.evidence {
        for location in &evidence.locations {
            push_unique_location(&mut index, &mut out, from_schema_location(location));
        }
        if let Some(witness) = &evidence.witness {
            push_unique_location(
                &mut index,
                &mut out,
                CheckLocation {
                    path: normalize_rel_path(&witness.source.path),
                    line: witness.source.line,
                    symbol: Some(witness.source.symbol.clone()),
                },
            );
            for step in &witness.ordered_steps {
                push_unique_location(
                    &mut index,
                    &mut out,
                    CheckLocation {
                        path: normalize_rel_path(&step.path),
                        line: step.line,
                        symbol: Some(step.symbol.clone()),
                    },
                );
            }
            push_unique_location(
                &mut index,
                &mut out,
                CheckLocation {
                    path: normalize_rel_path(&witness.sink.path),
                    line: witness.sink.line,
                    symbol: Some(witness.sink.symbol.clone()),
                },
            );
        }
    }

    if out.is_empty() {
        match &issue.subject {
            Subject::File { entity } | Subject::Symbol { entity } => {
                push_unique_location(
                    &mut index,
                    &mut out,
                    CheckLocation {
                        path: normalize_rel_path(&entity.path),
                        line: None,
                        symbol: entity.symbol.clone(),
                    },
                );
            }
            Subject::Group { members } => {
                for member in members {
                    push_unique_location(
                        &mut index,
                        &mut out,
                        CheckLocation {
                            path: normalize_rel_path(&member.path),
                            line: None,
                            symbol: member.symbol.clone(),
                        },
                    );
                }
            }
            Subject::Repository | Subject::Directory { .. } => {}
        }
    }
    out
}

fn push_unique_location(
    index: &mut BTreeMap<(String, Option<usize>), usize>,
    out: &mut Vec<CheckLocation>,
    loc: CheckLocation,
) {
    let key = (loc.path.clone(), loc.line);
    if let Some(&existing_idx) = index.get(&key) {
        if out[existing_idx].symbol.is_none() && loc.symbol.is_some() {
            out[existing_idx].symbol = loc.symbol;
        }
        return;
    }
    index.insert(key, out.len());
    out.push(loc);
}

fn from_schema_location(location: &Location) -> CheckLocation {
    CheckLocation {
        path: normalize_rel_path(&location.path),
        line: location.line,
        symbol: location.symbol.clone(),
    }
}

fn rank_reuse_candidates(mut locations: Vec<CheckLocation>) -> Vec<CheckLocation> {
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
    changed_locations: &[CheckLocation],
    reuse_candidates: &[CheckLocation],
) -> String {
    let changed_summary = changed_locations
        .first()
        .map(CheckLocation::display)
        .unwrap_or_else(|| issue.subject.display_name());

    if let Some(hint) = bypass_hint(rule, &changed_summary, reuse_candidates) {
        return hint;
    }
    if rule == "reforge.codebase.split_resource_ownership"
        && let Some(owner) = reuse_candidates.first()
    {
        return format!(
            "Route resource access in {changed_summary} through primary owner {} instead of reading/writing directly.",
            owner.display()
        );
    }
    if rule == "reforge.codebase.vocabulary_drift"
        && let Some(ssot) = reuse_candidates.first()
    {
        return format!(
            "Import shared vocabulary from {} instead of re-declaring overlapping tokens in {changed_summary}.",
            ssot.display()
        );
    }
    if let Some(candidate) = reuse_candidates.first() {
        return format!(
            "Reuse existing {} instead of duplicating logic in {changed_summary}.",
            candidate.display()
        );
    }
    if rule == "reforge.codebase.dependency_cycle" {
        return cycle_hint(changed_locations);
    }
    if let Some(hint) = file_growth_hint(rule, scope, changed_locations) {
        return hint;
    }
    issue.guidance.clone()
}

fn bypass_hint(
    rule: &str,
    changed_summary: &str,
    reuse_candidates: &[CheckLocation],
) -> Option<String> {
    if !matches!(
        rule,
        "reforge.codebase.adapter_boundary_bypass" | "reforge.dataflow.adapter_flow_bypass"
    ) {
        return None;
    }
    Some(match reuse_candidates.first() {
        Some(boundary) => format!(
            "Route access in {changed_summary} through existing boundary {} instead of bypassing it.",
            boundary.display()
        ),
        None => format!(
            "Route direct access in {changed_summary} through the repository boundary/adapter."
        ),
    })
}

fn cycle_hint(changed_locations: &[CheckLocation]) -> String {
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
    changed_locations: &[CheckLocation],
) -> Option<String> {
    if !matches!(
        rule,
        "reforge.codebase.large_file"
            | "reforge.codebase.large_public_surface"
            | "reforge.codebase.import_heavy_file"
            | "reforge.codebase.function_proliferation"
            | "reforge.codebase.low_module_cohesion"
    ) {
        return None;
    }
    let loc = changed_locations.first()?;
    let changed = scope.get(&loc.path)?;
    if changed.is_new {
        return Some(format!(
            "New file {} already exceeds threshold; split responsibilities before committing.",
            loc.path
        ));
    }
    if changed.net_lines > 0 {
        return Some(format!(
            "{} grew by +{} lines while over threshold; extract a cohesive module or shrink it instead of appending.",
            loc.path, changed.net_lines
        ));
    }
    None
}

pub(super) fn render_human(output: &CheckOutput) -> String {
    let mut lines = Vec::new();
    if output.findings.is_empty() && output.unknown_baseline.is_empty() {
        lines.push(format!(
            "reforge check: PASS ({} changed file(s), 0 findings, {} preexisting skipped)",
            output.changed_files.len(),
            output.skipped_preexisting
        ));
        return lines.join("\n");
    }

    lines.push(format!(
        "reforge check: FAIL ({} finding(s) across {} changed file(s); {} preexisting skipped{})",
        output.finding_count,
        output.changed_files.len(),
        output.skipped_preexisting,
        if output.unknown_baseline.is_empty() {
            String::new()
        } else {
            format!(
                "; {} unknown baseline state(s)",
                output.unknown_baseline.len()
            )
        }
    ));
    if !output.unknown_baseline.is_empty() {
        lines.push(String::new());
        lines.push("Baseline comparison unknown (fail-closed):".to_string());
        for entry in &output.unknown_baseline {
            lines.push(format!("  - {} ({})", entry.issue_id, entry.reason));
        }
    }
    for (index, finding) in output.findings.iter().enumerate() {
        lines.push(String::new());
        lines.push(format!(
            "{}. [{}] {}",
            index + 1,
            finding.rule,
            finding.title
        ));
        if !finding.changed_locations.is_empty() {
            let locs = finding
                .changed_locations
                .iter()
                .take(4)
                .map(CheckLocation::display)
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!("   Changed: {locs}"));
        }
        if !finding.reuse_candidates.is_empty() {
            let reuse = finding
                .reuse_candidates
                .iter()
                .take(3)
                .map(CheckLocation::display)
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!("   Reuse:   {reuse}"));
        }
        lines.push(format!("   Action:  {}", finding.action_hint));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::git_diff::ChangedFile;
    use reforge_schema::{EntityRef, Evidence, IssueInput, IssueKind};
    use std::collections::BTreeMap;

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
                net_lines: 10,
                ranges: Vec::new(),
                added_lines: Vec::new(),
                has_hunk_data: true,
            },
        );
        let scope = DiffScope {
            source_label: "working-tree".into(),
            files,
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
}
