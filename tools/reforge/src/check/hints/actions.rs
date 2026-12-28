use std::collections::BTreeSet;

use reforge_schema::Issue;

use super::CheckLocation;
use crate::check::git_diff::DiffScope;
use crate::check::rules::FILE_GROWTH_RULES;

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

pub(super) fn rank_reuse_candidates(mut locations: Vec<CheckLocation>) -> Vec<CheckLocation> {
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

pub(super) fn build_action_hint(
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
            "Reuse existing {} instead of duplicating logic in {changed_summary}; do not dodge detection by renaming symbols.",
            candidate.display()
        );
    }
    if rule == "reforge.codebase.dependency_cycle" {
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
        "reforge.codebase.long_function" => format!(
            "Split {changed_summary} along cohesive responsibilities; do not line-golf multiple statements onto one line or extract single-caller pass-through wrappers."
        ),
        "reforge.codebase.complex_function" => format!(
            "Simplify control flow in {changed_summary} using named domain predicates or lookup tables; do not delete validation checks or swallow errors."
        ),
        "reforge.codebase.anti_gaming" => format!(
            "Address the underlying readability or error-handling issue at {changed_summary} directly instead of using bare waivers, empty catches, line-golfing, or fragmented helpers."
        ),
        "reforge.codebase.repeated_literal" => format!(
            "Give repeated domain literals around {changed_summary} one named constant owner; do not obfuscate strings via concatenation or weaken test assertions."
        ),
        _ => return None,
    };
    Some(hint)
}
