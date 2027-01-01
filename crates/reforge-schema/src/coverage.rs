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
    /// Aggregates `unresolved_*` limitation counts across analysis, language, and active
    /// (non-`Disabled`) rule receipts without double-counting shared rule or per-language
    /// capability receipts.
    pub fn unresolved_limitation_counts(&self) -> BTreeMap<String, usize> {
        self.aggregate_limitations_inner()
            .into_iter()
            .filter(|(code, _)| code.starts_with("unresolved_"))
            .map(|(code, lim)| (code, lim.count))
            .collect()
    }

    /// Aggregates analysis-level, per-language (including capabilities), and active
    /// (non-`Disabled`) rule limitations without double-counting within a language.
    pub fn aggregate_limitations(&self) -> Vec<CoverageLimitation> {
        self.aggregate_limitations_inner().into_values().collect()
    }

    fn aggregate_limitations_inner(&self) -> BTreeMap<String, CoverageLimitation> {
        let mut by_code = BTreeMap::<String, CoverageLimitation>::new();
        merge_slice_max(&mut by_code, &self.limitations);
        merge_language_limitations(&mut by_code, &self.languages);
        for rule in self.rules.values() {
            if rule.enabled_source != RuleActivation::Disabled {
                merge_slice_max(&mut by_code, &rule.limitations);
            }
        }
        by_code
    }
}

fn merge_language_limitations(
    by_code: &mut BTreeMap<String, CoverageLimitation>,
    languages: &BTreeMap<String, LanguageCoverage>,
) {
    let mut lang_totals = BTreeMap::<String, (usize, Vec<(&str, usize)>, String)>::new();
    for (lang_name, receipt) in languages {
        let mut per_lang = BTreeMap::<String, CoverageLimitation>::new();
        merge_slice_max(&mut per_lang, &receipt.limitations);
        for cap in receipt.capabilities.values() {
            merge_slice_max(&mut per_lang, &cap.limitations);
        }
        for (code, lim) in per_lang {
            let entry = lang_totals
                .entry(code)
                .or_insert_with(|| (0, Vec::new(), lim.message));
            entry.0 = entry.0.saturating_add(lim.count);
            entry.1.push((lang_name.as_str(), lim.count));
        }
    }
    for (code, (total_count, langs, first_message)) in lang_totals {
        let message = if code == "unsupported_language" {
            let names: Vec<&str> = langs.iter().map(|(lang, _)| *lang).collect();
            format!("unsupported language(s) skipped: {}", names.join(", "))
        } else if langs.len() > 1 {
            let breakdown: Vec<String> = langs
                .iter()
                .map(|(lang, count)| format!("{lang}: {count}"))
                .collect();
            format!(
                "{total_count} `{code}` limitation(s) across {} languages ({})",
                langs.len(),
                breakdown.join(", ")
            )
        } else {
            first_message
        };
        merge_limitation(by_code, &code, total_count, &message, true);
    }
}

fn merge_slice_max(
    by_code: &mut BTreeMap<String, CoverageLimitation>,
    limitations: &[CoverageLimitation],
) {
    let mut slice_totals = BTreeMap::<&str, (usize, &str)>::new();
    for lim in limitations {
        if lim.code.is_empty() || lim.count == 0 {
            continue;
        }
        slice_totals
            .entry(lim.code.as_str())
            .and_modify(|(count, _)| *count = count.saturating_add(lim.count))
            .or_insert((lim.count, lim.message.as_str()));
    }
    for (code, (count, message)) in slice_totals {
        merge_limitation(by_code, code, count, message, false);
    }
}

fn merge_limitation(
    by_code: &mut BTreeMap<String, CoverageLimitation>,
    code: &str,
    count: usize,
    message: &str,
    prefer_on_tie: bool,
) {
    by_code
        .entry(code.to_owned())
        .and_modify(|existing| {
            if count > existing.count || (prefer_on_tie && count == existing.count) {
                existing.count = count;
                existing.message = message.to_owned();
            }
        })
        .or_insert_with(|| CoverageLimitation {
            code: code.to_owned(),
            count,
            message: message.to_owned(),
        });
}
