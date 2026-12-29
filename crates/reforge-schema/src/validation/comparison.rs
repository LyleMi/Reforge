use std::collections::{BTreeMap, BTreeSet};

use crate::{
    AnalysisCoverage, BaselineEntry, BaselineState, CapabilityReceipt, CoverageLimitation,
    CoverageStatus, Issue, IssueKind, LanguageCoverage, Report, RuleExecution,
};

pub(crate) fn coverage_is_downgraded(
    current: &AnalysisCoverage,
    previous: &AnalysisCoverage,
) -> bool {
    current.status.rank() < previous.status.rank()
        || limitations_increased(&current.limitations, &previous.limitations)
        || unresolved_counts_increased(current, previous)
        || previous.languages.iter().any(|(language, before)| {
            current
                .languages
                .get(language)
                .is_none_or(|after| language_is_downgraded(after, before))
        })
        || current.languages.iter().any(|(language, after)| {
            !previous.languages.contains_key(language)
                && (!after.limitations.is_empty()
                    || after
                        .capabilities
                        .values()
                        .any(|cap| !cap.limitations.is_empty()))
        })
        || previous.rules.iter().any(|(rule, before)| {
            current.rules.get(rule).is_none_or(|after| {
                after.status.rank() < before.status.rank()
                    || limitations_increased(&after.limitations, &before.limitations)
            })
        })
}

fn language_is_downgraded(current: &LanguageCoverage, previous: &LanguageCoverage) -> bool {
    current.status.rank() < previous.status.rank()
        || limitations_increased(&current.limitations, &previous.limitations)
        || previous.capabilities.iter().any(|(capability, before)| {
            current.capabilities.get(capability).is_none_or(|after| {
                after.status.rank() < before.status.rank()
                    || limitations_increased(&after.limitations, &before.limitations)
            })
        })
        || current.capabilities.iter().any(|(capability, after)| {
            !previous.capabilities.contains_key(capability) && !after.limitations.is_empty()
        })
}

fn limitation_counts(limitations: &[CoverageLimitation]) -> BTreeMap<&str, usize> {
    let mut counts = BTreeMap::new();
    for limitation in limitations {
        *counts.entry(limitation.code.as_str()).or_insert(0) += limitation.count;
    }
    counts
}

fn limitations_increased(current: &[CoverageLimitation], previous: &[CoverageLimitation]) -> bool {
    let prev_counts = limitation_counts(previous);
    limitation_counts(current)
        .into_iter()
        .any(|(code, count)| count > prev_counts.get(code).copied().unwrap_or(0))
}

fn unresolved_counts_increased(current: &AnalysisCoverage, previous: &AnalysisCoverage) -> bool {
    let prev = previous.unresolved_limitation_counts();
    current
        .unresolved_limitation_counts()
        .into_iter()
        .any(|(code, count)| count > prev.get(&code).copied().unwrap_or(0))
}

pub(crate) fn comparison_entry(
    current: &Report,
    baseline: &Report,
    issue: &Issue,
    comparable_state: BaselineState,
) -> BaselineEntry {
    let comparison = IssueComparison {
        current,
        baseline,
        issue,
    };
    match comparison.unknown_reason() {
        Some(reason) => BaselineEntry {
            state: BaselineState::Unknown,
            reason: Some(if issue.kind == IssueKind::Policy {
                format!("policy_issue:{reason}")
            } else {
                reason
            }),
        },
        None => BaselineEntry {
            state: comparable_state,
            reason: None,
        },
    }
}

struct IssueComparison<'a> {
    current: &'a Report,
    baseline: &'a Report,
    issue: &'a Issue,
}

impl IssueComparison<'_> {
    fn unknown_reason(&self) -> Option<String> {
        if self.current.provenance.scope_digest != self.baseline.provenance.scope_digest {
            return Some("scope_changed".into());
        }
        self.analysis_unknown_reason()
            .or_else(|| self.coverage_unknown_reason())
            .or_else(|| self.rule_unknown_reason())
    }

    fn analysis_unknown_reason(&self) -> Option<String> {
        let (Some(current), Some(baseline)) = (
            self.current.provenance.analyses.get(&self.issue.analysis),
            self.baseline.provenance.analyses.get(&self.issue.analysis),
        ) else {
            return Some("analysis_not_evaluated".into());
        };
        if current.config_digest != baseline.config_digest {
            return Some("analysis_config_changed".into());
        }
        if current.policy_digest != baseline.policy_digest {
            return Some("analysis_policy_changed".into());
        }
        None
    }

    fn coverage_unknown_reason(&self) -> Option<String> {
        let (Some(current), Some(baseline)) = (
            self.current.coverage.get(&self.issue.analysis),
            self.baseline.coverage.get(&self.issue.analysis),
        ) else {
            return Some("analysis_not_evaluated".into());
        };
        if !comparable_analysis_coverage(current, baseline) {
            return Some("coverage_changed".into());
        }
        if !self.issue.evidence.is_empty()
            && self.issue.evidence.iter().all(|evidence| {
                match (
                    current.rules.get(&evidence.rule),
                    baseline.rules.get(&evidence.rule),
                ) {
                    (Some(now), Some(before)) => comparable_rule_coverage(now, before),
                    _ => false,
                }
            })
        {
            return None;
        }
        if fully_observed(current)
            && fully_observed(baseline)
            && current.rules.keys().eq(baseline.rules.keys())
            && current
                .rules
                .iter()
                .all(|(rule, now)| comparable_rule_coverage(now, &baseline.rules[rule]))
        {
            return None;
        }
        Some("coverage_changed".into())
    }

    fn rule_unknown_reason(&self) -> Option<String> {
        for rule in self
            .issue
            .evidence
            .iter()
            .map(|evidence| evidence.rule.as_str())
            .collect::<BTreeSet<_>>()
        {
            let (Some(current_rule), Some(baseline_rule)) = (
                self.current.provenance.rules.get(rule),
                self.baseline.provenance.rules.get(rule),
            ) else {
                return Some(format!("rule_not_evaluated:{rule}"));
            };
            if current_rule.semantic_version != baseline_rule.semantic_version {
                return Some(format!("rule_semantics_changed:{rule}"));
            }
            if current_rule.evaluation_digest != baseline_rule.evaluation_digest {
                return Some(format!("rule_evaluation_changed:{rule}"));
            }
        }
        None
    }
}

fn comparable_analysis_status_and_limitations(
    current_status: CoverageStatus,
    current_limitations: &[CoverageLimitation],
    baseline_status: CoverageStatus,
    baseline_limitations: &[CoverageLimitation],
) -> bool {
    current_status == baseline_status
        && match current_status {
            CoverageStatus::Observed | CoverageStatus::NotApplicable => {
                current_limitations.is_empty() && baseline_limitations.is_empty()
            }
            CoverageStatus::Partial => {
                only_analysis_level_partial_limitations(current_limitations)
                    && only_analysis_level_partial_limitations(baseline_limitations)
                    && current_limitations == baseline_limitations
            }
            CoverageStatus::Unsupported => false,
        }
}

fn comparable_status_and_limitations(
    current_status: CoverageStatus,
    current_limitations: &[CoverageLimitation],
    baseline_status: CoverageStatus,
    baseline_limitations: &[CoverageLimitation],
) -> bool {
    current_status == baseline_status
        && match current_status {
            CoverageStatus::Observed | CoverageStatus::NotApplicable => {
                current_limitations.is_empty() && baseline_limitations.is_empty()
            }
            CoverageStatus::Partial => {
                only_unsupported_language_limitations(current_limitations)
                    && only_unsupported_language_limitations(baseline_limitations)
                    && current_limitations == baseline_limitations
            }
            CoverageStatus::Unsupported => false,
        }
}

fn comparable_capability_coverage(
    current: &CapabilityReceipt,
    baseline: &CapabilityReceipt,
) -> bool {
    current.status == baseline.status
        && match current.status {
            CoverageStatus::Observed | CoverageStatus::NotApplicable => {
                current.limitations.is_empty() && baseline.limitations.is_empty()
            }
            CoverageStatus::Partial => {
                only_unsupported_language_limitations(&current.limitations)
                    && only_unsupported_language_limitations(&baseline.limitations)
                    && current.limitations == baseline.limitations
            }
            CoverageStatus::Unsupported => current.limitations == baseline.limitations,
        }
}

fn comparable_language_coverage(current: &LanguageCoverage, baseline: &LanguageCoverage) -> bool {
    if current.capabilities.len() != baseline.capabilities.len()
        || !current.capabilities.iter().all(|(capability, now)| {
            baseline
                .capabilities
                .get(capability)
                .is_some_and(|before| comparable_capability_coverage(now, before))
        })
    {
        return false;
    }
    let has_static_unsupported_capability = current
        .capabilities
        .values()
        .any(|capability| capability.status == CoverageStatus::Unsupported);
    current.status == baseline.status
        && match current.status {
            CoverageStatus::Observed | CoverageStatus::NotApplicable => {
                current.limitations.is_empty() && baseline.limitations.is_empty()
            }
            CoverageStatus::Partial => {
                (current.limitations.is_empty()
                    && baseline.limitations.is_empty()
                    && has_static_unsupported_capability)
                    || (only_analysis_level_partial_limitations(&current.limitations)
                        && only_analysis_level_partial_limitations(&baseline.limitations)
                        && current.limitations == baseline.limitations)
            }
            CoverageStatus::Unsupported => {
                (current.limitations.is_empty() && baseline.limitations.is_empty())
                    || (only_unsupported_language_limitations(&current.limitations)
                        && only_unsupported_language_limitations(&baseline.limitations)
                        && current.limitations == baseline.limitations)
            }
        }
}

fn comparable_analysis_coverage(current: &AnalysisCoverage, baseline: &AnalysisCoverage) -> bool {
    if !comparable_analysis_status_and_limitations(
        current.status,
        &current.limitations,
        baseline.status,
        &baseline.limitations,
    ) {
        return false;
    }
    if !baseline.languages.iter().all(|(language, before)| {
        current
            .languages
            .get(language)
            .is_some_and(|now| comparable_language_coverage(now, before))
    }) {
        return false;
    }
    current.languages.iter().all(|(language, now)| {
        baseline.languages.contains_key(language) || fully_observed_language(now)
    })
}

fn comparable_rule_coverage(current: &RuleExecution, baseline: &RuleExecution) -> bool {
    current.enabled_source == baseline.enabled_source
        && current.maturity == baseline.maturity
        && comparable_status_and_limitations(
            current.status,
            &current.limitations,
            baseline.status,
            &baseline.limitations,
        )
}

fn only_unsupported_language_limitations(limitations: &[CoverageLimitation]) -> bool {
    !limitations.is_empty()
        && limitations
            .iter()
            .all(|limitation| limitation.code == "unsupported_language")
}

// Rules that actually parse a failing language carry `parse_failure` in their own
// `RuleExecution.limitations` and are rejected by `comparable_rule_coverage`.
// At the analysis/language aggregate level, an unchanged `parse_failure` in an
// unrelated language does not invalidate comparison for rules that do not touch it.
fn only_analysis_level_partial_limitations(limitations: &[CoverageLimitation]) -> bool {
    !limitations.is_empty()
        && limitations.iter().all(|limitation| {
            matches!(
                limitation.code.as_str(),
                "unsupported_language" | "parse_failure"
            )
        })
}

// Inventory and observation counts naturally change when code is added or
// removed. They are measurements, not changes in the configured scan scope.
fn fully_observed(coverage: &AnalysisCoverage) -> bool {
    coverage.status == CoverageStatus::Observed
        && coverage.limitations.is_empty()
        && coverage.languages.values().all(fully_observed_language)
        && coverage.rules.values().all(|rule| {
            matches!(
                rule.status,
                CoverageStatus::Observed | CoverageStatus::NotApplicable
            ) && rule.limitations.is_empty()
        })
}

fn fully_observed_language(language: &LanguageCoverage) -> bool {
    language.status == CoverageStatus::Observed
        && language.limitations.is_empty()
        && language.capabilities.values().all(|capability| {
            matches!(
                capability.status,
                CoverageStatus::Observed | CoverageStatus::NotApplicable
            ) && capability.limitations.is_empty()
        })
}
