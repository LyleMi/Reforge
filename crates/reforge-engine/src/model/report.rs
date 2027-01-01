use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::execution::ThresholdField;

use super::{DetectedEvidence, ParseFailure, Rule, SourceFailure};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RunStats {
    pub source_files_discovered: usize,
    pub source_files_analyzed: usize,
    pub directories_scanned: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRawMetric {
    pub path: String,
    pub loc: usize,
    pub imports: usize,
    pub public_items: usize,
    pub is_test: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectoryRawMetric {
    pub path: String,
    pub source_files: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionRawMetric {
    pub path: String,
    pub name: String,
    pub line: usize,
    pub loc: usize,
    pub complexity: usize,
    pub nesting_depth: usize,
    pub parameter_count: usize,
    pub is_test: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeRawMetric {
    pub path: String,
    pub name: String,
    pub line: usize,
    pub loc: usize,
    pub member_count: usize,
    pub is_test: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RawMetrics {
    pub directories: Vec<DirectoryRawMetric>,
    pub files: Vec<FileRawMetric>,
    pub functions: Vec<FunctionRawMetric>,
    pub types: Vec<TypeRawMetric>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DependencyGraphSnapshot {
    pub nodes: Vec<String>,
    pub edges: Vec<DependencyGraphEdge>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyGraphEdge {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnusedConfigSuppression {
    pub rule: Rule,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SuppressionSummary {
    pub suppressed_count: usize,
    pub suppressed_by_kind: BTreeMap<Rule, usize>,
    pub unused_config_suppressions: Vec<UnusedConfigSuppression>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RuleConfigBinding {
    #[default]
    None,
    Architecture,
    DuplicateFile,
    Thresholds(&'static [ThresholdField]),
}

pub use reforge_schema::RuleMaturity;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleLanguageCapability {
    pub maturity: RuleMaturity,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueFamily {
    FunctionReadability,
    ImplementationDuplication,
    DependencyTopology,
    BoundaryIntegrity,
    ResponsibilityDecomposition,
}

impl SuppressionSummary {
    pub fn record(&mut self, detection: &DetectedEvidence) {
        self.suppressed_count += 1;
        *self.suppressed_by_kind.entry(detection.kind).or_insert(0) += 1;
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunResult {
    pub ignore_policy_digest: String,
    pub source_revision: Option<String>,
    pub stats: RunStats,
    pub raw_metrics: RawMetrics,
    pub suppression_summary: SuppressionSummary,
    pub parse_failures: Vec<ParseFailure>,
    pub source_failures: Vec<SourceFailure>,
    pub rule_execution: BTreeMap<Rule, reforge_schema::RuleExecution>,
    pub detected_evidence: Vec<DetectedEvidence>,
}
