//! Stable, producer-neutral contracts shared by every Reforge tool.

mod baseline;
mod coverage;
mod fingerprint;
mod issue;
mod loading;
mod report;
mod validation;

pub use baseline::{
    AnalysisProvenance, BaselineComparison, BaselineEntry, BaselineState, ReportProvenance,
    RuleProvenance,
};
pub use coverage::{
    AnalysisCoverage, CapabilityReceipt, CoverageLimitation, CoverageObservation, CoverageStatus,
    LanguageCoverage, RuleActivation, RuleExecution, RuleMaturity,
};
pub use fingerprint::{content_fingerprint, evidence_id, issue_id};
pub use issue::{
    EntityRef, Evidence, FlowEndpoint, FlowResolution, FlowStep, FlowWitness, Issue, IssueInput,
    IssueKind, Location, Measurement, Subject,
};
pub use loading::{load_report, load_report_str};
pub use report::{Producer, Report, ReportInput, ReportSummary, SuppressionSummary, Target};

pub(crate) use fingerprint::canonical_path;
#[cfg(test)]
pub(crate) use fingerprint::stable_id;
#[cfg(test)]
pub(crate) use report::default_provenance;
pub(crate) use validation::{
    comparison_entry, coverage_is_downgraded, validate_baseline_comparison, validate_coverage,
    validate_issues, validate_namespace, validate_provenance, validate_rule_provenance,
    validate_suppression,
};

pub const REPORT_SCHEMA_VERSION: u16 = 28;
pub const IDENTITY_SCHEME: &str = "reforge-identity-v7";
pub const ANALYSIS_CODEBASE: &str = "codebase";
pub const ANALYSIS_DATAFLOW: &str = "dataflow";

#[cfg(test)]
mod tests;
#[cfg(test)]
mod validation_tests;
