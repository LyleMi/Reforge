use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CandidateSite {
    pub(crate) rule: String,
    pub(crate) language: String,
    pub(crate) repository: String,
    pub(crate) candidate: bool,
    pub(crate) quiet: bool,
    #[serde(default)]
    pub(crate) detected: Option<bool>,
    pub(crate) fixture_expected: Option<bool>,
    pub(crate) unsupported_expected: bool,
    pub(crate) summary: serde_json::Value,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReviewPacket {
    pub(crate) packet_schema_version: u16,
    pub(crate) packet_digest: String,
    pub(crate) sites: Vec<PacketSite>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PacketSite {
    pub(crate) id: String,
    pub(crate) rule: String,
    pub(crate) language: String,
    pub(crate) repository_bucket: String,
    pub(crate) candidate: bool,
    pub(crate) quiet: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) detected: Option<bool>,
    pub(crate) fixture_expected: Option<bool>,
    pub(crate) unsupported_expected: bool,
    pub(crate) summary: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reviewer {
    pub(crate) reviewer_type: String,
    pub(crate) model: String,
    pub(crate) version: String,
    pub(crate) prompt_digest: String,
    pub(crate) timestamp: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LabelFile {
    pub(crate) label_schema_version: u16,
    pub(crate) packet_digest: String,
    pub(crate) reviewer: Reviewer,
    pub(crate) labels: Vec<SiteLabel>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SiteLabel {
    pub(crate) site_id: String,
    pub(crate) judgments: BTreeMap<String, bool>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CalibrationSummary {
    pub(crate) summary_schema_version: u16,
    pub(crate) validation_basis: String,
    pub(crate) packet_digest: String,
    pub(crate) corpus_digest: String,
    pub(crate) report_digest: String,
    pub(crate) reviewers: Vec<Reviewer>,
    pub(crate) groups: Vec<GroupSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GroupSummary {
    pub(crate) rule: String,
    pub(crate) language: String,
    pub(crate) candidate_sites: usize,
    pub(crate) candidate_repositories: usize,
    pub(crate) max_repository_share: f64,
    pub(crate) quiet_sites: usize,
    pub(crate) quiet_repositories: usize,
    pub(crate) fixture_recall: Rate,
    pub(crate) unsupported_coverage: Rate,
    pub(crate) dimensions: BTreeMap<String, DimensionSummary>,
    #[serde(default)]
    pub(crate) strata_dimensions: BTreeMap<String, BTreeMap<String, DimensionSummary>>,
    pub(crate) eligible_for_stable_advisory: bool,
    pub(crate) failures: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DimensionSummary {
    pub(crate) positive_rate: Rate,
    pub(crate) raw_agreement: f64,
    pub(crate) cohens_kappa: f64,
    pub(crate) gwets_ac1: f64,
    pub(crate) pabak: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rate {
    pub(crate) successes: usize,
    pub(crate) total: usize,
    pub(crate) wilson_95_lower: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct StratumThresholds {
    pub(crate) min_candidate_sites: usize,
    pub(crate) min_candidate_repositories: usize,
    pub(crate) max_repository_share: f64,
    pub(crate) min_quiet_sites: usize,
    pub(crate) min_quiet_repositories: usize,
}

impl StratumThresholds {
    pub(crate) fn for_language(language: &str) -> Self {
        match language {
            "javascript" | "typescript" => Self {
                min_candidate_sites: 40,
                min_candidate_repositories: 2,
                max_repository_share: 0.60,
                min_quiet_sites: 20,
                min_quiet_repositories: 2,
            },
            "tsx" => Self {
                min_candidate_sites: 40,
                min_candidate_repositories: 1,
                max_repository_share: 1.0,
                min_quiet_sites: 20,
                min_quiet_repositories: 1,
            },
            _ => Self {
                min_candidate_sites: 40,
                min_candidate_repositories: 5,
                max_repository_share: 0.25,
                min_quiet_sites: 20,
                min_quiet_repositories: 3,
            },
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct CorpusManifest {
    pub(crate) version: u16,
    pub(crate) frozen_at: String,
    pub(crate) report_schema: u16,
    pub(crate) collection: CollectionMetadata,
    pub(crate) strata: BTreeMap<String, StratumThresholds>,
    pub(crate) repositories: Vec<CorpusRepository>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct CollectionMetadata {
    pub(crate) clone_command: String,
    pub(crate) codebase_command: String,
    pub(crate) dataflow_command: String,
    pub(crate) combined_command: String,
    pub(crate) reports: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CorpusRepository {
    pub(crate) repository: String,
    pub(crate) language: String,
    pub(crate) commit: String,
    pub(crate) license: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct Matrix {
    pub(crate) include: Vec<CorpusRepository>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReportAudit {
    pub(crate) audit_schema_version: u16,
    pub(crate) report_schema: u16,
    pub(crate) corpus_digest: String,
    pub(crate) repository: String,
    pub(crate) revision: String,
    pub(crate) workspace_identity: String,
    pub(crate) report_digest: String,
    pub(crate) artifacts: BTreeMap<String, String>,
    pub(crate) coverage_status: BTreeMap<String, String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct PromotionVerification {
    pub(crate) verification_schema_version: u16,
    pub(crate) corpus_digest: String,
    pub(crate) audited_repositories: usize,
    pub(crate) promotion_candidates: usize,
}
