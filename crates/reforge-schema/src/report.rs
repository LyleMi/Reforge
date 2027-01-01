use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    AnalysisCoverage, BaselineComparison, BaselineEntry, BaselineState, Issue,
    REPORT_SCHEMA_VERSION, ReportProvenance, RuleExecution,
};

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

impl SuppressionSummary {
    pub fn is_empty(&self) -> bool {
        self.evidence_count == 0
            && self.by_rule.is_empty()
            && self.unused_config_suppressions.is_empty()
    }

    pub fn sorted_unused_config_suppressions(&self) -> Vec<&str> {
        let mut unused = self
            .unused_config_suppressions
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        unused.sort_unstable();
        unused
    }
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
    pub(crate) fn from_contents(
        coverage: &BTreeMap<String, AnalysisCoverage>,
        issues: &[Issue],
    ) -> Self {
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

    pub fn baseline_entry(&self, issue_id: &str) -> Option<&BaselineEntry> {
        self.baseline_comparison
            .as_ref()
            .and_then(|comparison| comparison.issues.get(issue_id))
    }

    pub fn rule_execution(&self, rule: &str) -> Option<(&str, &RuleExecution)> {
        self.coverage
            .iter()
            .find_map(|(analysis, cov)| cov.rules.get(rule).map(|exec| (analysis.as_str(), exec)))
    }

    pub fn unknown_baseline_reason(&self, issue_id: &str) -> Option<&str> {
        match self.baseline_entry(issue_id) {
            Some(entry) if entry.state == BaselineState::Unknown => Some(entry.unknown_reason()),
            None => Some("missing_baseline_comparison"),
            Some(_) => None,
        }
    }

    pub fn non_present_baseline_entries(&self) -> (Vec<&str>, Vec<(&str, &BaselineEntry)>) {
        let Some(comparison) = &self.baseline_comparison else {
            return (Vec::new(), Vec::new());
        };
        let present: BTreeSet<&str> = self.issues.iter().map(|i| i.id.as_str()).collect();
        let (mut absent, mut unknown) = (Vec::new(), Vec::new());
        for (id, entry) in &comparison.issues {
            if present.contains(id.as_str()) {
                continue;
            }
            match entry.state {
                BaselineState::Absent => absent.push(id.as_str()),
                BaselineState::Unknown => unknown.push((id.as_str(), entry)),
                _ => {}
            }
        }
        (absent, unknown)
    }
}
