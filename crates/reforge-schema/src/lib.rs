//! Stable, producer-neutral contracts shared by every Reforge tool.

mod baseline;
mod comparison;
mod coverage;
mod fingerprint;
mod issue;
mod loading;
mod path;
mod report;
mod validation;

pub use baseline::{
    AnalysisProvenance, BaselineComparison, BaselineEntry, BaselineState, ReportProvenance,
    RuleProvenance,
};
pub use coverage::{
    AnalysisCoverage, CapabilityReceipt, CoverageLimitation, CoverageObservation, CoverageStatus,
    LIMITATION_PARSE_FAILURE, LIMITATION_POLICY_NOT_CONFIGURED, LIMITATION_SOURCE_READ_FAILURE,
    LIMITATION_UNSUPPORTED_LANGUAGE, LanguageCoverage, RuleActivation, RuleExecution, RuleMaturity,
};
pub use fingerprint::{content_fingerprint, evidence_id, issue_id, normalize_zero};
pub use issue::{
    EntityRef, Evidence, Issue, IssueInput, IssueKind, Location, Measurement, Subject,
    ThresholdComparison,
};
pub use loading::{load_report, load_report_str};
pub use path::{
    canonical_path, is_unc_path, is_windows_drive_absolute, is_windows_drive_prefix,
    normalize_slashes, strip_windows_verbatim_prefix,
};
pub use report::{Producer, Report, ReportInput, ReportSummary, SuppressionSummary, Target};

#[cfg(test)]
pub(crate) use fingerprint::stable_id;
pub(crate) use loading::check_schema_version;

pub const REPORT_SCHEMA_VERSION: u16 = 28;
pub const IDENTITY_SCHEME: &str = "reforge-identity-v7";
pub const ANALYSIS_CODEBASE: &str = "codebase";

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod validation_tests;
