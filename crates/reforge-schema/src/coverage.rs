use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub const LIMITATION_UNSUPPORTED_LANGUAGE: &str = "unsupported_language";
pub const LIMITATION_PARSE_FAILURE: &str = "parse_failure";
pub const LIMITATION_POLICY_NOT_CONFIGURED: &str = "policy_not_configured";
pub const LIMITATION_SOURCE_READ_FAILURE: &str = "source_read_failure";

#[derive(Debug, Clone, Copy)]
pub(crate) struct ReceiptRef<'a> {
    pub status: CoverageStatus,
    pub limitations: &'a [CoverageLimitation],
}

impl ReceiptRef<'_> {
    pub(crate) fn is_degraded(self) -> bool {
        self.status.is_degraded() || !self.limitations.is_empty()
    }
}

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

    pub const fn is_degraded(self) -> bool {
        matches!(self, Self::Partial | Self::Unsupported)
    }

    const fn rank(self) -> u8 {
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

impl LanguageCoverage {
    pub(crate) fn as_receipt(&self) -> ReceiptRef<'_> {
        ReceiptRef {
            status: self.status,
            limitations: &self.limitations,
        }
    }

    pub(crate) fn is_degraded(&self) -> bool {
        self.as_receipt().is_degraded()
            || self
                .capabilities
                .values()
                .any(|cap| cap.as_receipt().is_degraded())
    }

    pub(crate) fn has_degraded_capability_status(&self) -> bool {
        self.capabilities
            .values()
            .any(|cap| cap.status.is_degraded())
    }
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

impl CapabilityReceipt {
    pub(crate) fn as_receipt(&self) -> ReceiptRef<'_> {
        ReceiptRef {
            status: self.status,
            limitations: &self.limitations,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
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

impl RuleExecution {
    pub const fn is_active(&self) -> bool {
        self.enabled_source.is_active()
    }

    pub(crate) fn as_receipt(&self) -> ReceiptRef<'_> {
        ReceiptRef {
            status: self.status,
            limitations: &self.limitations,
        }
    }

    /// Returns whether this rule's coverage receipt satisfies strict gate completeness
    /// (`Observed` or `NotApplicable` with no limitations, or `Partial` solely due to
    /// `unsupported_language`).
    pub fn has_complete_gate_coverage(&self) -> bool {
        match self.status {
            CoverageStatus::Observed | CoverageStatus::NotApplicable => self.limitations.is_empty(),
            CoverageStatus::Partial => {
                !self.limitations.is_empty()
                    && self
                        .limitations
                        .iter()
                        .all(|limitation| limitation.code == LIMITATION_UNSUPPORTED_LANGUAGE)
            }
            CoverageStatus::Unsupported => false,
        }
    }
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

    pub const fn is_active(self) -> bool {
        !matches!(self, Self::Disabled)
    }
}

impl std::fmt::Display for RuleActivation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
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
    pub(crate) fn as_receipt(&self) -> ReceiptRef<'_> {
        ReceiptRef {
            status: self.status,
            limitations: &self.limitations,
        }
    }

    pub fn has_degraded_child_status(&self) -> bool {
        self.languages
            .values()
            .any(|lang| lang.status.is_degraded() || lang.has_degraded_capability_status())
            || self
                .rules
                .values()
                .any(|rule| rule.is_active() && rule.status.is_degraded())
    }

    /// Aggregates `unresolved_*` limitation counts across analysis, language, and active
    /// (non-`Disabled`) rule receipts without double-counting shared rule or per-language
    /// capability receipts.
    pub fn unresolved_limitation_counts(&self) -> BTreeMap<String, usize> {
        self.aggregate_limitations_inner(false)
            .into_iter()
            .filter(|(code, _)| code.starts_with("unresolved_"))
            .map(|(code, (count, _))| (code.to_owned(), count))
            .collect()
    }

    /// Aggregates analysis-level, per-language (including capabilities), and active
    /// (non-`Disabled`) rule limitations without double-counting within a language.
    pub fn aggregate_limitations(&self) -> Vec<CoverageLimitation> {
        self.aggregate_limitations_inner(true)
            .into_iter()
            .map(|(code, (count, message))| CoverageLimitation {
                code: code.to_owned(),
                count,
                message: message.into_owned(),
            })
            .collect()
    }

    fn aggregate_limitations_inner(
        &self,
        format_messages: bool,
    ) -> BTreeMap<&str, (usize, Cow<'_, str>)> {
        let mut by_code = BTreeMap::<&str, (usize, Cow<'_, str>)>::new();
        merge_slice_max(&mut by_code, &self.limitations);
        merge_language_limitations(&mut by_code, &self.languages, format_messages);
        for rule in self.rules.values() {
            if rule.is_active() {
                merge_slice_max(&mut by_code, &rule.limitations);
            }
        }
        by_code
    }
}

fn merge_language_limitations<'a>(
    by_code: &mut BTreeMap<&'a str, (usize, Cow<'a, str>)>,
    languages: &'a BTreeMap<String, LanguageCoverage>,
    format_messages: bool,
) {
    let mut lang_totals = BTreeMap::<&'a str, (usize, Vec<(&'a str, usize)>, Cow<'a, str>)>::new();
    for (lang_name, receipt) in languages {
        let mut per_lang = BTreeMap::<&'a str, (usize, Cow<'a, str>)>::new();
        merge_slice_max(&mut per_lang, &receipt.limitations);
        for cap in receipt.capabilities.values() {
            merge_slice_max(&mut per_lang, &cap.limitations);
        }
        for (code, (count, message)) in per_lang {
            let entry = lang_totals
                .entry(code)
                .or_insert_with(|| (0, Vec::new(), message));
            entry.0 = entry.0.saturating_add(count);
            entry.1.push((lang_name.as_str(), count));
        }
    }
    for (code, (total_count, langs, first_message)) in lang_totals {
        let message = if !format_messages {
            Cow::Borrowed("")
        } else if code == LIMITATION_UNSUPPORTED_LANGUAGE {
            let names: Vec<&str> = langs.iter().map(|(lang, _)| *lang).collect();
            Cow::Owned(format!(
                "unsupported language(s) skipped: {}",
                names.join(", ")
            ))
        } else if langs.len() > 1 {
            let breakdown: Vec<String> = langs
                .iter()
                .map(|(lang, count)| format!("{lang}: {count}"))
                .collect();
            Cow::Owned(format!(
                "{total_count} `{code}` limitation(s) across {} languages ({})",
                langs.len(),
                breakdown.join(", ")
            ))
        } else {
            first_message
        };
        merge_limitation(by_code, code, total_count, message, true);
    }
}

pub(crate) fn sum_slice_limitations(
    limitations: &[CoverageLimitation],
) -> BTreeMap<&str, (usize, &str)> {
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
    slice_totals
}

fn merge_slice_max<'a>(
    by_code: &mut BTreeMap<&'a str, (usize, Cow<'a, str>)>,
    limitations: &'a [CoverageLimitation],
) {
    for (code, (count, message)) in sum_slice_limitations(limitations) {
        merge_limitation(by_code, code, count, Cow::Borrowed(message), false);
    }
}

fn merge_limitation<'a>(
    by_code: &mut BTreeMap<&'a str, (usize, Cow<'a, str>)>,
    code: &'a str,
    count: usize,
    message: Cow<'a, str>,
    prefer_on_tie: bool,
) {
    by_code
        .entry(code)
        .and_modify(|(existing_count, existing_msg)| {
            if count > *existing_count || (prefer_on_tie && count == *existing_count) {
                *existing_count = count;
                *existing_msg = message.clone();
            }
        })
        .or_insert((count, message));
}
