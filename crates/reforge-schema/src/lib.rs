//! Stable, producer-neutral contracts shared by every Reforge tool.

mod baseline;
mod coverage;
mod fingerprint;
mod issue;
mod report;
mod validation;

pub use baseline::{
    AnalysisProvenance, BaselineComparison, BaselineEntry, BaselineState, ReportProvenance,
    RuleProvenance,
};
pub use coverage::{
    AnalysisCoverage, CapabilityReceipt, CoverageLimitation, CoverageObservation, CoverageStatus,
    LanguageCoverage, RuleActivation, RuleExecution,
};
pub use fingerprint::{content_fingerprint, evidence_id, issue_id};
pub use issue::{
    EntityRef, Evidence, FlowEndpoint, FlowResolution, FlowStep, FlowWitness, Issue, IssueInput,
    IssueKind, Location, Measurement, Subject,
};
pub use report::{
    Producer, Report, ReportInput, ReportSummary, SuppressionSummary, Target, default_provenance,
};

pub(crate) use fingerprint::{canonical_path, stable_id};
pub(crate) use validation::{
    comparison_entry, coverage_is_downgraded, validate_baseline_comparison, validate_coverage,
    validate_issues, validate_namespace, validate_provenance, validate_rule_provenance,
    validate_suppression,
};

pub const REPORT_SCHEMA_VERSION: u16 = 27;
pub const IDENTITY_SCHEME: &str = "reforge-identity-v7";
pub const ANALYSIS_CODEBASE: &str = "codebase";
pub const ANALYSIS_DATAFLOW: &str = "dataflow";
pub const ANALYSIS_UNITY: &str = "unity";

#[cfg(test)]
mod tests;
#[cfg(test)]
mod validation_tests;
