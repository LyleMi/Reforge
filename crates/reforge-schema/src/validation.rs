use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail};

use crate::{
    ANALYSIS_CODEBASE, ANALYSIS_DATAFLOW, ANALYSIS_UNITY, AnalysisCoverage, BaselineComparison,
    BaselineEntry, BaselineState, CoverageLimitation, CoverageStatus, EntityRef, Evidence,
    IDENTITY_SCHEME, Issue, IssueKind, Report, ReportProvenance, RuleExecution, Subject,
    SuppressionSummary, canonical_path, content_fingerprint, issue_id,
};

pub(crate) fn coverage_is_downgraded(
    current: &AnalysisCoverage,
    previous: &AnalysisCoverage,
) -> bool {
    current.status.rank() < previous.status.rank()
        || previous.languages.iter().any(|(language, before)| {
            current
                .languages
                .get(language)
                .is_none_or(|after| after.status.rank() < before.status.rank())
        })
        || previous.rules.iter().any(|(rule, before)| {
            current
                .rules
                .get(rule)
                .is_none_or(|after| after.status.rank() < before.status.rank())
        })
}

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
    for analysis in coverage.keys() {
        let entry = provenance
            .analyses
            .get(analysis)
            .with_context(|| format!("missing provenance for analysis `{analysis}`"))?;
        if entry.config_digest.trim().is_empty() || entry.policy_digest.trim().is_empty() {
            bail!("analysis provenance digests must not be empty for `{analysis}`");
        }
        for rule in coverage[analysis].rules.keys() {
            validate_rule_provenance(provenance, rule)?;
        }
    }
    Ok(())
}

pub(crate) fn validate_rule_provenance(provenance: &ReportProvenance, rule: &str) -> Result<()> {
    let entry = provenance
        .rules
        .get(rule)
        .with_context(|| format!("missing provenance for rule `{rule}`"))?;
    if entry.semantic_version.trim().is_empty() || entry.evaluation_digest.trim().is_empty() {
        bail!("rule provenance fields must not be empty for `{rule}`");
    }
    Ok(())
}

pub(crate) fn comparison_entry(
    current: &Report,
    baseline: &Report,
    issue: &Issue,
    comparable_state: BaselineState,
) -> BaselineEntry {
    match comparison_unknown_reason(ComparisonInputs {
        current,
        baseline,
        issue,
    }) {
        Some(reason) => BaselineEntry {
            state: BaselineState::Unknown,
            reason: Some(if issue.kind == IssueKind::Policy {
                format!("policy_issue:{reason}")
            } else {
                reason
            }),
        },
        None => BaselineEntry {
            state: comparable_state,
            reason: None,
        },
    }
}

struct ComparisonInputs<'a> {
    current: &'a Report,
    baseline: &'a Report,
    issue: &'a Issue,
}

fn comparison_unknown_reason(input: ComparisonInputs<'_>) -> Option<String> {
    if input.current.provenance.scope_digest != input.baseline.provenance.scope_digest {
        return Some("scope_changed".into());
    }
    analysis_unknown_reason(&input)
        .or_else(|| coverage_unknown_reason(&input))
        .or_else(|| rule_unknown_reason(&input))
}

fn analysis_unknown_reason(input: &ComparisonInputs<'_>) -> Option<String> {
    let (Some(current), Some(baseline)) = (
        input.current.provenance.analyses.get(&input.issue.analysis),
        input.baseline.provenance.analyses.get(&input.issue.analysis),
    ) else {
        return Some("analysis_not_evaluated".into());
    };
    if current.config_digest != baseline.config_digest {
        return Some("analysis_config_changed".into());
    }
    if current.policy_digest != baseline.policy_digest {
        return Some("analysis_policy_changed".into());
    }
    None
}

fn coverage_unknown_reason(input: &ComparisonInputs<'_>) -> Option<String> {
    let current = input.current.coverage.get(&input.issue.analysis);
    let baseline = input.baseline.coverage.get(&input.issue.analysis);
    match (current, baseline) {
        (Some(current), Some(baseline)) if !input.issue.evidence.is_empty()
            && input.issue.evidence.iter().all(|evidence| {
                match (current.rules.get(&evidence.rule), baseline.rules.get(&evidence.rule)) {
                    (Some(now), Some(before)) => comparable_rule_coverage(now, before),
                    _ => false,
                }
            }) => None,
        (Some(current), Some(baseline))
            if fully_observed(current)
                && fully_observed(baseline)
                && current.rules.keys().eq(baseline.rules.keys())
                && current
                    .rules
                    .iter()
                    .all(|(rule, now)| comparable_rule_coverage(now, &baseline.rules[rule])) =>
        {
            None
        }
        (Some(_), Some(_)) => Some("coverage_changed".into()),
        _ => Some("analysis_not_evaluated".into()),
    }
}

fn comparable_rule_coverage(current: &RuleExecution, baseline: &RuleExecution) -> bool {
    current.status == baseline.status
        && current.enabled_source == baseline.enabled_source
        && current.maturity == baseline.maturity
        && match current.status {
            CoverageStatus::Observed | CoverageStatus::NotApplicable => {
                current.limitations.is_empty() && baseline.limitations.is_empty()
            }
            CoverageStatus::Partial => {
                only_unsupported_language_limitations(&current.limitations)
                    && only_unsupported_language_limitations(&baseline.limitations)
                    && current.limitations == baseline.limitations
            }
            _ => false,
        }
}

fn only_unsupported_language_limitations(limitations: &[CoverageLimitation]) -> bool {
    !limitations.is_empty()
        && limitations
            .iter()
            .all(|limitation| limitation.code == "unsupported_language")
}

// Inventory and observation counts naturally change when code is added or
// removed. They are measurements, not changes in the configured scan scope.
fn fully_observed(coverage: &AnalysisCoverage) -> bool {
    coverage.status == CoverageStatus::Observed
        && coverage.limitations.is_empty()
        && coverage.languages.values().all(|language| {
            language.status == CoverageStatus::Observed && language.limitations.is_empty()
        })
        && coverage.rules.values().all(|rule| {
            matches!(rule.status, CoverageStatus::Observed | CoverageStatus::NotApplicable)
                && rule.limitations.is_empty()
        })
}

fn rule_unknown_reason(input: &ComparisonInputs<'_>) -> Option<String> {
    for rule in input
        .issue
        .evidence
        .iter()
        .map(|evidence| evidence.rule.as_str())
        .collect::<BTreeSet<_>>()
    {
        let (Some(current_rule), Some(baseline_rule)) = (
            input.current.provenance.rules.get(rule),
            input.baseline.provenance.rules.get(rule),
        ) else {
            return Some(format!("rule_not_evaluated:{rule}"));
        };
        if current_rule.semantic_version != baseline_rule.semantic_version {
            return Some(format!("rule_semantics_changed:{rule}"));
        }
        if current_rule.evaluation_digest != baseline_rule.evaluation_digest {
            return Some(format!("rule_evaluation_changed:{rule}"));
        }
    }
    None
}

pub(crate) fn validate_coverage(
    coverage_by_analysis: &BTreeMap<String, AnalysisCoverage>,
) -> Result<()> {
    for (analysis, coverage) in coverage_by_analysis {
        validate_analysis_name(analysis)?;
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
    if !id.starts_with("ri7-") {
        bail!("baseline comparison entry `{id}` is not a schema 27 issue ID");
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

fn validate_analysis_name(analysis: &str) -> Result<()> {
    if matches!(
        analysis,
        ANALYSIS_CODEBASE | ANALYSIS_DATAFLOW | ANALYSIS_UNITY
    ) {
        Ok(())
    } else {
        bail!("unknown analysis `{analysis}` in coverage")
    }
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
        if !matches!(
            execution.maturity.as_str(),
            "experimental" | "preview" | "stable"
        ) {
            bail!(
                "coverage rule `{rule}` has unknown maturity `{}`",
                execution.maturity
            );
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
        if !coverage_by_analysis.contains_key(&issue.analysis) {
            bail!(
                "issue {} names analysis `{}` which is absent from coverage",
                issue.id,
                issue.analysis
            );
        }
        validate_issue(issue, &mut evidence_ids)?;
        if !issue_ids.insert(&issue.id) {
            bail!("duplicate issue ID {}", issue.id);
        }
    }
    Ok(())
}

fn validate_issue(issue: &Issue, evidence_ids: &mut BTreeSet<String>) -> Result<()> {
    validate_code("issue analysis", &issue.analysis)?;
    validate_namespace("issue family", &issue.family)?;
    validate_subject(&issue.subject)?;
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
        validate_issue_evidence(issue, evidence, evidence_ids)?;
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
    if entity.path.trim().is_empty() {
        bail!("subject entity path must not be empty");
    }
    if canonical_path(&entity.path) != entity.path {
        bail!("subject entity path must be canonical: `{}`", entity.path);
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

fn validate_issue_evidence(
    issue: &Issue,
    evidence: &Evidence,
    evidence_ids: &mut BTreeSet<String>,
) -> Result<()> {
    validate_namespace("evidence rule", &evidence.rule)?;
    if !evidence.id.starts_with("re7-") {
        bail!("evidence {} is not a schema 27 evidence ID", evidence.id);
    }
    if issue.analysis != rule_analysis(&evidence.rule)? {
        bail!(
            "evidence {} belongs to a different analysis than issue {}",
            evidence.id,
            issue.id
        );
    }
    if !evidence_ids.insert(evidence.id.clone()) {
        bail!("duplicate evidence ID {}", evidence.id);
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
    }
    Ok(())
}

pub(crate) fn validate_namespace(label: &str, value: &str) -> Result<()> {
    if value.split_once('.').is_none_or(|(namespace, name)| {
        namespace.is_empty() || name.is_empty() || value.chars().any(char::is_whitespace)
    }) {
        bail!("{label} `{value}` must be namespaced (for example reforge.codebase.large_file)");
    }
    Ok(())
}

fn validate_code(label: &str, value: &str) -> Result<()> {
    if value.is_empty()
        || value.chars().any(|character| {
            !(character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_')
        })
    {
        bail!("{label} `{value}` must use lowercase snake_case");
    }
    Ok(())
}

fn rule_analysis(rule: &str) -> Result<&'static str> {
    if rule.starts_with("reforge.codebase.") {
        Ok(ANALYSIS_CODEBASE)
    } else if rule.starts_with("reforge.dataflow.") {
        Ok(ANALYSIS_DATAFLOW)
    } else if rule.starts_with("reforge.unity.") {
        Ok(ANALYSIS_UNITY)
    } else {
        bail!("evidence rule `{rule}` has an unknown producer namespace")
    }
}
