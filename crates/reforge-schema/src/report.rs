use std::collections::BTreeMap;
#[cfg(test)]
use std::collections::BTreeSet;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::{
    AnalysisCoverage, BaselineComparison, BaselineState, Issue, REPORT_SCHEMA_VERSION,
    ReportProvenance, comparison_entry, coverage_is_downgraded, validate_baseline_comparison,
    validate_coverage, validate_issues, validate_namespace, validate_provenance,
    validate_rule_provenance, validate_suppression,
};
#[cfg(test)]
use crate::{AnalysisProvenance, RuleProvenance, stable_id};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Producer {
    pub name: String,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub root: String,
    pub workspace_identity: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_revision: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportSummary {
    pub issue_count: usize,
    pub evidence_count: usize,
    pub scanned_files: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuppressionSummary {
    pub evidence_count: usize,
    pub by_rule: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unused_config_suppressions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReportInput {
    pub producer: Producer,
    pub target: Target,
    pub provenance: ReportProvenance,
    pub suppression: SuppressionSummary,
    pub coverage: BTreeMap<String, AnalysisCoverage>,
    pub issues: Vec<Issue>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub schema_version: u16,
    pub producer: Producer,
    pub target: Target,
    pub provenance: ReportProvenance,
    pub summary: ReportSummary,
    pub suppression: SuppressionSummary,
    pub coverage: BTreeMap<String, AnalysisCoverage>,
    pub issues: Vec<Issue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub baseline_comparison: Option<BaselineComparison>,
}

impl ReportSummary {
    fn from_contents(coverage: &BTreeMap<String, AnalysisCoverage>, issues: &[Issue]) -> Self {
        Self {
            issue_count: issues.len(),
            evidence_count: issues.iter().map(|issue| issue.evidence.len()).sum(),
            scanned_files: coverage
                .values()
                .map(|analysis| analysis.scanned_files)
                .max()
                .unwrap_or_default(),
        }
    }
}

impl Report {
    pub fn new(input: ReportInput) -> Self {
        let ReportInput {
            producer,
            target,
            provenance,
            suppression,
            coverage,
            mut issues,
        } = input;
        issues.sort_by(|left, right| left.id.cmp(&right.id));
        let summary = ReportSummary::from_contents(&coverage, &issues);
        Self {
            schema_version: REPORT_SCHEMA_VERSION,
            producer,
            target,
            provenance,
            summary,
            suppression,
            coverage,
            issues,
            baseline_comparison: None,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema_version < REPORT_SCHEMA_VERSION {
            bail!(
                "older Reforge report schema {} is unsupported; expected schema {REPORT_SCHEMA_VERSION}; regenerate the report with this version of Reforge",
                self.schema_version
            );
        }
        if self.schema_version > REPORT_SCHEMA_VERSION {
            bail!(
                "newer Reforge report schema {} is unsupported; expected schema {REPORT_SCHEMA_VERSION}; upgrade Reforge to read this report",
                self.schema_version
            );
        }
        validate_namespace("producer name", &self.producer.name)?;
        validate_provenance(&self.provenance, &self.coverage)?;
        validate_suppression(&self.suppression)?;
        if self.coverage.is_empty() {
            bail!("report coverage must name at least one analysis");
        }
        validate_coverage(&self.coverage)?;
        validate_issues(&self.issues, &self.coverage)?;
        for rule in self
            .issues
            .iter()
            .flat_map(|issue| issue.evidence.iter().map(|evidence| evidence.rule.as_str()))
        {
            validate_rule_provenance(&self.provenance, rule)?;
        }
        validate_baseline_comparison(&self.baseline_comparison, &self.issues)?;
        if self.summary != ReportSummary::from_contents(&self.coverage, &self.issues) {
            bail!("report summary does not match coverage and issue contents");
        }
        Ok(())
    }

    pub fn validate_baseline(&self, baseline: &Self) -> Result<()> {
        for (label, current, previous) in [
            ("producer", &self.producer.name, &baseline.producer.name),
            (
                "identity scheme",
                &self.provenance.identity_scheme,
                &baseline.provenance.identity_scheme,
            ),
            (
                "workspace",
                &self.target.workspace_identity,
                &baseline.target.workspace_identity,
            ),
        ] {
            if current != previous {
                bail!("baseline {label} does not match the current report");
            }
        }
        Ok(())
    }

    pub fn coverage_downgrades(&self, baseline: &Self) -> Vec<String> {
        baseline
            .coverage
            .iter()
            .filter_map(|(analysis, previous)| {
                self.coverage
                    .get(analysis)
                    .filter(|current| coverage_is_downgraded(current, previous))
                    .map(|_| analysis.clone())
            })
            .collect()
    }

    pub fn compare_to(&self, baseline: &Self) -> Result<BaselineComparison> {
        self.validate_baseline(baseline)?;
        let mut previous = baseline
            .issues
            .iter()
            .map(|issue| (issue.id.as_str(), issue))
            .collect::<BTreeMap<_, _>>();
        let mut issues = BTreeMap::new();
        for after in &self.issues {
            let state = match previous.remove(after.id.as_str()) {
                Some(before) if after.content_fingerprint == before.content_fingerprint => {
                    BaselineState::Unchanged
                }
                Some(_) => BaselineState::Updated,
                None => BaselineState::New,
            };
            issues.insert(
                after.id.clone(),
                comparison_entry(self, baseline, after, state),
            );
        }
        for (id, before) in previous {
            issues.insert(
                id.to_owned(),
                comparison_entry(self, baseline, before, BaselineState::Absent),
            );
        }
        Ok(BaselineComparison { issues })
    }
}

#[cfg(test)]
pub(crate) fn default_provenance(
    coverage: &BTreeMap<String, AnalysisCoverage>,
    issues: &[Issue],
) -> ReportProvenance {
    let analyses = coverage
        .keys()
        .map(|analysis| {
            (
                analysis.clone(),
                AnalysisProvenance {
                    config_digest: stable_id("cfg7", [analysis]),
                    policy_digest: stable_id("pol7", [analysis]),
                },
            )
        })
        .collect();
    let rules = coverage
        .values()
        .flat_map(|analysis| analysis.rules.keys().map(String::as_str))
        .chain(
            issues
                .iter()
                .flat_map(|issue| issue.evidence.iter().map(|evidence| evidence.rule.as_str())),
        )
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|rule| {
            (
                rule.to_owned(),
                RuleProvenance {
                    semantic_version: "0.0.0".into(),
                    evaluation_digest: stable_id("eval7", [rule]),
                },
            )
        })
        .collect();
    ReportProvenance {
        identity_scheme: crate::IDENTITY_SCHEME.into(),
        scope_digest: stable_id("scope7", ["default"]),
        analyses,
        rules,
    }
}
