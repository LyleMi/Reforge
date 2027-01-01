use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, bail};

use crate::coverage::ReceiptRef;
use crate::fingerprint::{EVIDENCE_ID_PREFIX, ISSUE_ID_PREFIX};
use crate::path::{canonical_path_cow, is_windows_drive_relative};
use crate::{
    AnalysisCoverage, BaselineComparison, BaselineEntry, BaselineState, CoverageLimitation,
    CoverageStatus, EntityRef, Evidence, IDENTITY_SCHEME, Issue, Location, Measurement, Producer,
    REPORT_SCHEMA_VERSION, Report, ReportProvenance, ReportSummary, Subject, SuppressionSummary,
    Target, check_schema_version, content_fingerprint, issue_id,
};

impl Report {
    pub fn validate(&self) -> Result<()> {
        check_schema_version(u64::from(self.schema_version))?;
        validate_producer_and_target(&self.producer, &self.target)?;
        validate_provenance(&self.provenance, &self.coverage)?;
        validate_suppression(&self.suppression)?;
        if self.coverage.is_empty() {
            bail!("report coverage must name at least one analysis");
        }
        validate_coverage(&self.coverage)?;
        validate_issues(&self.issues, &self.coverage)?;
        validate_baseline_comparison(&self.baseline_comparison, &self.issues)?;
        if self.summary != ReportSummary::from_contents(&self.coverage, &self.issues) {
            bail!("report summary does not match coverage and issue contents");
        }
        Ok(())
    }
}

fn validate_producer_and_target(producer: &Producer, target: &Target) -> Result<()> {
    validate_namespace("producer name", &producer.name)?;
    require_non_empty("producer version", &producer.version)?;
    require_optional_non_empty("producer revision", producer.revision.as_deref())?;
    require_non_empty("target root", &target.root)?;
    require_non_empty("target workspace_identity", &target.workspace_identity)?;
    require_optional_non_empty("target source_revision", target.source_revision.as_deref())
}

fn require_non_empty(label: &str, value: &str) -> Result<()> {
    if value.trim().is_empty() {
        bail!("{label} must not be empty");
    }
    Ok(())
}

fn require_optional_non_empty(label: &str, value: Option<&str>) -> Result<()> {
    if value.is_some_and(|v| v.trim().is_empty()) {
        bail!("{label} must be omitted rather than empty");
    }
    Ok(())
}

fn validate_receipt(label: &str, receipt: ReceiptRef<'_>) -> Result<()> {
    if receipt.status == CoverageStatus::Observed && !receipt.limitations.is_empty() {
        bail!("{label} cannot be observed with non-empty limitations");
    }
    validate_limitations(receipt.limitations)
}

fn validate_provenance(
    provenance: &ReportProvenance,
    coverage: &BTreeMap<String, AnalysisCoverage>,
) -> Result<()> {
    if provenance.identity_scheme != IDENTITY_SCHEME {
        bail!(
            "unsupported report identity scheme `{}`; expected `{IDENTITY_SCHEME}`",
            provenance.identity_scheme
        );
    }
    require_non_empty("report provenance scope digest", &provenance.scope_digest)?;
    for (analysis, entry) in &provenance.analyses {
        validate_analysis_name("provenance analysis", analysis)?;
        if entry.config_digest.trim().is_empty() || entry.policy_digest.trim().is_empty() {
            bail!("analysis provenance digests must not be empty for `{analysis}`");
        }
    }
    for (rule, entry) in &provenance.rules {
        validate_namespace("provenance rule", rule)?;
        if entry.semantic_version.trim().is_empty() || entry.evaluation_digest.trim().is_empty() {
            bail!("rule provenance fields must not be empty for `{rule}`");
        }
    }
    for (analysis, analysis_coverage) in coverage {
        if !provenance.analyses.contains_key(analysis) {
            bail!("missing provenance for analysis `{analysis}`");
        }
        for rule in analysis_coverage.rules.keys() {
            if !provenance.rules.contains_key(rule) {
                bail!("missing provenance for rule `{rule}`");
            }
        }
    }
    Ok(())
}

fn validate_coverage(coverage_by_analysis: &BTreeMap<String, AnalysisCoverage>) -> Result<()> {
    for (analysis, coverage) in coverage_by_analysis {
        validate_analysis_name("coverage analysis", analysis)?;
        validate_receipt(
            &format!("coverage for analysis `{analysis}`"),
            coverage.as_receipt(),
        )?;
        validate_language_coverage(coverage)?;
        validate_rule_coverage(coverage)?;
    }
    Ok(())
}

fn validate_suppression(suppression: &SuppressionSummary) -> Result<()> {
    let mut total: usize = 0;
    for (rule, count) in &suppression.by_rule {
        validate_namespace("suppression rule", rule)?;
        if *count == 0 {
            bail!("suppression summary rule `{rule}` has a zero count");
        }
        let Some(next) = total.checked_add(*count) else {
            bail!("suppression summary by_rule counts overflow usize");
        };
        total = next;
    }
    if suppression.evidence_count != total {
        bail!(
            "suppression summary evidence_count ({}) does not match sum of by_rule ({total})",
            suppression.evidence_count
        );
    }
    for unused in &suppression.unused_config_suppressions {
        require_non_empty("unused_config_suppressions entries", unused)?;
    }
    Ok(())
}

fn validate_baseline_comparison(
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
    if !is_valid_prefixed_hex_id(id, ISSUE_ID_PREFIX) {
        bail!(
            "baseline comparison entry `{id}` is not a valid schema {REPORT_SCHEMA_VERSION} issue ID"
        );
    }
    if is_present && entry.state == BaselineState::Absent {
        bail!("present issue {id} cannot have baseline state `absent`");
    }
    if !is_present && !matches!(entry.state, BaselineState::Absent | BaselineState::Unknown) {
        bail!(
            "absent issue {id} cannot have baseline state `{}`",
            entry.state
        );
    }
    let has_reason = entry
        .reason
        .as_deref()
        .is_some_and(|r| !r.trim().is_empty());
    if entry.state == BaselineState::Unknown && !has_reason {
        bail!("unknown baseline state for issue {id} must include a non-empty reason");
    }
    if entry.state != BaselineState::Unknown && entry.reason.is_some() {
        bail!(
            "non-unknown baseline state `{}` for issue {id} must not include a reason",
            entry.state
        );
    }
    Ok(())
}

fn validate_language_coverage(coverage: &AnalysisCoverage) -> Result<()> {
    for (language_name, language) in &coverage.languages {
        require_non_empty("coverage language name", language_name)?;
        if language_name.trim() != language_name || language_name.chars().any(char::is_control) {
            bail!(
                "coverage language name `{language_name}` must not contain control characters or leading/trailing whitespace"
            );
        }
        validate_receipt(
            &format!("language coverage for `{language_name}`"),
            language.as_receipt(),
        )?;
        for (capability, receipt) in &language.capabilities {
            validate_code("coverage capability", capability)?;
            validate_receipt(
                &format!("capability coverage for `{language_name}.{capability}`"),
                receipt.as_receipt(),
            )?;
        }
    }
    Ok(())
}

fn validate_rule_coverage(coverage: &AnalysisCoverage) -> Result<()> {
    for (rule, execution) in &coverage.rules {
        validate_namespace("coverage rule", rule)?;
        validate_receipt(
            &format!("rule coverage for `{rule}`"),
            execution.as_receipt(),
        )?;
        for observation in &execution.observations {
            validate_code("coverage observation name", &observation.name)?;
            require_non_empty(
                &format!("coverage observation {} unit", observation.name),
                &observation.unit,
            )?;
        }
    }
    Ok(())
}

fn validate_limitations(limitations: &[CoverageLimitation]) -> Result<()> {
    let mut seen_codes = BTreeSet::new();
    for limitation in limitations {
        validate_code("coverage limitation code", &limitation.code)?;
        if !seen_codes.insert(limitation.code.as_str()) {
            bail!("duplicate coverage limitation code `{}`", limitation.code);
        }
        if limitation.count == 0 {
            bail!("coverage limitation {} has a zero count", limitation.code);
        }
        if limitation.message.trim().is_empty() {
            bail!(
                "coverage limitation {} must include a non-empty message",
                limitation.code
            );
        }
    }
    Ok(())
}

fn validate_issues(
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
    require_non_empty(&format!("issue {} title", issue.id), &issue.title)?;
    require_non_empty(&format!("issue {} guidance", issue.id), &issue.guidance)?;
    if !is_valid_prefixed_hex_id(&issue.id, ISSUE_ID_PREFIX) {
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
    require_non_empty("subject entity key", &entity.key)?;
    validate_path("subject entity path", &entity.path)?;
    if symbol_required {
        if entity
            .symbol
            .as_deref()
            .is_none_or(|symbol| symbol.trim().is_empty())
        {
            bail!("symbol subject must name a symbol");
        }
    } else {
        require_optional_non_empty("subject entity symbol", entity.symbol.as_deref())?;
    }
    Ok(())
}

fn validate_path(label: &str, path: &str) -> Result<()> {
    require_non_empty(label, path)?;
    if path.chars().any(char::is_control) {
        bail!("{label} must not contain control characters: `{path}`");
    }
    if is_windows_drive_relative(path) {
        bail!("{label} must not be a Windows drive-relative path: `{path}`");
    }
    if canonical_path_cow(path) != path {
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
    require_non_empty(
        &format!("evidence {} message", evidence.id),
        &evidence.message,
    )?;
    if !is_valid_prefixed_hex_id(&evidence.id, EVIDENCE_ID_PREFIX) {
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
    if !rule_execution.is_active() {
        bail!(
            "evidence {} names rule `{}` which is disabled in coverage for analysis `{}`",
            evidence.id,
            evidence.rule,
            issue.analysis
        );
    }
    if !rule_execution.status.is_observable() {
        bail!(
            "evidence {} names rule `{}` which has {} coverage in analysis `{}`",
            evidence.id,
            evidence.rule,
            rule_execution.status,
            issue.analysis
        );
    }
    if !evidence_ids.insert(evidence.id.as_str()) {
        bail!("duplicate evidence ID {}", evidence.id);
    }
    for location in &evidence.locations {
        validate_location(&evidence.id, location)?;
    }
    for measurement in &evidence.measurements {
        validate_measurement(&evidence.id, measurement)?;
    }
    Ok(())
}

fn validate_location(evidence_id: &str, location: &Location) -> Result<()> {
    validate_path("evidence location path", &location.path)?;
    if location.line == Some(0) {
        bail!(
            "evidence {evidence_id} location `{}` must use a 1-based line number",
            location.path
        );
    }
    require_optional_non_empty(
        &format!("evidence {evidence_id} location `{}` symbol", location.path),
        location.symbol.as_deref(),
    )
}

fn validate_measurement(evidence_id: &str, m: &Measurement) -> Result<()> {
    require_non_empty(&format!("evidence {evidence_id} measurement name"), &m.name)?;
    require_non_empty(
        &format!("evidence {evidence_id} measurement `{}` unit", m.name),
        &m.unit,
    )?;
    if !m.value.is_finite() {
        bail!(
            "evidence {evidence_id} measurement `{}` has non-finite value",
            m.name
        );
    }
    if m.threshold.is_some_and(|t| !t.is_finite()) {
        bail!(
            "evidence {evidence_id} measurement `{}` has non-finite threshold",
            m.name
        );
    }
    match (m.threshold.is_some(), m.comparison.is_some()) {
        (false, true) => bail!(
            "evidence {evidence_id} measurement `{}` specifies comparison without a threshold",
            m.name
        ),
        (true, false) => bail!(
            "evidence {evidence_id} measurement `{}` specifies threshold without a comparison",
            m.name
        ),
        _ => Ok(()),
    }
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

fn validate_namespace(label: &str, value: &str) -> Result<()> {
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
