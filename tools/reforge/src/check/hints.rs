use std::collections::{BTreeMap, BTreeSet};

use reforge_schema::{
    AnalysisCoverage, AnalysisProvenance, CoverageLimitation, CoverageStatus, Evidence, Issue,
    Location, Measurement, Report, Subject, SuppressionSummary,
};
use serde::{Deserialize, Serialize};

use super::git_diff::{DiffScope, normalize_rel_path};
use super::rules::{
    ANTI_GAMING_RULE, COMPLEX_FUNCTION_RULE, DEPENDENCY_CYCLE_RULE, FILE_GROWTH_RULES,
    LONG_FUNCTION_RULE, SHARED_REUSE_RULES,
};

mod render;

pub(crate) use render::render_human;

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

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct CheckLocation(pub(crate) Location);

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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CheckFinding {
    #[serde(default)]
    pub(crate) issue_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) evidence_id: Option<String>,
    pub(crate) rule: String,
    #[serde(default)]
    pub(crate) family: String,
    #[serde(default)]
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) message: String,
    #[serde(default)]
    pub(crate) changed_locations: Vec<CheckLocation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) reuse_candidates: Vec<CheckLocation>,
    #[serde(default)]
    pub(crate) action_hint: String,
    #[serde(default)]
    pub(crate) guidance: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) measurements: Vec<Measurement>,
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

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct UnknownBaselineEntry {
    pub(crate) issue_id: String,
    pub(crate) reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CheckCoverageSummary {
    pub(crate) status: CoverageStatus,
    #[serde(default)]
    pub(crate) scanned_files: usize,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) languages: BTreeMap<String, CoverageStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) limitations: Vec<CoverageLimitation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CheckProvenanceSummary {
    pub(in crate::check) identity_scheme: String,
    pub(in crate::check) scope_digest: String,
    pub(in crate::check) analyses: BTreeMap<String, AnalysisProvenance>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CheckOutput {
    pub(crate) status: String,
    pub(crate) scope: String,
    #[serde(default)]
    pub(crate) changed_files: Vec<String>,
    pub(crate) finding_count: usize,
    #[serde(default)]
    pub(crate) skipped_preexisting: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) config_changes_allowed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) unknown_baseline: Vec<UnknownBaselineEntry>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) coverage: BTreeMap<String, CheckCoverageSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) provenance: Option<CheckProvenanceSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) suppression: Option<SuppressionSummary>,
    #[serde(default)]
    pub(crate) findings: Vec<CheckFinding>,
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

pub(super) fn summarize_report_metadata(
    report: &Report,
) -> (
    BTreeMap<String, CheckCoverageSummary>,
    CheckProvenanceSummary,
    SuppressionSummary,
) {
    let coverage = report
        .coverage
        .iter()
        .map(|(name, cov)| (name.clone(), summarize_analysis_coverage(cov)))
        .collect();
    let provenance = CheckProvenanceSummary {
        identity_scheme: report.provenance.identity_scheme.clone(),
        scope_digest: report.provenance.scope_digest.clone(),
        analyses: report.provenance.analyses.clone(),
    };
    (coverage, provenance, report.suppression.clone())
}

fn summarize_analysis_coverage(cov: &AnalysisCoverage) -> CheckCoverageSummary {
    let languages = cov
        .languages
        .iter()
        .map(|(language, receipt)| (language.clone(), receipt.status))
        .collect();
    let limitations = collect_summary_limitations(cov);
    CheckCoverageSummary {
        status: cov.status,
        scanned_files: cov.scanned_files,
        languages,
        limitations,
    }
}

fn collect_summary_limitations(cov: &AnalysisCoverage) -> Vec<CoverageLimitation> {
    let mut by_code = BTreeMap::<String, CoverageLimitation>::new();
    for lim in &cov.limitations {
        merge_limitation_max(&mut by_code, lim);
    }
    let mut unsupported_langs = Vec::new();
    let mut lang_totals = BTreeMap::<String, CoverageLimitation>::new();
    for (lang, receipt) in &cov.languages {
        for lim in &receipt.limitations {
            if lim.code == "unsupported_language" {
                unsupported_langs.push(lang.as_str());
            }
            lang_totals
                .entry(lim.code.clone())
                .and_modify(|existing| existing.count = existing.count.saturating_add(lim.count))
                .or_insert_with(|| lim.clone());
        }
    }
    if let Some(unsupported) = lang_totals.get_mut("unsupported_language") {
        unsupported.message = format!(
            "unsupported language(s) skipped: {}",
            unsupported_langs.join(", ")
        );
    }
    for lim in lang_totals.values() {
        merge_limitation_max(&mut by_code, lim);
    }
    for rule in cov.rules.values() {
        for lim in &rule.limitations {
            merge_limitation_max(&mut by_code, lim);
        }
    }
    by_code.into_values().collect()
}

fn merge_limitation_max(
    by_code: &mut BTreeMap<String, CoverageLimitation>,
    lim: &CoverageLimitation,
) {
    by_code
        .entry(lim.code.clone())
        .and_modify(|existing| existing.count = existing.count.max(lim.count))
        .or_insert_with(|| lim.clone());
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
            "reforge.codebase.duplicate_file",
            "dup:validate_email",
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
                renamed_from: None,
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
                renamed_from: None,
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

    #[test]
    fn render_human_includes_finding_message_detail_when_distinct_from_title() {
        let finding = CheckFinding::local(LocalFinding {
            prefix: "guard",
            rule: "reforge.anti_gaming.config_tampering",
            family: "reforge.check.anti_gaming",
            title_prefix: "Anti-gaming guard",
            kind: "threshold_relaxed",
            path: "reforge.toml",
            line: 5,
            message:
                "Config diff in reforge.toml:5 relaxes threshold `max-function-lines` from 150 to 300"
                    .into(),
            action: "Revert the threshold relaxation.",
        });
        let output = CheckOutput {
            status: "fail".into(),
            scope: "working-tree".into(),
            changed_files: vec!["reforge.toml".into()],
            finding_count: 1,
            skipped_preexisting: 0,
            config_changes_allowed: false,
            unknown_baseline: Vec::new(),
            coverage: BTreeMap::new(),
            provenance: None,
            suppression: None,
            findings: vec![finding],
        };
        let rendered = render_human(&output);
        assert!(
            rendered.contains("Detail:  Config diff in reforge.toml:5 relaxes threshold"),
            "human output must display finding.message detail:\n{rendered}"
        );
    }
}
