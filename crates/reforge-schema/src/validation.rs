use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail};

use crate::{
    AnalysisCoverage, BaselineComparison, BaselineEntry, BaselineState, CoverageLimitation,
    CoverageStatus, EntityRef, Evidence, IDENTITY_SCHEME, Issue, REPORT_SCHEMA_VERSION,
    ReportProvenance, RuleActivation, Subject, SuppressionSummary, canonical_path,
    content_fingerprint, issue_id,
};

mod comparison;
pub(crate) use comparison::{comparison_entry, coverage_is_downgraded};

pub(crate) fn validate_provenance(
    provenance: &ReportProvenance,
    coverage: &BTreeMap<String, AnalysisCoverage>,
) -> Result<()> {
    if provenance.identity_scheme != IDENTITY_SCHEME {
        bail!(
            "unsupported report identity scheme `{}`; expected `{IDENTITY_SCHEME}`",
            provenance.identity_scheme
        );
    }
    if provenance.scope_digest.trim().is_empty() {
        bail!("report provenance scope digest must not be empty");
    }
    for (analysis, analysis_coverage) in coverage {
        let entry = provenance
            .analyses
            .get(analysis)
            .with_context(|| format!("missing provenance for analysis `{analysis}`"))?;
        if entry.config_digest.trim().is_empty() || entry.policy_digest.trim().is_empty() {
            bail!("analysis provenance digests must not be empty for `{analysis}`");
        }
        for rule in analysis_coverage.rules.keys() {
            validate_rule_provenance(provenance, rule)?;
        }
    }
    Ok(())
}

fn validate_rule_provenance(provenance: &ReportProvenance, rule: &str) -> Result<()> {
    let entry = provenance
        .rules
        .get(rule)
        .with_context(|| format!("missing provenance for rule `{rule}`"))?;
    if entry.semantic_version.trim().is_empty() || entry.evaluation_digest.trim().is_empty() {
        bail!("rule provenance fields must not be empty for `{rule}`");
    }
    Ok(())
}

pub(crate) fn validate_coverage(
    coverage_by_analysis: &BTreeMap<String, AnalysisCoverage>,
) -> Result<()> {
    for (analysis, coverage) in coverage_by_analysis {
        validate_analysis_name("coverage analysis", analysis)?;
        if coverage.status == CoverageStatus::Observed && !coverage.limitations.is_empty() {
            bail!(
                "coverage for analysis `{analysis}` cannot be observed with non-empty limitations"
            );
        }
        validate_language_coverage(coverage)?;
        validate_rule_coverage(coverage)?;
        validate_limitations(&coverage.limitations)?;
    }
    Ok(())
}

pub(crate) fn validate_suppression(suppression: &SuppressionSummary) -> Result<()> {
    let mut total: usize = 0;
    for (rule, count) in &suppression.by_rule {
        validate_namespace("suppression rule", rule)?;
        total = total.saturating_add(*count);
    }
    if suppression.evidence_count != total {
        bail!(
            "suppression summary evidence_count ({}) does not match sum of by_rule ({total})",
            suppression.evidence_count
        );
    }
    for unused in &suppression.unused_config_suppressions {
        if unused.trim().is_empty() {
            bail!("unused_config_suppressions entries must not be empty");
        }
    }
    Ok(())
}

pub(crate) fn validate_baseline_comparison(
    comparison: &Option<BaselineComparison>,
    issues: &[Issue],
) -> Result<()> {
    let Some(comparison) = comparison else {
        return Ok(());
    };
    let present = issues
        .iter()
        .map(|issue| issue.id.as_str())
        .collect::<BTreeSet<_>>();
    for issue_id in &present {
        if !comparison.issues.contains_key(*issue_id) {
            bail!("baseline comparison is missing entry for present issue {issue_id}");
        }
    }
    for (id, entry) in &comparison.issues {
        validate_baseline_entry(id, entry, present.contains(id.as_str()))?;
    }
    Ok(())
}

fn validate_baseline_entry(id: &str, entry: &BaselineEntry, is_present: bool) -> Result<()> {
    if !is_valid_prefixed_hex_id(id, "ri7") {
        bail!(
            "baseline comparison entry `{id}` is not a valid schema {REPORT_SCHEMA_VERSION} issue ID"
        );
    }
    if is_present && entry.state == BaselineState::Absent {
        bail!("present issue {id} cannot have baseline state `absent`");
    }
    if !is_present && !matches!(entry.state, BaselineState::Absent | BaselineState::Unknown) {
        bail!(
            "absent issue {id} cannot have baseline state `{:?}`",
            entry.state
        );
    }
    validate_baseline_reason(id, entry)
}

fn validate_baseline_reason(id: &str, entry: &BaselineEntry) -> Result<()> {
    let has_reason = entry
        .reason
        .as_deref()
        .is_some_and(|reason| !reason.trim().is_empty());
    if entry.state == BaselineState::Unknown && !has_reason {
        bail!("unknown baseline state for issue {id} must include a non-empty reason");
    }
    if entry.state != BaselineState::Unknown && entry.reason.is_some() {
        bail!(
            "non-unknown baseline state `{:?}` for issue {id} must not include a reason",
            entry.state
        );
    }
    Ok(())
}

fn validate_language_coverage(coverage: &AnalysisCoverage) -> Result<()> {
    for (language_name, language) in &coverage.languages {
        if language.status == CoverageStatus::Observed && !language.limitations.is_empty() {
            bail!(
                "language coverage for `{language_name}` cannot be observed with non-empty limitations"
            );
        }
        for (capability, receipt) in &language.capabilities {
            validate_code("coverage capability", capability)?;
            if receipt.status == CoverageStatus::Observed && !receipt.limitations.is_empty() {
                bail!(
                    "capability coverage for `{language_name}.{capability}` cannot be observed with non-empty limitations"
                );
            }
            validate_limitations(&receipt.limitations)?;
        }
        validate_limitations(&language.limitations)?;
    }
    Ok(())
}

fn validate_rule_coverage(coverage: &AnalysisCoverage) -> Result<()> {
    for (rule, execution) in &coverage.rules {
        validate_namespace("coverage rule", rule)?;
        if execution.status == CoverageStatus::Observed && !execution.limitations.is_empty() {
            bail!("rule coverage for `{rule}` cannot be observed with non-empty limitations");
        }
        for observation in &execution.observations {
            validate_code("coverage observation name", &observation.name)?;
            if observation.unit.trim().is_empty() {
                bail!(
                    "coverage observation {} has an empty unit",
                    observation.name
                );
            }
        }
        validate_limitations(&execution.limitations)?;
    }
    Ok(())
}

fn validate_limitations(limitations: &[CoverageLimitation]) -> Result<()> {
    for limitation in limitations {
        validate_code("coverage limitation code", &limitation.code)?;
        if limitation.count == 0 {
            bail!("coverage limitation {} has a zero count", limitation.code);
        }
    }
    Ok(())
}

pub(crate) fn validate_issues(
    issues: &[Issue],
    coverage_by_analysis: &BTreeMap<String, AnalysisCoverage>,
) -> Result<()> {
    let mut issue_ids = BTreeSet::new();
    let mut evidence_ids = BTreeSet::new();
    for issue in issues {
        let Some(analysis_coverage) = coverage_by_analysis.get(&issue.analysis) else {
            bail!(
                "issue {} names analysis `{}` which is absent from coverage",
                issue.id,
                issue.analysis
            );
        };
        validate_issue(issue, analysis_coverage, &mut evidence_ids)?;
        if !issue_ids.insert(&issue.id) {
            bail!("duplicate issue ID {}", issue.id);
        }
    }
    Ok(())
}

fn validate_issue<'a>(
    issue: &'a Issue,
    analysis_coverage: &AnalysisCoverage,
    evidence_ids: &mut BTreeSet<&'a str>,
) -> Result<()> {
    validate_analysis_name("issue analysis", &issue.analysis)?;
    validate_namespace("issue family", &issue.family)?;
    validate_subject(&issue.subject)?;
    if !is_valid_prefixed_hex_id(&issue.id, "ri7") {
        bail!(
            "issue `{}` is not a valid schema {REPORT_SCHEMA_VERSION} issue ID",
            issue.id
        );
    }
    if issue.id != issue_id(&issue.family, &issue.subject) {
        bail!("issue {} has an invalid stable ID", issue.id);
    }
    if issue.content_fingerprint != content_fingerprint(issue) {
        bail!("issue {} has an invalid content fingerprint", issue.id);
    }
    if issue.evidence.is_empty() {
        bail!("issue {} has no evidence", issue.id);
    }
    for evidence in &issue.evidence {
        validate_issue_evidence(issue, analysis_coverage, evidence, evidence_ids)?;
    }
    Ok(())
}

fn validate_subject(subject: &Subject) -> Result<()> {
    match subject {
        Subject::Repository => Ok(()),
        Subject::Directory { entity } | Subject::File { entity } => validate_entity(entity, false),
        Subject::Symbol { entity } => validate_entity(entity, true),
        Subject::Group { members } => {
            if members.is_empty() {
                bail!("group subject must contain at least one member");
            }
            let mut identities = BTreeSet::new();
            for member in members {
                validate_entity(member, false)?;
                if !identities.insert(member.identity()) {
                    bail!("group subject contains duplicate members");
                }
            }
            Ok(())
        }
    }
}

fn validate_entity(entity: &EntityRef, symbol_required: bool) -> Result<()> {
    if entity.key.trim().is_empty() {
        bail!("subject entity key must not be empty");
    }
    validate_path("subject entity path", &entity.path)?;
    if entity.symbol.as_deref() == Some("") {
        bail!("subject entity symbol must be omitted rather than empty");
    }
    if symbol_required
        && entity
            .symbol
            .as_deref()
            .is_none_or(|symbol| symbol.trim().is_empty())
    {
        bail!("symbol subject must name a symbol");
    }
    Ok(())
}

fn validate_path(label: &str, path: &str) -> Result<()> {
    if path.trim().is_empty() {
        bail!("{label} must not be empty");
    }
    if path.chars().any(char::is_control) {
        bail!("{label} must not contain control characters: `{path}`");
    }
    if canonical_path(path) != path {
        bail!("{label} must be canonical: `{path}`");
    }
    Ok(())
}

fn validate_issue_evidence<'a>(
    issue: &Issue,
    analysis_coverage: &AnalysisCoverage,
    evidence: &'a Evidence,
    evidence_ids: &mut BTreeSet<&'a str>,
) -> Result<()> {
    validate_namespace("evidence rule", &evidence.rule)?;
    if !is_valid_prefixed_hex_id(&evidence.id, "re7") {
        bail!(
            "evidence `{}` is not a valid schema {REPORT_SCHEMA_VERSION} evidence ID",
            evidence.id
        );
    }
    let Some(rule_execution) = analysis_coverage.rules.get(&evidence.rule) else {
        bail!(
            "evidence {} names rule `{}` which is absent from coverage for analysis `{}`",
            evidence.id,
            evidence.rule,
            issue.analysis
        );
    };
    if rule_execution.enabled_source == RuleActivation::Disabled {
        bail!(
            "evidence {} names rule `{}` which is disabled in coverage for analysis `{}`",
            evidence.id,
            evidence.rule,
            issue.analysis
        );
    }
    if rule_execution.status == CoverageStatus::Unsupported {
        bail!(
            "evidence {} names rule `{}` which has unsupported coverage in analysis `{}`",
            evidence.id,
            evidence.rule,
            issue.analysis
        );
    }
    if rule_execution.status == CoverageStatus::NotApplicable {
        bail!(
            "evidence {} names rule `{}` which has not_applicable coverage in analysis `{}`",
            evidence.id,
            evidence.rule,
            issue.analysis
        );
    }
    if !evidence_ids.insert(evidence.id.as_str()) {
        bail!("duplicate evidence ID {}", evidence.id);
    }
    for location in &evidence.locations {
        validate_path("evidence location path", &location.path)?;
    }
    for measurement in &evidence.measurements {
        if !measurement.value.is_finite() {
            bail!(
                "evidence {} measurement `{}` has non-finite value",
                evidence.id,
                measurement.name
            );
        }
        if let Some(threshold) = measurement.threshold
            && !threshold.is_finite()
        {
            bail!(
                "evidence {} measurement `{}` has non-finite threshold",
                evidence.id,
                measurement.name
            );
        }
        if measurement.comparison.is_some() && measurement.threshold.is_none() {
            bail!(
                "evidence {} measurement `{}` specifies comparison without a threshold",
                evidence.id,
                measurement.name
            );
        }
    }
    Ok(())
}

fn is_valid_prefixed_hex_id(value: &str, prefix: &str) -> bool {
    value
        .strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(|hex| {
            hex.len() == 20
                && hex
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
}

fn is_safe_identifier_segment(segment: &str) -> bool {
    let mut bytes = segment.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_lowercase() || first.is_ascii_digit())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn validate_analysis_name(label: &str, value: &str) -> Result<()> {
    if value.is_empty() || !value.split('.').all(is_safe_identifier_segment) {
        bail!(
            "{label} `{value}` must be a safe dotted identifier (for example codebase or acme.security)"
        );
    }
    Ok(())
}

pub(crate) fn validate_namespace(label: &str, value: &str) -> Result<()> {
    if !value.contains('.') || !value.split('.').all(is_safe_identifier_segment) {
        bail!("{label} `{value}` must be namespaced (for example reforge.codebase.large_file)");
    }
    Ok(())
}

fn validate_code(label: &str, value: &str) -> Result<()> {
    let valid_segments = !value.is_empty()
        && value.split('_').all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        });
    if !valid_segments {
        bail!("{label} `{value}` must use lowercase snake_case");
    }
    Ok(())
}
