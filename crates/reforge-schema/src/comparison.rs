use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, bail};

use crate::baseline::POLICY_ISSUE_REASON_PREFIX;
use crate::coverage::{
    LIMITATION_PARSE_FAILURE, LIMITATION_POLICY_NOT_CONFIGURED, LIMITATION_UNSUPPORTED_LANGUAGE,
    ReceiptRef, sum_slice_limitations,
};
use crate::{
    AnalysisCoverage, AnalysisProvenance, BaselineComparison, BaselineEntry, BaselineState,
    CoverageLimitation, CoverageStatus, Issue, IssueKind, LanguageCoverage, Report, RuleExecution,
};

impl Report {
    pub fn validate_baseline(&self, baseline: &Self) -> Result<()> {
        for (label, current, previous) in [
            ("producer", &self.producer.name, &baseline.producer.name),
            (
                "identity scheme",
                &self.provenance.identity_scheme,
                &baseline.provenance.identity_scheme,
            ),
            (
                "workspace",
                &self.target.workspace_identity,
                &baseline.target.workspace_identity,
            ),
        ] {
            if current != previous {
                bail!("baseline {label} does not match the current report");
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn coverage_downgrades(&self, baseline: &Self) -> Vec<String> {
        baseline
            .coverage
            .iter()
            .filter_map(|(analysis, previous)| {
                let downgraded = self
                    .coverage
                    .get(analysis)
                    .is_none_or(|current| coverage_is_downgraded(current, previous));
                downgraded.then(|| analysis.clone())
            })
            .collect()
    }

    pub fn baseline_comparability_unknowns(&self, baseline: &Self) -> Vec<(String, String)> {
        let mut unknowns = BTreeSet::<(String, String)>::new();
        if self.provenance.scope_digest != baseline.provenance.scope_digest {
            unknowns.insert(("provenance:scope".into(), "scope_changed".into()));
        }
        let analyses: BTreeSet<&str> = self
            .provenance
            .analyses
            .keys()
            .chain(baseline.provenance.analyses.keys())
            .chain(self.coverage.keys())
            .chain(baseline.coverage.keys())
            .map(String::as_str)
            .collect();
        for analysis in analyses {
            let (Some(now_prov), Some(prev_prov)) = (
                self.provenance.analyses.get(analysis),
                baseline.provenance.analyses.get(analysis),
            ) else {
                unknowns.insert((
                    format!("provenance:{analysis}"),
                    "analysis_not_evaluated".into(),
                ));
                continue;
            };
            match (self.coverage.get(analysis), baseline.coverage.get(analysis)) {
                (None, None) => {
                    check_analysis_digests(&mut unknowns, analysis, now_prov, prev_prov)
                }
                (Some(now_cov), Some(prev_cov)) => {
                    let active_rules: BTreeSet<&str> = now_cov
                        .rules
                        .iter()
                        .chain(prev_cov.rules.iter())
                        .filter(|(_, exec)| exec.is_active())
                        .map(|(rule, _)| rule.as_str())
                        .collect();
                    if active_rules.is_empty() {
                        check_analysis_digests(&mut unknowns, analysis, now_prov, prev_prov);
                    }
                    for rule in active_rules {
                        let reason = rule_provenance_unknown(self, baseline, rule).or_else(|| {
                            (!rule_coverage_matches(now_cov, prev_cov, rule))
                                .then(|| "coverage_changed".to_string())
                        });
                        if let Some(reason) = reason {
                            unknowns.insert((format!("provenance:{rule}"), reason));
                        }
                    }
                    if !comparable_analysis_coverage(now_cov, prev_cov)
                        || coverage_is_downgraded(now_cov, prev_cov)
                    {
                        unknowns
                            .insert((format!("coverage:{analysis}"), "coverage_changed".into()));
                    }
                }
                _ => {
                    unknowns.insert((
                        format!("provenance:{analysis}"),
                        "analysis_not_evaluated".into(),
                    ));
                }
            }
        }
        unknowns.into_iter().collect()
    }

    pub fn compare_to(&self, baseline: &Self) -> Result<BaselineComparison> {
        self.validate_baseline(baseline)?;
        let mut previous = baseline
            .issues
            .iter()
            .map(|issue| (issue.id.as_str(), issue))
            .collect::<BTreeMap<_, _>>();
        let mut issues = BTreeMap::new();
        for after in &self.issues {
            let (previous_issue, state) = match previous.remove(after.id.as_str()) {
                Some(before) if after.content_fingerprint == before.content_fingerprint => {
                    (Some(before), BaselineState::Unchanged)
                }
                Some(before) => (Some(before), BaselineState::Updated),
                None => (None, BaselineState::New),
            };
            issues.insert(
                after.id.clone(),
                comparison_entry(self, baseline, after, previous_issue, state),
            );
        }
        for (id, before) in previous {
            issues.insert(
                id.to_owned(),
                comparison_entry(self, baseline, before, None, BaselineState::Absent),
            );
        }
        Ok(BaselineComparison { issues })
    }
}

fn coverage_is_downgraded(current: &AnalysisCoverage, previous: &AnalysisCoverage) -> bool {
    receipt_is_downgraded(current.as_receipt(), previous.as_receipt())
        || previous.languages.iter().any(|(language, before)| {
            match current.languages.get(language) {
                Some(after) => language_is_downgraded(after, before),
                None => language_reporting_dropped(current),
            }
        })
        || current.languages.iter().any(|(language, after)| {
            !previous.languages.contains_key(language) && after.is_degraded()
        })
        || previous.rules.iter().any(|(rule, before)| {
            if !before.is_active() {
                current
                    .rules
                    .get(rule)
                    .is_some_and(rule_is_active_and_degraded)
            } else {
                current.rules.get(rule).is_none_or(|after| {
                    !after.is_active()
                        || receipt_is_downgraded(after.as_receipt(), before.as_receipt())
                })
            }
        })
        || current.rules.iter().any(|(rule, after)| {
            !previous.rules.contains_key(rule) && rule_is_active_and_degraded(after)
        })
}

fn status_downgraded(current: CoverageStatus, previous: CoverageStatus) -> bool {
    current < previous || (previous == CoverageStatus::NotApplicable && current.is_degraded())
}

fn receipt_is_downgraded(current: ReceiptRef<'_>, previous: ReceiptRef<'_>) -> bool {
    status_downgraded(current.status, previous.status)
        || limitations_increased(current.limitations, previous.limitations)
}

fn language_reporting_dropped(current: &AnalysisCoverage) -> bool {
    current.scanned_files > 0 && current.languages.is_empty()
}

fn language_is_downgraded(current: &LanguageCoverage, previous: &LanguageCoverage) -> bool {
    receipt_is_downgraded(current.as_receipt(), previous.as_receipt())
        || previous.capabilities.iter().any(|(capability, before)| {
            current
                .capabilities
                .get(capability)
                .is_none_or(|after| receipt_is_downgraded(after.as_receipt(), before.as_receipt()))
        })
        || current.capabilities.iter().any(|(capability, after)| {
            !previous.capabilities.contains_key(capability) && after.as_receipt().is_degraded()
        })
}

fn rule_is_active_and_degraded(rule: &RuleExecution) -> bool {
    rule.is_active() && rule.as_receipt().is_degraded()
}

fn limitation_counts(limitations: &[CoverageLimitation]) -> BTreeMap<&str, usize> {
    sum_slice_limitations(limitations)
        .into_iter()
        .map(|(code, (count, _))| (code, count))
        .collect()
}

fn limitations_increased(current: &[CoverageLimitation], previous: &[CoverageLimitation]) -> bool {
    let prev_counts = limitation_counts(previous);
    limitation_counts(current).into_iter().any(|(code, count)| {
        let prev = prev_counts.get(code).copied().unwrap_or(0);
        if code == LIMITATION_UNSUPPORTED_LANGUAGE {
            prev == 0 && count > 0
        } else {
            count > prev
        }
    })
}

fn rule_provenance_unknown(current: &Report, baseline: &Report, rule: &str) -> Option<String> {
    let (Some(now), Some(before)) = (
        current.provenance.rules.get(rule),
        baseline.provenance.rules.get(rule),
    ) else {
        return Some(format!("rule_not_evaluated:{rule}"));
    };
    if now.semantic_version != before.semantic_version {
        Some(format!("rule_semantics_changed:{rule}"))
    } else if now.evaluation_digest != before.evaluation_digest {
        Some(format!("rule_evaluation_changed:{rule}"))
    } else {
        None
    }
}

fn check_analysis_digests(
    unknowns: &mut BTreeSet<(String, String)>,
    analysis: &str,
    now: &AnalysisProvenance,
    prev: &AnalysisProvenance,
) {
    let reason = if now.config_digest != prev.config_digest {
        Some("analysis_config_changed")
    } else if now.policy_digest != prev.policy_digest {
        Some("analysis_policy_changed")
    } else {
        None
    };
    if let Some(reason) = reason {
        unknowns.insert((format!("provenance:{analysis}"), reason.into()));
    }
}

fn comparison_entry(
    current: &Report,
    baseline: &Report,
    issue: &Issue,
    previous_issue: Option<&Issue>,
    comparable_state: BaselineState,
) -> BaselineEntry {
    let is_policy = issue.kind == IssueKind::Policy
        || previous_issue.is_some_and(|prev| prev.kind == IssueKind::Policy);
    match issue_unknown_reason(current, baseline, issue, previous_issue) {
        Some(reason) => BaselineEntry {
            state: BaselineState::Unknown,
            reason: Some(if is_policy {
                format!("{POLICY_ISSUE_REASON_PREFIX}{reason}")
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

fn issue_unknown_reason(
    current: &Report,
    baseline: &Report,
    issue: &Issue,
    previous_issue: Option<&Issue>,
) -> Option<String> {
    if current.provenance.scope_digest != baseline.provenance.scope_digest {
        return Some("scope_changed".into());
    }
    if previous_issue.is_some_and(|prev| prev.analysis != issue.analysis) {
        return Some("analysis_changed".into());
    }
    if !current.provenance.analyses.contains_key(&issue.analysis)
        || !baseline.provenance.analyses.contains_key(&issue.analysis)
    {
        return Some("analysis_not_evaluated".into());
    }
    let relevant_rules: BTreeSet<&str> = issue
        .evidence
        .iter()
        .chain(previous_issue.into_iter().flat_map(|prev| &prev.evidence))
        .map(|ev| ev.rule.as_str())
        .collect();
    if let Some(reason) = relevant_rules
        .iter()
        .find_map(|rule| rule_provenance_unknown(current, baseline, rule))
    {
        return Some(reason);
    }
    let (Some(now_cov), Some(base_cov)) = (
        current.coverage.get(&issue.analysis),
        baseline.coverage.get(&issue.analysis),
    ) else {
        return Some("analysis_not_evaluated".into());
    };
    let comparable = comparable_analysis_coverage(now_cov, base_cov)
        && !relevant_rules.is_empty()
        && relevant_rules
            .iter()
            .all(|rule| rule_coverage_matches(now_cov, base_cov, rule));
    (!comparable).then(|| "coverage_changed".into())
}

fn rule_coverage_matches(
    current: &AnalysisCoverage,
    baseline: &AnalysisCoverage,
    rule: &str,
) -> bool {
    matches!(
        (current.rules.get(rule), baseline.rules.get(rule)),
        (Some(now), Some(before)) if comparable_rule_coverage(now, before)
    )
}

fn comparable_limitations(
    current: &[CoverageLimitation],
    baseline: &[CoverageLimitation],
    allow_code: impl Fn(&str) -> bool,
) -> bool {
    !current.is_empty()
        && current.iter().all(|l| allow_code(&l.code))
        && limitation_counts(current) == limitation_counts(baseline)
}

#[derive(Clone, Copy)]
struct ReceiptComparabilityPolicy {
    partial_explained: Option<bool>,
    allow_unsupported: Option<fn(&str) -> bool>,
}

fn comparable_receipt(
    current: ReceiptRef<'_>,
    baseline: ReceiptRef<'_>,
    policy: ReceiptComparabilityPolicy,
) -> bool {
    if current.status != baseline.status {
        return false;
    }
    let both_empty = current.limitations.is_empty() && baseline.limitations.is_empty();
    match current.status {
        CoverageStatus::Observed => both_empty,
        CoverageStatus::NotApplicable => {
            both_empty
                || comparable_limitations(current.limitations, baseline.limitations, |c| {
                    c == LIMITATION_POLICY_NOT_CONFIGURED
                })
        }
        CoverageStatus::Partial => match policy.partial_explained {
            None => comparable_limitations(current.limitations, baseline.limitations, |c| {
                c == LIMITATION_UNSUPPORTED_LANGUAGE
            }),
            Some(explained) => {
                // Rules parsing a failing language record `parse_failure` on their own receipt and
                // are rejected above; an unchanged failure in an unrelated language does not block
                // comparison for unaffected rules.
                (both_empty && explained)
                    || comparable_limitations(current.limitations, baseline.limitations, |c| {
                        matches!(
                            c,
                            LIMITATION_UNSUPPORTED_LANGUAGE | LIMITATION_PARSE_FAILURE
                        )
                    })
            }
        },
        CoverageStatus::Unsupported => policy.allow_unsupported.is_some_and(|allow| {
            both_empty || comparable_limitations(current.limitations, baseline.limitations, allow)
        }),
    }
}

fn comparable_language_coverage(current: &LanguageCoverage, baseline: &LanguageCoverage) -> bool {
    let caps_ok = current.capabilities.len() == baseline.capabilities.len()
        && current.capabilities.iter().all(|(cap, now)| {
            baseline.capabilities.get(cap).is_some_and(|before| {
                comparable_receipt(
                    now.as_receipt(),
                    before.as_receipt(),
                    ReceiptComparabilityPolicy {
                        partial_explained: None,
                        allow_unsupported: Some(|c| {
                            c.starts_with("unsupported_") || c.ends_with("_unsupported")
                        }),
                    },
                )
            })
        });
    if !caps_ok {
        return false;
    }
    comparable_receipt(
        current.as_receipt(),
        baseline.as_receipt(),
        ReceiptComparabilityPolicy {
            partial_explained: Some(current.has_degraded_capability_status()),
            allow_unsupported: Some(|c| c == LIMITATION_UNSUPPORTED_LANGUAGE),
        },
    )
}

fn comparable_analysis_coverage(current: &AnalysisCoverage, baseline: &AnalysisCoverage) -> bool {
    if !comparable_receipt(
        current.as_receipt(),
        baseline.as_receipt(),
        ReceiptComparabilityPolicy {
            partial_explained: Some(
                current.has_degraded_child_status() && baseline.has_degraded_child_status(),
            ),
            allow_unsupported: None,
        },
    ) {
        return false;
    }
    baseline
        .languages
        .iter()
        .all(|(lang, before)| match current.languages.get(lang) {
            Some(now) => comparable_language_coverage(now, before),
            None => !language_reporting_dropped(current) && !before.is_degraded(),
        })
        && current
            .languages
            .iter()
            .all(|(lang, now)| baseline.languages.contains_key(lang) || !now.is_degraded())
}

fn comparable_rule_coverage(current: &RuleExecution, baseline: &RuleExecution) -> bool {
    current.enabled_source == baseline.enabled_source
        && current.maturity == baseline.maturity
        && comparable_receipt(
            current.as_receipt(),
            baseline.as_receipt(),
            ReceiptComparabilityPolicy {
                partial_explained: None,
                allow_unsupported: None,
            },
        )
}
