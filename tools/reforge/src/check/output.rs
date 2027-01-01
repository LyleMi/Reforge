use std::collections::BTreeMap;

use reforge_schema::{
    AnalysisCoverage, AnalysisProvenance, CoverageLimitation, CoverageStatus, Evidence, Issue,
    Location, Measurement, Report, SuppressionSummary,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CheckStatus {
    Pass,
    Fail,
}

impl CheckStatus {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
        }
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
    pub(crate) changed_locations: Vec<Location>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) reuse_candidates: Vec<Location>,
    #[serde(default)]
    pub(crate) action_hint: String,
    #[serde(default)]
    pub(crate) guidance: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) measurements: Vec<Measurement>,
}

pub(super) enum LocalTarget<'a> {
    File { path: &'a str, line: usize },
    Scope(&'a str),
    Repo,
}

pub(super) struct LocalFinding<'a> {
    pub(super) prefix: &'a str,
    pub(super) rule: &'a str,
    pub(super) family: &'a str,
    pub(super) title_prefix: &'a str,
    pub(super) kind: &'a str,
    pub(super) target: LocalTarget<'a>,
    pub(super) message: String,
    pub(super) action: &'a str,
}

impl CheckFinding {
    pub(super) fn local(spec: LocalFinding<'_>) -> Self {
        let (issue_id, changed_locations) = match spec.target {
            LocalTarget::File { path, line } => (
                format!("{}:{}:{path}:{line}", spec.prefix, spec.kind),
                vec![Location {
                    path: path.to_string(),
                    line: Some(line),
                    symbol: Some(spec.kind.to_string()),
                }],
            ),
            LocalTarget::Scope(scope_id) => (
                format!("{}:{}:{scope_id}", spec.prefix, spec.kind),
                Vec::new(),
            ),
            LocalTarget::Repo => (format!("{}:{}", spec.prefix, spec.kind), Vec::new()),
        };
        Self {
            issue_id,
            evidence_id: None,
            rule: spec.rule.to_string(),
            family: spec.family.to_string(),
            title: format!("{}: {}", spec.title_prefix, spec.kind),
            message: spec.message,
            changed_locations,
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
    pub(crate) status: CheckStatus,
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
    pub(super) fn new(
        scope: String,
        changed_files: Vec<String>,
        findings: Vec<CheckFinding>,
        unknown_baseline: Vec<UnknownBaselineEntry>,
        config_changes_allowed: bool,
    ) -> Self {
        let finding_count = findings.len();
        let status = if finding_count == 0 && unknown_baseline.is_empty() {
            CheckStatus::Pass
        } else {
            CheckStatus::Fail
        };
        Self {
            status,
            scope,
            changed_files,
            finding_count,
            skipped_preexisting: 0,
            config_changes_allowed,
            unknown_baseline,
            coverage: BTreeMap::new(),
            provenance: None,
            suppression: None,
            findings,
        }
    }

    pub(crate) fn is_clean(&self) -> bool {
        self.finding_count == 0 && self.unknown_baseline.is_empty()
    }

    pub(super) fn attach_report_metadata(&mut self, report: &Report) {
        self.coverage = report
            .coverage
            .iter()
            .map(|(name, cov)| (name.clone(), summarize_analysis_coverage(cov)))
            .collect();
        self.provenance = Some(CheckProvenanceSummary {
            identity_scheme: report.provenance.identity_scheme.clone(),
            scope_digest: report.provenance.scope_digest.clone(),
            analyses: report.provenance.analyses.clone(),
        });
        self.suppression = Some(report.suppression.clone());
    }
}

fn summarize_analysis_coverage(cov: &AnalysisCoverage) -> CheckCoverageSummary {
    let languages = cov
        .languages
        .iter()
        .map(|(language, receipt)| (language.clone(), receipt.status))
        .collect();
    CheckCoverageSummary {
        status: cov.status,
        scanned_files: cov.scanned_files,
        languages,
        limitations: cov.aggregate_limitations(),
    }
}

pub(super) struct MatchedIssue<'a> {
    pub(super) issue: &'a Issue,
    pub(super) evidence: Vec<&'a Evidence>,
}
