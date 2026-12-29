use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverageStatus {
    Observed,
    Partial,
    Unsupported,
    NotApplicable,
}

impl PartialOrd for CoverageStatus {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CoverageStatus {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.rank().cmp(&other.rank())
    }
}

impl CoverageStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Observed => "observed",
            Self::Partial => "partial",
            Self::Unsupported => "unsupported",
            Self::NotApplicable => "not_applicable",
        }
    }

    pub fn is_observable(self) -> bool {
        matches!(self, Self::Observed | Self::Partial)
    }

    pub fn rank(self) -> u8 {
        match self {
            Self::Observed => 3,
            Self::Partial => 2,
            Self::NotApplicable => 1,
            Self::Unsupported => 0,
        }
    }
}

impl std::fmt::Display for CoverageStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LanguageCoverage {
    pub status: CoverageStatus,
    pub files: usize,
    pub functions: usize,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub capabilities: BTreeMap<String, CapabilityReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limitations: Vec<CoverageLimitation>,
}

impl Default for LanguageCoverage {
    fn default() -> Self {
        Self {
            status: CoverageStatus::Observed,
            files: 0,
            functions: 0,
            capabilities: BTreeMap::new(),
            limitations: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityReceipt {
    pub status: CoverageStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limitations: Vec<CoverageLimitation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoverageObservation {
    pub name: String,
    pub count: usize,
    pub unit: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleMaturity {
    Preview,
    Stable,
}

impl RuleMaturity {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Preview => "preview",
            Self::Stable => "stable",
        }
    }
}

impl std::fmt::Display for RuleMaturity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleExecution {
    pub status: CoverageStatus,
    pub maturity: RuleMaturity,
    pub enabled_source: RuleActivation,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub observations: Vec<CoverageObservation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limitations: Vec<CoverageLimitation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleActivation {
    Default,
    Enable,
    Enforce,
    Disabled,
    Internal,
}

impl RuleActivation {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Enable => "enable",
            Self::Enforce => "enforce",
            Self::Disabled => "disabled",
            Self::Internal => "internal",
        }
    }
}

impl std::fmt::Display for RuleActivation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoverageLimitation {
    pub code: String,
    pub count: usize,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnalysisCoverage {
    pub status: CoverageStatus,
    pub scanned_files: usize,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub languages: BTreeMap<String, LanguageCoverage>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rules: BTreeMap<String, RuleExecution>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limitations: Vec<CoverageLimitation>,
}

impl AnalysisCoverage {
    /// Aggregates `unresolved_*` limitation counts without double-counting shared rule
    /// or per-language capability receipts.
    pub fn unresolved_limitation_counts(&self) -> BTreeMap<String, usize> {
        let mut totals = BTreeMap::<String, usize>::new();
        merge_unresolved_slice(&mut totals, &self.limitations);
        for rule in self.rules.values() {
            merge_unresolved_slice(&mut totals, &rule.limitations);
        }
        for (code, count) in sum_language_unresolved_counts(&self.languages) {
            merge_max(&mut totals, code, count);
        }
        totals
    }
}

fn sum_language_unresolved_counts(
    languages: &BTreeMap<String, LanguageCoverage>,
) -> BTreeMap<String, usize> {
    let mut lang_sums = BTreeMap::<String, usize>::new();
    for lang in languages.values() {
        let mut per_lang = BTreeMap::<String, usize>::new();
        merge_unresolved_slice(&mut per_lang, &lang.limitations);
        for cap in lang.capabilities.values() {
            merge_unresolved_slice(&mut per_lang, &cap.limitations);
        }
        for (code, count) in per_lang {
            let entry = lang_sums.entry(code).or_insert(0);
            *entry = entry.saturating_add(count);
        }
    }
    lang_sums
}

fn merge_unresolved_slice(map: &mut BTreeMap<String, usize>, limitations: &[CoverageLimitation]) {
    for lim in limitations {
        if lim.code.starts_with("unresolved_") && lim.count > 0 {
            merge_max(map, lim.code.clone(), lim.count);
        }
    }
}

fn merge_max(map: &mut BTreeMap<String, usize>, code: String, count: usize) {
    map.entry(code)
        .and_modify(|existing| *existing = (*existing).max(count))
        .or_insert(count);
}
